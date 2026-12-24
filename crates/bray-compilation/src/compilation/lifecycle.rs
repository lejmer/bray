use std::sync::Arc;

use bray_checker::{
    ExecutionCondition, ExecutionConditionKind, execution_condition_follows, execution_condition_from_type_term,
};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticResult;
use bray_symbols::{
    AvailableCompilerKnownSymbols, CallableExecutionDomain, CallableInstanceData, CallableSignature, ConstantTermId,
    ExecutionProperty, SemanticValueStore, TypeAssociatedLifecycleSlot, TypeData, TypeId,
};

use super::{Compilation, SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::compilation::generic_constraint::KnownConditions;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the lifecycle member that a type declares for `slot`, if it has one.
    pub(in crate::compilation) fn selected_lifecycle_callable(
        &self,
        ty: TypeId,
        slot: TypeAssociatedLifecycleSlot,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<CallableInstanceData>>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let data = values.type_data(ty);

        let TypeData::Named { definition, substitution } = data else {
            return Ok(DiagnosticResult::without_diagnostics(None));
        };

        let surface = self.type_associated_surface_result_with_cancellation(*definition, cancellation)?;

        let members = surface
            .value()
            .lifecycle_members()
            .iter()
            .filter(|member| member.slot() == slot)
            .map(|member| member.id())
            .collect::<Vec<_>>();

        let member = match members.as_slice() {
            [] => {
                // The result retains surface diagnostics after releasing the query publication.
                return Ok(DiagnosticResult::new(None, surface.diagnostics().clone()));
            }
            [member] => *member,
            _ => {
                return Err(SemanticQueryFailure::contract(
                    SemanticQueryContext::Type(ty),
                    SemanticQueryViolation::CountMismatch {
                        data: SemanticDataKind::LifecycleMember,
                        expected: 1,
                        actual: members.len(),
                    },
                )
                .into());
            }
        };

        let (callable, member_diagnostics) =
            self.type_member_callable(member, *substitution, cancellation)?.into_parts();

        let mut diagnostics = surface.diagnostics().clone();

        diagnostics.add_range(member_diagnostics);

        Ok(DiagnosticResult::new(callable, diagnostics))
    }

    /// Returns a callable member of a named type for the generic arguments of the type.
    pub(in crate::compilation) fn type_member_callable(
        &self,
        member: bray_symbols::AnySymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<CallableInstanceData>>, FactQueryError> {
        let callable = super::implementation::callable_instance(self.semantic_value_store()?, member, [substitution])?;

        let binding = self.binding_context(cancellation)?;
        let inherited = self.inherited_callable_substitution(&binding, callable)?;

        let callable =
            (*inherited.value()).map(|substitution| CallableInstanceData::new(callable.definition(), substitution));

        // The callable outlives the query result that found its generic arguments.
        Ok(DiagnosticResult::new(callable, inherited.diagnostics().clone()))
    }

    /// Returns the lifecycle member that a type declares for `slot`, if it has one, with its signature.
    pub(in crate::compilation) fn selected_lifecycle_signature(
        &self,
        ty: TypeId,
        slot: TypeAssociatedLifecycleSlot,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<(CallableInstanceData, CallableSignature)>>, FactQueryError> {
        let (selected, mut diagnostics) = self.selected_lifecycle_callable(ty, slot, cancellation)?.into_parts();

        let Some(callable) = selected else {
            return Ok(DiagnosticResult::new(None, diagnostics));
        };

        let binding = self.binding_context(cancellation)?;

        let resolved = self.resolve_callable_instance_signature(&binding, callable, known, &mut diagnostics)?;

        if resolved.is_none() && diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(None, diagnostics));
        }

        let signature = resolved.ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Type(ty),
                SemanticQueryViolation::Missing(SemanticDataKind::CallableSignature),
            )
        })?;

        Ok(DiagnosticResult::new(Some((callable, signature)), diagnostics))
    }

    /// Whether a value ends without running this finalizer, because it has nothing to do for the generic arguments of
    /// `finalizer`, whatever the value holds.
    pub(in crate::compilation) fn finalizer_always_completes(
        &self,
        finalizer: CallableInstanceData,
        result: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let contract = self.declared_execution_contract(finalizer, &KnownConditions::default(), cancellation)?;

        finalizer_has_nothing_to_do(
            self.semantic_value_store()?,
            self.available_compiler_known_symbols(),
            &contract.domains,
            result,
        )
    }
}

/// Whether a finalizer that makes these promises has nothing to do for any value of its type: it promises that it is
/// pure and total and that `result` is no error.
pub(in crate::compilation) fn finalizer_has_nothing_to_do(
    values: &SemanticValueStore,
    symbols: &AvailableCompilerKnownSymbols,
    promises: &[CallableExecutionDomain],
    result: TypeId,
) -> Result<bool, FactQueryError> {
    let success = (symbols.type_representation(values, result) == Some(RepresentationRole::Result)).then(|| {
        let result = symbols
            .result_representation()
            .expect("a finalizer returns a known result type");

        ExecutionCondition::new(ExecutionConditionKind::VariantTest(
            result.success_variant(),
            Arc::new(ExecutionCondition::result()),
        ))
    });

    for domain in promises {
        let completes = [ExecutionProperty::Pure, ExecutionProperty::Total]
            .iter()
            .all(|property| domain.properties.contains(property));

        if completes && always_succeeds(values, domain, success.as_ref())? {
            return Ok(true);
        }
    }

    Ok(false)
}

/// Whether a domain of a finalizer applies to every value of its type and lets it return no error. `success` says that
/// its result is a success, when it can return an error.
fn always_succeeds(
    values: &SemanticValueStore,
    domain: &CallableExecutionDomain,
    success: Option<&ExecutionCondition>,
) -> Result<bool, FactQueryError> {
    // A finalizer has one input, the value, and nothing is known about it.
    let decoded = |term: &ConstantTermId| {
        execution_condition_from_type_term(values, *term, 1).map_err(FactQueryError::SemanticValueStore)
    };

    for condition in domain.entry.iter() {
        if !execution_condition_follows(&decoded(condition)?, &[]) {
            return Ok(false);
        }
    }

    let Some(success) = success else {
        return Ok(true);
    };

    let promised = domain
        .postconditions
        .iter()
        .map(|(_, condition)| decoded(condition))
        .collect::<Result<Vec<_>, _>>()?;

    Ok(execution_condition_follows(success, &promised))
}
