//! Checks a body once more for each `when(...)` group of its declaration whose guard is a static condition. There the
//! group's clauses limit the body, and calls follow the contracts of the trait refinements that the guard asks for.

use std::collections::HashMap;
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, StoragePlan};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirAsyncOperation, MirFrameInitializer, MirOperationId, MirOperationKind, MirUnit};
use bray_lowering::EndCalls;
use bray_symbols::{
    AccessClauses, AnySymbolId, CallablePhaseBehaviors, CallableSignatureQuery, CallableSymbolId,
    ImplementationRequirementKey, MemberLookupResult, ProofOutcome, SymbolQueryRequest, TraitCondition,
};

use super::super::Compilation;
use super::borrows::{declared_callee, declared_operation};
use super::clauses::source_span;
use super::limited::{BodyScope, EntryLimit, limiting_domains};
use crate::compilation::binder::{
    CompilationBindingContext, binding_query_error, guarded_access_clauses, static_guard_groups,
};
use crate::compilation::implementation::FulfilledMember;
use crate::compilation::trait_refinement::{applied_refined_trait_application, trait_member_name};
use crate::fact::{CancellationToken, FactQueryError};

/// For each member that a call selects for a type and a trait application, the member of a refinement of that application
/// that stands for it.
type RestatedMembers = HashMap<(ImplementationRequirementKey, CallableSymbolId), CallableSymbolId>;

type CallBehaviors = Vec<(MirOperationId, Arc<CallablePhaseBehaviors>)>;

/// A `when(...)` group with a static guard that limits a body.
pub(super) struct StaticGuardScope {
    /// The groups with static guards on the way to the group, outermost first. The last is the group itself. There are
    /// none for a group of the trait member that the declaration fulfills.
    pub(super) chain: Vec<SyntaxAnchor>,
    /// The member of a trait refinement that a call relies on in the group instead of the member it calls: the call
    /// selects the member for a type and a trait application, and the guard says that the type meets a refinement of
    /// that application.
    restated: RestatedMembers,
    /// What a call of the declaration can keep and change in the group.
    pub(super) clauses: AccessClauses,
    /// What the trait member that the declaration fulfills lets a call keep and change in its group.
    pub(super) inherited: Vec<EntryLimit>,
    /// What the calls that rely on members of trait refinements promise in the group.
    behaviors: CallBehaviors,
}

