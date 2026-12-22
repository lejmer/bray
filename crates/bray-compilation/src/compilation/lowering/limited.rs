//! What the `when(...)` groups with runtime guards let a call keep and change. The body of the declaration keeps to it
//! where the guards hold when it starts, and a caller relies on it where it proves the guards.

use std::collections::BTreeMap;
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_checker::body::escaping_results_from;
use bray_checker::escaping_borrow_diagnostics;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirOperationKind, MirUnit};
use bray_lowering::EndCalls;
use bray_source::SourceSpan;
use bray_symbols::{AccessClauses, CallableSignatureQuery, CallableSymbolId, ConstantTermId, SymbolQueryRequest};

use super::super::Compilation;
use super::borrows::declared_callee;
use super::clauses::source_span;
use super::elaboration::BodyAnalysis;
use super::guarded::StaticGuardScope;
use super::proofs::{BodyProofs, ProofUse};
use crate::compilation::binder::binding_query_error;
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
    /// Returns what a call can keep and change, when that isn't what the declaration allows for every call.
    pub(super) fn clauses(self) -> Option<&'a AccessClauses> {
        self.limit
            .map(|limit| &limit.clauses)
            .or_else(|| self.guard.map(|guard| &guard.clauses))
    }
}

/// What a declaration lets a call keep and change when some conditions hold as the call starts.
pub(super) struct EntryLimit {
    pub(super) entry: Arc<[ConstantTermId]>,
    pub(super) clauses: AccessClauses,
    /// The clause that states it, or the declaration when its trait states it.
    pub(super) source: SourceSpan,
}

/// Returns the clauses that a call relies on where its body proved the guards of some `when(...)` groups.
pub(super) fn call_limit(operation: &MirOperationKind) -> Option<&AccessClauses> {
    let MirOperationKind::Call(call) = operation else {
        return None;
    };

    let clauses = call.phase_behaviors()?.body().clauses();

    (!clauses.is_empty()).then_some(clauses)
}

impl Compilation {
    /// Returns a body whose calls rely on the clauses of the `when(...)` groups whose guards the body proves.
    pub(super) fn with_limited_calls(
        &self,
        mir: MirUnit,
        key: &BoundUnitKey,
        guard: Option<&StaticGuardScope>,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, FactQueryError> {
        let mut domains = Vec::new();

        for (id, operation) in mir.operations_with_ids() {
            let MirOperationKind::Call(call) = operation.kind() else {
                continue;
            };

            let Some(callable) = declared_callee(call) else {
                continue;
            };

            // A call that relies on a trait refinement in the group follows only what the refinement states.
            if StaticGuardScope::callee(guard, operation.kind()) != Some(callable) {
                continue;
            }

            let limits = self.stated_access_domains(callable, cancellation)?;

            if limits.is_empty() {
                continue;
            }

            let Some(callee) = self.called_declaration(&mir, call, cancellation)? else {
                continue;
            };

            for limit in limits {
                let values = self.semantic_value_store()?;

                let entry = values
                    .substitute_value(&limit, callee.instance.substitution())
                    .and_then(|limit| callee.for_its_receiver(values, &limit.entry))
                    .map_err(FactQueryError::SemanticValueStore)?;

                domains.push((id, entry, limit.clauses));
            }
        }

        if domains.is_empty() {
            return Ok(mir);
        }

        let scope = BodyScope { guard, limit: None };

        let (_, limits) = self.analyze_body(mir.clone(), &EndCalls::new(), key, scope, cancellation, |analysis| {
            self.with_proofs_when(analysis, key, ProofUse::Guards, cancellation, |proofs| {
                let mut limits = BTreeMap::<_, AccessClauses>::new();

                for (id, entry, clauses) in &domains {
                    if !proofs
                        .obligations
                        .meets_entry(*id, entry)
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

                let MirOperationKind::Call(call) = operation.kind() else {
                    panic!("only a call has a declaration that limits it, not {operation:?}");
                };

                let behaviors = call
                    .phase_behaviors()
                    .expect("a call of a declaration has its behavior")
                    .clone();

                (id, Arc::new(behaviors.with_clauses(clauses)))
            })
            .collect::<Vec<_>>();

        Ok(bray_lowering::record_call_behaviors(mir, behaviors))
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

        let Some(own) = self.body_callable(key)? else {
            return Ok(errors);
        };

        for limit in self.own_limits(own, key, guard, cancellation)? {
            let scope = BodyScope { guard, limit: Some(&limit) };

            let (_, found) =
                self.analyze_body(mir.clone(), &EndCalls::new(), key, scope, cancellation, |analysis| {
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
        own: CallableSymbolId,
        key: &BoundUnitKey,
        limit: &EntryLimit,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let BodyProofs { ownership, obligations, own_clauses, .. } = *proofs;

        let escaping =
            escaping_results_from(ownership, obligations, &limit.entry).map_err(FactQueryError::SemanticValueStore)?;

        if !escaping.is_empty() {
            let symbols = self.symbol_graph()?;

            return self.check_unit(key, cancellation, |request| {
                Ok(escaping_borrow_diagnostics(request, &escaping, |position| {
                    self.input_span(symbols, own, position)
                }))
            });
        }

        // The check of the whole declaration reports a cleanup that it can't plan.
        let plan = self
            .planned_cleanup(key, analysis.mir, proofs, cancellation)?
            .map(|(plan, _)| plan);

        self.promise_errors(analysis, key, &own_clauses.promises, obligations, plan.as_ref(), cancellation)
    }

    /// Returns what the declaration of a body and the trait member that it fulfills allow in each `when(...)` group with a
    /// runtime guard that limits what a call can keep or change.
    fn own_limits(
        &self,
        own: CallableSymbolId,
        key: &BoundUnitKey,
        guard: Option<&StaticGuardScope>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<EntryLimit>, FactQueryError> {
        let declaration = self.execution_unit_declaration(key)?;

        // The check of the declaration reports these errors.
        if declaration.diagnostics().has_errors() {
            return Ok(Vec::new());
        }

        let mut limits = Vec::new();

        let inside = declaration
            .value()
            .static_domains()
            .iter()
            .filter(|domain| guard.is_some_and(|guard| guard.chain.starts_with(&domain.static_guards)));

        let outside = declaration.value().domains().iter().filter(|_| guard.is_none());

        for domain in outside.chain(inside) {
            let Some(source) = domain.access_clause else {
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
                clauses: self.domain_access_clauses(own.into_any(), domain, cancellation)?,
                source,
            });
        }

        let context = self.binding_context(cancellation)?;

        if guard.is_some() {
            return Ok(limits);
        }

        let Some(fulfilled) = FulfilledMember::of(&context, own).map_err(binding_query_error)? else {
            return Ok(limits);
        };

        let signature = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(own))
            .map_err(binding_query_error)?;

        for domain in self.stated_access_domains(fulfilled.requirement(), cancellation)? {
            limits.push(EntryLimit {
                entry: fulfilled.apply(&context, &domain).map_err(binding_query_error)?.entry,
                clauses: signature.value().clauses().narrowed_by(&domain.clauses),
                source: source_span(key.source().syntax()),
            });
        }

        Ok(limits)
    }
}
