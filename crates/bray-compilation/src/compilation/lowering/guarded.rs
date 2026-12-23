//! Checks a body once more for each `when(...)` group of its declaration whose guard is a static condition. There the
//! group's clauses limit the body, and calls follow the contracts of the trait refinements that the guard asks for.

use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind, StoragePlan};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_ir::MirUnit;
use bray_lowering::EndCalls;
use bray_symbols::{
    AccessClauses, CallablePhaseBehaviors, CallableSignatureQuery, CallableSymbolId, CheckedConstraintKind,
    ProofOutcome, SymbolQueryRequest,
};

use super::super::Compilation;
use super::clauses::source_span;
use super::limited::{BodyScope, EntryLimit, limiting_domains};
use crate::compilation::binder::{
    CompilationBindingContext, ContractOwner, binding_query_error, guarded_access_clauses, static_guard_groups,
};
use crate::compilation::generic_constraint::KnownConditions;
use crate::fact::{CancellationToken, FactQueryError};

/// A `when(...)` group with a static guard that limits a body.
pub(super) struct StaticGuardScope {
    /// The groups with static guards on the way to the group, outermost first. The last is the group itself. There are
    /// none for a group of the trait member that the declaration fulfills.
    pub(super) chain: Vec<SyntaxAnchor>,
    /// The innermost group of the declaration that the clauses are from, when they are from one. A group inside one with a
    /// runtime guard has no clauses of its own here.
    pub(super) stated_in: Option<SyntaxAnchor>,
    /// What the body knows about its generic parameters in the group.
    pub(super) known: KnownConditions,
    /// What a call of the declaration can keep and change in the group.
    pub(super) clauses: AccessClauses,
    /// What the trait member that the declaration fulfills lets a call keep and change in its group.
    pub(super) inherited: Vec<EntryLimit>,
}

impl Compilation {
    /// Returns the errors of a body that only the `when(...)` groups of its declaration with static guards find. Each
    /// group is checked like the whole declaration, on the same body.
    pub(super) fn guarded_body_errors(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
        storage: &StoragePlan,
        found: Option<&DiagnosticBag>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut errors = DiagnosticBag::new();

        for scope in self.static_guard_scopes(key, cancellation)? {
            let (mir, checked_as) = self.body_in_scope(mir, key, Some(&scope), cancellation)?;

            // What a trait member states in a group is a limit of its own.
            let checked = if scope.chain.is_empty() {
                Ok(())
            } else {
                self.analyze_body(mir.clone(), &EndCalls::new(), key, checked_as, cancellation, |analysis| {
                    self.check_flow(analysis, key, storage, cancellation)
                })?
                .1
                .map(drop)
            };

            let found_here = match checked {
                Ok(()) => self.limited_body_errors(&mir, key, Some(&scope), cancellation)?,
                Err(errors) => errors,
            };

            let known = |diagnostic: &&bray_diagnostics::Diagnostic| {
                found.is_some_and(|found| found.iter().any(|other| other == *diagnostic))
                    || errors.iter().any(|other| other == *diagnostic)
            };

            let new = found_here
                .iter()
                .filter(|diagnostic| !known(diagnostic))
                .cloned()
                .collect::<Vec<_>>();

            errors.add_range(new);
        }

        Ok(errors)
    }

