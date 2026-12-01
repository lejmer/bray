use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_checker::resolve_callable_signature_template;
use bray_compiler_known::{CompilerKnownDeclarationKey, CompilerKnownOperationRole};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnySymbolId, CallableInstanceData, CallableSignature, CallableSignatureQuery, GenericArgument,
    GenericParameterSymbolId, ImplementationInstanceId, ImplementationRequirementKey,
    ImplementationSelection, SymbolQueryRequest, TraitCallableMemberSymbolId,
    TraitConstraintDispatch, TypeId,
};

use super::super::Compilation;
use super::super::binder::{CompilationBindingContext, binding_query_error};
use super::super::implementation::{
    implementation_callable_instance, implementation_fulfillments, implementation_requirement,
};
use super::query::symbol_contract_failure;
use crate::compilation::{
    SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation,
};
use crate::fact::{CancellationToken, FactQueryError};

type SelectedStorageCallable = (
    ImplementationRequirementKey,
    ImplementationInstanceId,
    CallableInstanceData,
    CallableSignature,
);

pub(in crate::compilation) fn selected_storage_callable(
    compilation: &Compilation,
    binding_context: &CompilationBindingContext<'_>,
    storage: TypeId,
    target: TypeId,
    member_key: &CompilerKnownDeclarationKey,
    cancellation: &CancellationToken,
) -> Result<DiagnosticResult<Option<SelectedStorageCallable>>, FactQueryError> {
    let role = CompilerKnownOperationRole::BoxConstruction;

    let contract = compilation
        .available_compiler_known_symbols()
        .operation_contract(role)
        .ok_or_else(|| compiler_known_operation_unavailable(storage, target, role))?;

    let trait_symbol = binding_context
        .symbols()
        .trait_symbol(contract.trait_definition())
        .ok_or_else(|| {
            symbol_contract_failure(
                contract.trait_definition().into(),
                SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
            )
        })?;

    let parameters = trait_symbol
        .generic_type_parameters()
        .iter()
        .copied()
        .map(GenericParameterSymbolId::Type);

    let requirement = implementation_requirement(
        binding_context.semantic_values(),
        storage,
        contract.trait_definition(),
        parameters,
        [GenericArgument::Type(target)],
    )?;

    let selected =
        compilation.implementation_selection_result_with_cancellation(requirement, cancellation)?;

    let mut diagnostics = DiagnosticBag::new().merged(selected.diagnostics());

    let ImplementationSelection::Selected(witness) = selected.value() else {
        return Ok(DiagnosticResult::new(None, diagnostics));
    };

    let implementation = binding_context
        .semantic_values()
        .implementation_instance_data(*witness);

    let fulfillments = implementation_fulfillments(binding_context, implementation.definition())?;

    let member = compilation
        .available_compiler_known_symbols()
        .declaration_symbol::<TraitCallableMemberSymbolId>(member_key)
        .ok_or_else(|| compiler_known_declaration_unavailable(member_key))?;

    let application = binding_context
        .semantic_values()
        .trait_application_data(requirement.trait_application());

    let Some(callable) = implementation_callable_instance(
        binding_context,
        fulfillments.callables,
        member,
        application.substitution(),
        implementation.substitution(),
    )?
    else {
        return Ok(DiagnosticResult::new(None, diagnostics));
    };

    let self_context = if callable.uses_trait_default() {
        bray_symbols::SelfTypeContext::Trait(application.definition())
    } else {
        bray_symbols::SelfTypeContext::Implementation(implementation.definition())
    };

    let callable = callable.instance();

    let signature = binding_context
        .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(
            callable.definition().callable_symbol(),
        ))
        .map_err(binding_query_error)?;

    diagnostics = diagnostics.merged(signature.diagnostics());

    let checked = compilation.checked_constant_terms_for_templates_with_cancellation(
        [
            signature.value().callable_type(),
            signature.value().result(),
        ],
        cancellation,
    )?;

    diagnostics = diagnostics.merged(checked.diagnostics());

    let signature = resolve_callable_signature_template(
        binding_context.semantic_values(),
        signature.value(),
        callable.substitution(),
        checked.value(),
    );

    let signature = signature
        .map(|signature| {
            super::signature::substitute_callable_self(
                binding_context,
                signature,
                self_context,
                storage,
            )
        })
        .transpose()?;

    Ok(DiagnosticResult::new(
        signature.map(|signature| (requirement, *witness, callable, signature)),
        diagnostics,
    ))
}

