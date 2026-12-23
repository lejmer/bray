//! What the `when(...)` groups with runtime guards let a call keep and change. The body of the declaration keeps to it
//! where the guards hold when it starts, and a caller relies on it where it proves the guards.

use std::collections::BTreeMap;
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_checker::escaping_borrow_diagnostics;
use bray_checker::flow::escaping_borrows_on;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirOperationKind, MirUnit};
use bray_lowering::EndCalls;
use bray_source::SourceSpan;
use bray_symbols::{
    AccessClauses, CallableExecutionDomain, CallablePhaseBehaviors, CallableSignatureQuery, CallableSymbolId,
    CheckedConstraintKind, ConditionalExecutionContract, ConstantTermId, SymbolQueryRequest,
};

use super::super::Compilation;
use super::callees::{called, declared_callee};
use super::clauses::source_span;
use super::declared_inputs::{CalleeSource, called_value};
use super::elaboration::BodyAnalysis;
use super::guarded::StaticGuardScope;
use super::proofs::{BodyProofs, ProofUse};
use crate::compilation::binder::binding_query_error;
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::implementation::FulfilledMember;
use crate::fact::{CancellationToken, FactQueryError};

/// The part of a declaration that one check of its body is about. By default it is what holds for every call.
#[derive(Clone, Copy, Default)]
pub(super) struct BodyScope<'a> {
    /// The `when(...)` group with a static guard that the body is checked for.
    pub(super) guard: Option<&'a StaticGuardScope>,
    /// The limit that the body is checked for, instead of everything else that its declaration states.
    pub(super) limit: Option<&'a EntryLimit>,
}

impl<'a> BodyScope<'a> {
    /// Returns the part of a declaration that a `when(...)` group with a static guard is about.
    pub(super) const fn of_group(guard: &'a StaticGuardScope) -> Self {
        Self { guard: Some(guard), limit: None }
    }

    /// Returns what a call can keep and change, when that isn't what the declaration allows for every call.
    pub(super) fn clauses(self) -> Option<&'a AccessClauses> {
        self.limit
            .map(|limit| &limit.clauses)
            .or_else(|| self.guard.map(|guard| &guard.clauses))
    }

    /// Returns what the static guards of the group require.
    pub(super) fn guards(self) -> &'a [CheckedConstraintKind] {
        self.guard.map_or(&[], |guard| guard.known.guards())
    }

    /// Returns what the body knows about its generic parameters.
    pub(super) fn known(self, key: &BoundUnitKey) -> KnownConditions {
        KnownConditions::of_unit(key).with_guards(self.guards().iter().copied())
    }

    /// Returns the innermost `when(...)` group of the body's own declaration that the clauses are from, when they are from
    /// one.
    pub(super) fn group(self) -> Option<SyntaxAnchor> {
        match self.limit {
            Some(limit) => limit.group,
            None => self.guard.and_then(|guard| guard.stated_in),
        }
    }
}

/// The conditions on the inputs of a call that its guards ask for, and the clauses that limit the call then.
type GuardedClauses = (Arc<[ConstantTermId]>, AccessClauses);

/// What a declaration lets a call keep and change when some conditions hold as the call starts.
#[derive(Clone)]
pub(super) struct EntryLimit {
    pub(super) entry: Arc<[ConstantTermId]>,
    pub(super) clauses: AccessClauses,
    /// The `when(...)` group that states it, unless the trait of the declaration does.
    pub(super) group: Option<SyntaxAnchor>,
    /// The clause that states it, or the declaration when its trait states it.
    pub(super) source: SourceSpan,
}

/// Returns the clauses that a call itself has: those of the type of a called value, narrowed to those of the `when(...)`
/// groups whose guards the body proved.
pub(super) fn call_limit(operation: &MirOperationKind) -> Option<&AccessClauses> {
    let clauses = called(operation)?.phase_behaviors()?.body().clauses();

    (!clauses.is_empty()).then_some(clauses)
}

/// Returns the domains of the groups with static guards that limit what a call can keep or change.
pub(super) fn limiting_domains(
    contract: &ConditionalExecutionContract,
) -> impl Iterator<Item = &CallableExecutionDomain> {
    contract.domains.iter().filter(|domain| !domain.clauses.is_empty())
}

/// Returns the conditions under which conditional promises limit a call more, with the clauses that limit it then.
fn promised_limits(behaviors: &CallablePhaseBehaviors) -> Vec<GuardedClauses> {
    behaviors
        .body()
        .settled_promises()
        .filter(|promise| !promise.clauses().is_empty())
        .filter_map(|promise| {
            // Nothing proves a guard that no condition expresses.
            let entry = promise.entry().iter().map(|entry| entry.condition()).collect::<Option<_>>()?;

            Some((entry, promise.clauses().clone()))
        })
        .collect()
}

