//! Checks a body once more for each `when(...)` group of its declaration whose guard is a static condition. There the
//! group's clauses limit the body, and calls follow the contracts of the trait refinements that the guard asks for.

use std::collections::HashMap;

use bray_bound_tree::{BoundUnitKey, StoragePlan};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirAsyncOperation, MirFrameInitializer, MirOperationKind, MirUnit};
use bray_lowering::EndCalls;
use bray_symbols::{AnySymbolId, CallableSymbolId, ImplementationRequirementKey, MemberLookupResult};

use super::super::Compilation;
use super::borrows::{declared_callee, declared_operation};
use crate::compilation::binder::{binding_query_error, static_guard_groups};
use crate::compilation::trait_refinement::{applied_refined_trait_application, trait_member_name};
use crate::fact::{CancellationToken, FactQueryError};

/// A `when(...)` group of a body's declaration whose guard is a static condition.
pub(super) struct StaticGuardScope {
    /// The group.
    pub(super) group: SyntaxAnchor,
    /// The member of a trait refinement that a call relies on in the group instead of the member it calls: the call
    /// selects the member for a type and a trait application, and the guard says that the type meets a refinement of
    /// that application.
    restated: HashMap<(ImplementationRequirementKey, CallableSymbolId), CallableSymbolId>,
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

        for scope in self.static_guard_scopes(mir, own, cancellation)? {
            let (_, checked) =
                self.analyze_body(mir.clone(), &EndCalls::new(), key, Some(&scope), cancellation, |analysis| {
                    self.check_body(analysis, key, storage, cancellation)
                })?;

            let Err(found_here) = checked else {
                continue;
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

        for (group, guards) in groups {
            let mut refinements = Vec::new();

            for (subject, application) in guards {
                if let Some(refined) =
                    applied_refined_trait_application(&context, application).map_err(binding_query_error)?
                {
                    let refinement = values.trait_application_data(application).definition();

                    refinements.push((ImplementationRequirementKey::new(subject, refined), refinement));
                }
            }

            let mut restated = HashMap::new();

            for operation in mir.operations() {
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

                for (refined, refinement) in &refinements {
                    if *refined != requirement {
                        continue;
                    }

                    let name = trait_member_name(&context, member)?;

                    if let MemberLookupResult::Found(AnySymbolId::TraitCallableMember(restating)) = context
                        .lookup_member((*refinement).into(), name.as_str())
                        .map_err(binding_query_error)?
                    {
                        restated.insert((requirement, callee), restating.into());
                    }
                }
            }

            scopes.push(StaticGuardScope { group, restated });
        }

        Ok(scopes)
    }
}