    /// Returns a body as the check of a `when(...)` group with a static guard sees it, or as the check of the whole
    /// declaration does.
    pub(super) fn body_in_scope<'a>(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
        group: Option<&'a StaticGuardScope>,
        cancellation: &CancellationToken,
    ) -> Result<(MirUnit, BodyScope<'a>), FactQueryError> {
        let Some(group) = group else {
            return Ok((mir.clone(), BodyScope::default()));
        };

        let checked_as = BodyScope::of_group(group);
        let mir = self.with_known_promises(mir.clone(), &group.known, cancellation)?;

        Ok((self.with_limited_calls(mir, key, checked_as, cancellation)?, checked_as))
    }

    /// Returns what a call of a lambda requires and promises where some of the static guards of its groups hold.
    pub(super) fn scoped_lambda_behaviors(
        &self,
        key: &BoundUnitKey,
        guards: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<CallablePhaseBehaviors, FactQueryError> {
        let phases = self.lambda_type(key, cancellation)?.phase_behaviors();

        phases.clone().with_held_conditions(|condition| Ok(guards.contains(&condition)))
    }

    /// Returns the `when(...)` groups with static guards that limit a body: those of its declaration or its lambda, and those
    /// of the trait member that it fulfills with what they let a call keep and change. Only a function has any.
    pub(super) fn static_guard_scopes(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<StaticGuardScope>, FactQueryError> {
        let own = self.body_callable(key)?;

        if own.is_none() && key.kind() != BoundUnitKind::AnonymousCallable {
            return Ok(Vec::new());
        }

        let context = self.binding_context(cancellation)?;

        let groups =
            static_guard_groups(&context, ContractOwner::of_unit(&context, key)).map_err(binding_query_error)?;

        let mut scopes = Vec::with_capacity(groups.len());

        for chain in groups {
            let conditions = chain.iter().map(|&(_, condition)| condition).collect::<Vec<_>>();

            let chain = chain.iter().map(|(group, _)| *group).collect::<Vec<_>>();

            let (stated_in, clauses) = match own {
                Some(own) => self.static_group_clauses(&context, own, &chain, cancellation)?,
                None => (
                    chain.last().copied(),
                    self.scoped_lambda_behaviors(key, &conditions, cancellation)?
                        .body()
                        .clauses()
                        .clone(),
                ),
            };

            scopes.push(StaticGuardScope {
                clauses,
                chain,
                stated_in,
                known: KnownConditions::of_unit(key).with_guards(conditions),
                inherited: Vec::new(),
            });
        }

        let Some(own) = own else {
            return Ok(scopes);
        };

        let inherited = self.inherited_contracts(own, cancellation)?;

        if inherited.is_empty() {
            return Ok(scopes);
        }

        let signature = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(own))
            .map_err(binding_query_error)?;

        let declared = signature.value().clauses();

        for contract in inherited {
            if limiting_domains(&contract).next().is_none() {
                continue;
            }

            let mut is_possible = true;

            for condition in contract.conditions.iter() {
                let outcome = self.static_condition_outcome(*condition, &KnownConditions::default(), cancellation)?;

                is_possible = is_possible && outcome != ProofOutcome::Disproven;
            }

            if !is_possible {
                continue;
            }

            let inherited = limiting_domains(&contract)
                .map(|domain| EntryLimit {
                    entry: Arc::clone(&domain.entry),
                    clauses: declared.narrowed_by(&domain.clauses),
                    group: None,
                    source: source_span(key.source()),
                })
                .collect();

            scopes.push(StaticGuardScope {
                chain: Vec::new(),
                stated_in: None,
                known: KnownConditions::of_unit(key).with_guards(contract.conditions.iter().copied()),
                clauses: declared.clone(),
                inherited,
            });
        }

        Ok(scopes)
    }

    /// Returns what a call can keep and change wherever the static guards of a group hold, and the innermost group that
    /// states it. A group inside one with a runtime guard limits only the calls that meet both.
    fn static_group_clauses(
        &self,
        context: &CompilationBindingContext<'_>,
        own: CallableSymbolId,
        chain: &[SyntaxAnchor],
        cancellation: &CancellationToken,
    ) -> Result<(Option<SyntaxAnchor>, AccessClauses), FactQueryError> {
        let owner = self
            .execution_contract_owner(own.into_any())?
            .expect("a declaration with groups has its own contract");

        let declaration = self.execution_declaration(&owner, cancellation)?;

        let group = declaration
            .value()
            .static_domains()
            .iter()
            .filter(|domain| domain.guards.is_empty() && chain.starts_with(&domain.static_guards))
            .max_by_key(|domain| domain.static_guards.len())
            .and_then(|domain| domain.static_guards.last().copied());

        let clauses = match group {
            Some(group) => guarded_access_clauses(context, own, group).map_err(binding_query_error)?,
            None => context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(own))
                .map_err(binding_query_error)?
                .value()
                .clauses()
                .clone(),
        };

        Ok((group, clauses))
    }
}