impl Compilation {
    /// Returns a body whose calls rely on the clauses of the `when(...)` groups whose guards the body proves. The limit of
    /// the scope tells what holds as the body starts.
    pub(super) fn with_limited_calls(
        &self,
        mir: MirUnit,
        key: &BoundUnitKey,
        scope: BodyScope<'_>,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, FactQueryError> {
        let known = scope.known(key);
        let mut domains = Vec::new();
        let called_values = self.called_values(&mir);

        for (id, operation) in mir.operations_with_ids() {
            let Some(call) = called(operation.kind()) else {
                continue;
            };

            if let Some(value) = called_value(&called_values, operation.kind()) {
                domains.extend(
                    self.value_limits(&value, &known, cancellation)?
                        .into_iter()
                        .map(|(entry, clauses)| (id, entry, clauses)),
                );

                continue;
            }

            let Some(callable) = declared_callee(call) else {
                continue;
            };

            // A call can also rely on what trait refinements promise.
            if let Some(behaviors) = call.phase_behaviors() {
                domains.extend(
                    promised_limits(behaviors)
                        .into_iter()
                        .map(|(entry, clauses)| (id, entry, clauses)),
                );
            }

            let mut limits = self.stated_access_domains(callable, cancellation)?;

            limits.extend(self.inherited_access_domains(callable, cancellation)?);

            let conditional = self.reliable_contracts(callable, cancellation)?;

            if limits.is_empty() && conditional.iter().all(|contract| limiting_domains(contract).next().is_none()) {
                continue;
            }

            let Some(callee) = self.called_declaration(&mir, call, cancellation)? else {
                continue;
            };

            for held in self.holding_contracts(callee.instance, &known, cancellation)? {
                limits.extend(limiting_domains(&held).cloned());
            }

            for limit in limits {
                let values = self.semantic_value_store()?;

                let limit = values
                    .substitute_value(&limit, callee.instance.substitution())
                    .map_err(FactQueryError::SemanticValueStore)?;

                let entry = callee
                    .for_its_receiver(values, &limit.entry)
                    .map_err(FactQueryError::SemanticValueStore)?;

                domains.push((id, entry, self.normalized_clauses(&limit.clauses, cancellation)?));
            }
        }

        if domains.is_empty() {
            return Ok(mir);
        }

        let assumed = scope.limit.map_or(&[][..], |limit| &limit.entry);
        let scope = BodyScope { limit: None, ..scope };

        let (_, limits) = self.analyze_body(mir.clone(), &EndCalls::new(), key, scope, cancellation, |analysis| {
            self.with_proofs_when(analysis, key, ProofUse::Guards, cancellation, |proofs| {
                let mut limits = BTreeMap::<_, AccessClauses>::new();

                for (id, entry, clauses) in &domains {
                    if !proofs
                        .obligations
                        .meets_entry(*id, entry, assumed)
                        .map_err(FactQueryError::SemanticValueStore)?
                    {
                        continue;
                    }

                    limits
                        .entry(*id)
                        .and_modify(|limit| *limit = limit.narrowed_by(clauses))
                        .or_insert_with(|| clauses.clone());
                }

                Ok(limits)
            })
        })?;

        let behaviors = limits
            .into_iter()
            .map(|(id, clauses)| {
                let operation = mir.operation(id).expect("the call belongs to its body");

                let behaviors = called(operation.kind())
                    .and_then(|call| call.phase_behaviors())
                    .expect("only a call with a declaration or a callable type has clauses that limit it");

                let clauses = match behaviors.body().clauses() {
                    stated if stated.is_empty() => clauses,
                    stated => stated.narrowed_by(&clauses),
                };

                (id, Arc::new(behaviors.clone().with_clauses(clauses)))
            })
            .collect::<Vec<_>>();

        Ok(bray_lowering::record_call_behaviors(mir, behaviors))
    }