impl StaticGuardScope {
    /// Returns the declaration that an operation relies on, in the group when there is one.
    pub(super) fn callee(scope: Option<&Self>, operation: &MirOperationKind) -> Option<CallableSymbolId> {
        let callee = declared_operation(operation)?;

        let call = match operation {
            MirOperationKind::Call(call)
            | MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::Callable(call),
                ..
            }) => call,
            _ => return Some(callee),
        };

        let restated = scope
            .zip(call.trait_dispatch())
            .and_then(|(scope, requirement)| scope.restated.get(&(requirement, callee)).copied());

        Some(restated.unwrap_or(callee))
    }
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

        let Some(own) = self.body_callable(key)? else {
            return Ok(errors);
        };

        for scope in self.static_guard_scopes(mir, own, key, cancellation)? {
            let mir = bray_lowering::record_call_behaviors(mir.clone(), scope.behaviors.iter().cloned());

            let checked_as = BodyScope { guard: Some(&scope), limit: None };
            let mir = self.with_limited_calls(mir, key, checked_as, cancellation)?;

            // What a trait member states in a group is a limit of its own.
            let checked = if scope.chain.is_empty() {
                Ok(())
            } else {
                self.analyze_body(mir.clone(), &EndCalls::new(), key, checked_as, cancellation, |analysis| {
                    self.check_body(analysis, key, storage, cancellation)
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

    /// Returns the `when(...)` groups with static guards that limit the body of `own`: those of its declaration, and those
    /// of the trait member that it fulfills with what they let a call keep and change.
    fn static_guard_scopes(
        &self,
        mir: &MirUnit,
        own: CallableSymbolId,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<StaticGuardScope>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let groups = static_guard_groups(&context, own).map_err(binding_query_error)?;
        let mut scopes = Vec::with_capacity(groups.len());

        for chain in groups {
            let conditions = chain
                .iter()
                .map(|&(_, subject, application)| TraitCondition { subject, application })
                .collect::<Vec<_>>();

            let (restated, behaviors) = self.restated_calls(&context, mir, &conditions)?;

            let chain = chain.iter().map(|(group, ..)| *group).collect::<Vec<_>>();

            scopes.push(StaticGuardScope {
                clauses: self.static_group_clauses(&context, own, &chain)?,
                chain,
                inherited: Vec::new(),
                restated,
                behaviors,
            });
        }

        let Some(fulfilled) = FulfilledMember::of(&context, own).map_err(binding_query_error)? else {
            return Ok(scopes);
        };

        let signature = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(own))
            .map_err(binding_query_error)?;

        let declared = signature.value().clauses();

        for contract in self.conditional_contracts(fulfilled.requirement(), cancellation)?.iter() {
            let contract = fulfilled.apply(&context, contract).map_err(binding_query_error)?;

            if limiting_domains(&contract).next().is_none() {
                continue;
            }

            let mut is_possible = true;

            for condition in contract.conditions.iter() {
                let outcome = self.trait_condition_outcome(condition.subject, condition.application, cancellation)?;

                is_possible = is_possible && outcome != ProofOutcome::Disproven;
            }

            if !is_possible {
                continue;
            }

            let (restated, behaviors) = self.restated_calls(&context, mir, &contract.conditions)?;

            let inherited = limiting_domains(&contract)
                .map(|domain| EntryLimit {
                    entry: Arc::clone(&domain.entry),
                    clauses: declared.narrowed_by(&domain.clauses),
                    source: source_span(key.source().syntax()),
                })
                .collect();

            scopes.push(StaticGuardScope {
                chain: Vec::new(),
                clauses: declared.clone(),
                inherited,
                restated,
                behaviors,
            });
        }

        Ok(scopes)
    }

    /// Returns what a call can keep and change wherever the static guards of a group hold. A group inside one with a
    /// runtime guard limits only the calls that meet both.
    fn static_group_clauses(
        &self,
        context: &CompilationBindingContext<'_>,
        own: CallableSymbolId,
        chain: &[SyntaxAnchor],
    ) -> Result<AccessClauses, FactQueryError> {
        let owner = self
            .execution_contract_owner(own.into_any())?
            .expect("a declaration with groups has its own contract");

        let declaration = self.execution_declaration(owner.source().syntax())?;

        let group = declaration
            .value()
            .static_domains()
            .iter()
            .filter(|domain| domain.guards.is_empty() && chain.starts_with(&domain.static_guards))
            .max_by_key(|domain| domain.static_guards.len())
            .and_then(|domain| domain.static_guards.last());

        match group {
            Some(group) => guarded_access_clauses(context, own, *group).map_err(binding_query_error),
            None => Ok(context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(own))
                .map_err(binding_query_error)?
                .value()
                .clauses()
                .clone()),
        }
    }

    /// Returns the members of trait refinements that the calls of a body rely on where some conditions hold, and what
    /// these calls promise then.
    fn restated_calls(
        &self,
        context: &CompilationBindingContext<'_>,
        mir: &MirUnit,
        conditions: &[TraitCondition],
    ) -> Result<(RestatedMembers, CallBehaviors), FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut refinements = Vec::new();

        for &TraitCondition { subject, application } in conditions {
            if let Some(refined) =
                applied_refined_trait_application(context, application).map_err(binding_query_error)?
            {
                refinements.push((ImplementationRequirementKey::new(subject, refined), subject, application));
            }
        }

        let mut restated = HashMap::new();
        let mut behaviors = Vec::new();

        if refinements.is_empty() {
            return Ok((restated, behaviors));
        }

        for (id, operation) in mir.operations_with_ids() {
            let call = match operation.kind() {
                MirOperationKind::Call(call)
                | MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                    initializer: MirFrameInitializer::Callable(call),
                    ..
                }) => call,
                _ => continue,
            };

            let (Some(requirement), Some(callee)) = (call.trait_dispatch(), declared_callee(call)) else {
                continue;
            };

            let CallableSymbolId::TraitMember(member) = callee else {
                continue;
            };

            for &(refined, subject, application) in &refinements {
                if refined != requirement {
                    continue;
                }

                let name = trait_member_name(context, member)?;
                let refinement = values.trait_application_data(application).definition();

                let MemberLookupResult::Found(AnySymbolId::TraitCallableMember(restating)) = context
                    .lookup_member(refinement.into(), name.as_str())
                    .map_err(binding_query_error)?
                else {
                    continue;
                };

                restated.insert((requirement, callee), restating.into());

                // The check of the refinement reports a restated member whose signature has errors.
                let result = operation.result().expect("a call has a result");
                let seen = mir.value(result).expect("a call's result belongs to its body").ty();

                if let Some(behavior) =
                    self.restated_member_behaviors(context, (subject, application), restating, seen)?
                {
                    behaviors.push((id, Arc::new(behavior)));
                }
            }
        }

        Ok((restated, behaviors))
    }
}
