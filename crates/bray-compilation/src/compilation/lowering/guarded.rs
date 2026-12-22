//! Checks a body once more for each `when(...)` group of its declaration whose guard is a static condition. There the
//! group's clauses limit the body, and calls follow the contracts of the trait refinements that the guard asks for.

use std::collections::HashMap;
use std::sync::Arc;

use bray_bound_tree::{BoundUnitKey, StoragePlan};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirAsyncOperation, MirFrameInitializer, MirOperationId, MirOperationKind, MirUnit};
use bray_lowering::EndCalls;
use bray_symbols::{
    AccessClauses, AnySymbolId, CallablePhaseBehaviors, CallableSymbolId, ImplementationRequirementKey,
    MemberLookupResult,
};

use super::super::Compilation;
use super::borrows::{declared_callee, declared_operation};
use super::limited::BodyScope;
use crate::compilation::binder::{binding_query_error, guarded_access_clauses, static_guard_groups};
use crate::compilation::trait_refinement::{applied_refined_trait_application, trait_member_name};
use crate::fact::{CancellationToken, FactQueryError};

/// A `when(...)` group of a body's declaration whose guard is a static condition.
pub(super) struct StaticGuardScope {
    /// The groups with static guards on the way to the group, outermost first. The last is the group itself.
    pub(super) chain: Vec<SyntaxAnchor>,
    /// The member of a trait refinement that a call relies on in the group instead of the member it calls: the call
    /// selects the member for a type and a trait application, and the guard says that the type meets a refinement of
    /// that application.
    restated: HashMap<(ImplementationRequirementKey, CallableSymbolId), CallableSymbolId>,
    /// What a call of the declaration can keep and change in the group.
    pub(super) clauses: AccessClauses,
    /// What the calls that rely on members of trait refinements promise in the group.
    behaviors: Vec<(MirOperationId, Arc<CallablePhaseBehaviors>)>,
}

impl StaticGuardScope {
    /// Returns the group.
    pub(super) fn group(&self) -> SyntaxAnchor {
        *self.chain.last().expect("a group with a static guard is on its own way")
    }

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

        for scope in self.static_guard_scopes(mir, own, cancellation)? {
            let mir = bray_lowering::record_call_behaviors(mir.clone(), scope.behaviors.iter().cloned());

            let mir = self.with_limited_calls(mir, key, Some(&scope), cancellation)?;
            let checked_as = BodyScope { guard: Some(&scope), limit: None };

            let (_, checked) =
                self.analyze_body(mir.clone(), &EndCalls::new(), key, checked_as, cancellation, |analysis| {
                    self.check_body(analysis, key, storage, cancellation)
                })?;

            let found_here = match checked {
                Ok(_) => self.limited_body_errors(&mir, key, Some(&scope), cancellation)?,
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

    /// Returns the `when(...)` groups of `own` whose guards are static conditions, with the members of trait
    /// refinements that the calls of `mir` rely on in each.
    fn static_guard_scopes(
        &self,
        mir: &MirUnit,
        own: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<StaticGuardScope>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;
        let groups = static_guard_groups(&context, own).map_err(binding_query_error)?;
        let mut scopes = Vec::with_capacity(groups.len());

        for chain in groups {
            let mut refinements = Vec::new();

            for &(_, subject, application) in &chain {
                if let Some(refined) =
                    applied_refined_trait_application(&context, application).map_err(binding_query_error)?
                {
                    refinements.push((ImplementationRequirementKey::new(subject, refined), subject, application));
                }
            }

            let mut restated = HashMap::new();
            let mut behaviors = Vec::new();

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

                    let name = trait_member_name(&context, member)?;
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
                        self.restated_member_behaviors(&context, (subject, application), restating, seen)?
                    {
                        behaviors.push((id, Arc::new(behavior)));
                    }
                }
            }

            let (group, ..) = *chain.last().expect("a group with a static guard is on its own way");

            scopes.push(StaticGuardScope {
                chain: chain.iter().map(|(group, ..)| *group).collect(),
                clauses: guarded_access_clauses(&context, own, group).map_err(binding_query_error)?,
                restated,
                behaviors,
            });
        }

        Ok(scopes)
    }
}