    /// Returns the conditions under which the type of a called value limits a call more, with the clauses that limit it
    /// then.
    fn value_limits(
        &self,
        value: &CalleeSource,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<Vec<GuardedClauses>, FactQueryError> {
        let ty = match value {
            CalleeSource::Lambda(key) => self.anonymous_callable_type(key, cancellation)?,
            CalleeSource::Value(ty) => *ty,
            CalleeSource::Declared(_) => return Ok(Vec::new()),
        };

        let settled = self.settled_behaviors(self.value_type(ty)?.phase_behaviors(), known, cancellation)?;

        Ok(promised_limits(&settled))
    }

    /// Returns the errors of a body that keeps or changes more than the `when(...)` groups with runtime guards allow. In
    /// a group with a static guard, only the groups inside it count.
    pub(super) fn limited_body_errors(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
        guard: Option<&StaticGuardScope>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut errors = DiagnosticBag::new();

        let own = self.body_callable(key)?;

        for limit in self.own_limits(own, key, guard, cancellation)? {
            let scope = BodyScope { guard, limit: Some(&limit) };
            let mir = self.with_limited_calls(mir.clone(), key, scope, cancellation)?;

            let (_, found) = self.analyze_body(mir, &EndCalls::new(), key, scope, cancellation, |analysis| {
                self.with_proofs_when(analysis, key, ProofUse::Guards, cancellation, |proofs| {
                    self.limit_errors(analysis, proofs, own, key, &limit, cancellation)
                })
            })?;

            // Two groups can limit the same thing.
            let new = found
                .iter()
                .filter(|diagnostic| errors.iter().all(|other| other != *diagnostic))
                .cloned()
                .collect::<Vec<_>>();

            errors.add_range(new);
        }

        Ok(errors)
    }

    fn limit_errors(
        &self,
        analysis: &BodyAnalysis<'_>,
        proofs: &BodyProofs<'_>,
        own: Option<CallableSymbolId>,
        key: &BoundUnitKey,
        limit: &EntryLimit,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let BodyProofs { ownership, obligations, own_clauses, .. } = *proofs;

        let paths = obligations
            .paths_from(&limit.entry)
            .map_err(FactQueryError::SemanticValueStore)?;

        let escaping = escaping_borrows_on(ownership, &paths);

        if !escaping.is_empty() {
            let symbols = self.symbol_graph()?;

            return self.check_unit(key, cancellation, |request| {
                escaping_borrow_diagnostics(
                    request,
                    &escaping,
                    |position| own.and_then(|own| self.input_span(symbols, own, position)),
                    |_| false,
                )
            });
        }

        let unproven = obligations.unproven_isolation_promises(&paths);

        if !unproven.is_empty() {
            return self.isolation_promise_errors(key, analysis.scope, &unproven, cancellation);
        }

        // The check of the whole declaration reports a cleanup that it can't plan.
        let plan = self.planned_cleanup(key, analysis, proofs, cancellation)?.map(|(plan, _)| plan);

        self.promise_errors(analysis, key, &own_clauses.promises, obligations, plan.as_ref(), cancellation)
    }

    /// Returns what the header of a body and the trait member that it fulfills allow in each `when(...)` group with a
    /// runtime guard that limits what a call can keep or change.
    fn own_limits(
        &self,
        own: Option<CallableSymbolId>,
        key: &BoundUnitKey,
        guard: Option<&StaticGuardScope>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<EntryLimit>, FactQueryError> {
        let declaration = self.execution_unit_declaration(key, cancellation)?;

        // The check of the declaration reports these errors.
        if declaration.diagnostics().has_errors() {
            return Ok(Vec::new());
        }

        let mut limits = guard.map_or_else(Vec::new, |guard| guard.inherited.clone());

        let inside = declaration
            .value()
            .static_domains()
            .iter()
            .filter(|domain| guard.is_some_and(|guard| guard.chain.starts_with(&domain.static_guards)));

        let outside = declaration.value().domains().iter().filter(|_| guard.is_none());

        for domain in outside.chain(inside) {
            // The check of the body for each static guard covers what no runtime guard limits.
            let (Some(source), false) = (domain.access_clause, domain.guards.is_empty()) else {
                continue;
            };

            let inputs = self.execution_unit_inputs(key, cancellation)?;
            let conditions = self.domain_conditions(key, &inputs, &domain.guards, &[], &|_| false, cancellation)?;

            // The check of the declaration reports a guard that no condition expresses.
            if conditions.diagnostics().has_errors() {
                continue;
            }

            limits.push(EntryLimit {
                entry: conditions.into_parts().0.entry.into(),
                clauses: self.unit_access_clauses(key, domain, cancellation)?,
                group: domain.group(),
                source: domain.write_set.unwrap_or(source),
            });
        }

        let (Some(own), None) = (own, guard) else {
            return Ok(limits);
        };

        let inherited = self.inherited_access_domains(own, cancellation)?;

        if inherited.is_empty() {
            return Ok(limits);
        }

        let signature = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(own))
            .map_err(binding_query_error)?;

        for domain in inherited {
            let clauses = signature.value().clauses().narrowed_by(&domain.clauses);

            // The check of the declaration's own group covers one of the trait that says the same.
            if limits
                .iter()
                .any(|limit| limit.entry == domain.entry && limit.clauses == clauses)
            {
                continue;
            }

            limits.push(EntryLimit {
                entry: domain.entry,
                clauses,
                group: None,
                source: source_span(key.source()),
            });
        }

        Ok(limits)
    }

    /// Returns the entry domains that limit what a call can keep and change in the trait member that a callable fulfills,
    /// written for the callable. Any other callable has none.
    fn inherited_access_domains(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CallableExecutionDomain>, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        let Some(fulfilled) = FulfilledMember::of(&context, callable).map_err(binding_query_error)? else {
            return Ok(Vec::new());
        };

        self.stated_access_domains(fulfilled.requirement(), cancellation)?
            .iter()
            .map(|domain| {
                let mut domain = fulfilled.apply(&context, domain).map_err(binding_query_error)?;

                domain.clauses = self.normalized_clauses(&domain.clauses, cancellation)?;

                Ok(domain)
            })
            .collect()
    }
}