/// Selects the `Storage<T>` trait member that an enclosing generic constraint of `owner` supplies
/// for `storage`. Specialization realizes the member through the returned dispatch.
pub(in crate::compilation) fn constrained_storage_callable(
    compilation: &Compilation,
    binding_context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    storage: TypeId,
    target: TypeId,
    member_key: &CompilerKnownDeclarationKey,
) -> Result<Option<(CallableInstanceData, CallableSignature, TraitConstraintDispatch)>, FactQueryError>
{
    let contract = compilation
        .available_compiler_known_symbols()
        .operation_contract(CompilerKnownOperationRole::BoxConstruction)
        .ok_or_else(|| {
            compiler_known_operation_unavailable(
                storage,
                target,
                CompilerKnownOperationRole::BoxConstruction,
            )
        })?;

    let trait_symbol = binding_context
        .symbols()
        .trait_symbol(contract.trait_definition())
        .ok_or_else(|| {
            symbol_contract_failure(
                contract.trait_definition().into(),
                SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
            )
        })?;

    let requirement = implementation_requirement(
        binding_context.semantic_values(),
        storage,
        contract.trait_definition(),
        trait_symbol
            .generic_type_parameters()
            .iter()
            .copied()
            .map(GenericParameterSymbolId::Type),
        [GenericArgument::Type(target)],
    )?;

    // Constraint diagnostics belong to the declaration that states them, not to this use.
    let mut diagnostics = DiagnosticBag::new();
    let constraints = super::constraint::enclosing_generic_constraints(binding_context, owner, &mut diagnostics)?;

    let Some(dispatch) = Compilation::trait_constraint_requirements(&constraints, storage)
        .get(&requirement.trait_application())
        .copied()
    else {
        return Ok(None);
    };

    let member = compilation
        .available_compiler_known_symbols()
        .declaration_symbol::<TraitCallableMemberSymbolId>(member_key)
        .ok_or_else(|| compiler_known_declaration_unavailable(member_key))?;

    let application = binding_context
        .semantic_values()
        .trait_application_data(requirement.trait_application());

    let Some(callable) = compilation.resolve_callable_signature(
        binding_context,
        member.into(),
        [application.substitution()],
        &mut diagnostics,
    )?
    else {
        return Ok(None);
    };

    let signature = super::signature::substitute_callable_self(
        binding_context,
        callable.signature,
        bray_symbols::SelfTypeContext::Trait(application.definition()),
        storage,
    )?;

    Ok(Some((callable.instance, signature, dispatch)))
}

fn compiler_known_operation_unavailable(
    storage: TypeId,
    target: TypeId,
    role: CompilerKnownOperationRole,
) -> FactQueryError {
    SemanticQueryFailure::contract(
        SemanticQueryContext::Type(storage),
        SemanticQueryViolation::CompilerKnownOperationUnavailable {
            storage,
            target,
            role,
        },
    )
    .into()
}

fn compiler_known_declaration_unavailable(key: &CompilerKnownDeclarationKey) -> FactQueryError {
    SemanticQueryFailure::contract(
        SemanticQueryContext::CompilerKnownDeclaration(key.clone()),
        SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
    )
    .into()
}

#[cfg(test)]
mod tests {
    use bray_compiler_known::CompilerKnownOperationRole;
    use bray_symbols::{SemanticValueStore, TypeData};

    use super::{compiler_known_declaration_unavailable, compiler_known_operation_unavailable};

    #[test]
    fn missing_storage_contract_retains_types_and_operation_role() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("semantic store must build: {error:?}"));

        let storage = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("storage type must intern: {error:?}"));

        let target = values
            .intern_type(TypeData::tuple([storage]))
            .unwrap_or_else(|error| panic!("target type must intern: {error:?}"));

        let role = CompilerKnownOperationRole::BoxConstruction;

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            compiler_known_operation_unavailable(storage, target, role)
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("CompilerKnownOperationUnavailable"));
    }

    #[test]
    fn missing_storage_member_retains_compiler_known_declaration_key() {
        let Some(key) = bray_compiler_known::CompilerKnownDeclarationKey::try_new("StorageCreate")
        else {
            panic!("test compiler-known declaration key must be valid");
        };

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            compiler_known_declaration_unavailable(&key)
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("Missing"));
    }
}
