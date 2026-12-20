use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_checker::resolve_callable_signature_template;
use bray_compiler_known::{CompilerKnownDeclarationKey, CompilerKnownOperationRole};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnySymbolId, CallableInstanceData, CallableSignature, CallableSignatureQuery, GenericArgument,
    GenericParameterSymbolId, ImplementationInstanceId, ImplementationRequirementKey, ImplementationSelection,
    SymbolQueryRequest, TraitCallableMemberSymbolId, TypeId,
};

use super::super::Compilation;
use super::super::binder::{CompilationBindingContext, binding_query_error};
use super::super::implementation::{
    implementation_callable_instance, implementation_fulfillments, implementation_requirement,
};
use super::query::symbol_contract_failure;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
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

    let selected = compilation.implementation_selection_result_with_cancellation(requirement, cancellation)?;

    let mut diagnostics = DiagnosticBag::new().merged(selected.diagnostics());

    let ImplementationSelection::Selected(witness) = selected.value() else {
        return Ok(DiagnosticResult::new(None, diagnostics));
    };

    let implementation = binding_context.semantic_values().implementation_instance_data(*witness);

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
        .map(|signature| super::signature::substitute_callable_self(binding_context, signature, self_context, storage))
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
) -> Result<Option<(CallableInstanceData, CallableSignature, ImplementationRequirementKey)>, FactQueryError> {
    let contract = compilation
        .available_compiler_known_symbols()
        .operation_contract(CompilerKnownOperationRole::BoxConstruction)
        .ok_or_else(|| {
            compiler_known_operation_unavailable(storage, target, CompilerKnownOperationRole::BoxConstruction)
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

    if !super::access::is_constrained(&constraints, requirement) {
        return Ok(None);
    }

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

    Ok(Some((callable.instance, signature, requirement)))
}

fn compiler_known_operation_unavailable(
    storage: TypeId,
    target: TypeId,
    role: CompilerKnownOperationRole,
) -> FactQueryError {
    SemanticQueryFailure::contract(
        SemanticQueryContext::Type(storage),
        SemanticQueryViolation::CompilerKnownOperationUnavailable { storage, target, role },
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
        let values =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store must build: {error:?}"));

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
        let Some(key) = bray_compiler_known::CompilerKnownDeclarationKey::try_new("StorageCreate") else {
            panic!("test compiler-known declaration key must be valid");
        };

        let panic =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compiler_known_declaration_unavailable(&key)))
                .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("Missing"));
    }
}

/// Selects the built-in declaration whose contract an access of a raw place of `pointee` meets, with its signature for
/// that type.
pub(in crate::compilation) fn raw_place_callable(
    compilation: &Compilation,
    binding_context: &CompilationBindingContext<'_>,
    pointee: TypeId,
    key: &CompilerKnownDeclarationKey,
    cancellation: &CancellationToken,
) -> Result<DiagnosticResult<(CallableInstanceData, CallableSignature)>, FactQueryError> {
    let function: bray_symbols::FunctionSymbolId = compilation
        .available_compiler_known_symbols()
        .declaration_symbol(key)
        .unwrap_or_else(|| panic!("a raw place access has a built-in contract declaration, key: {key:?}"));

    let parameters = super::super::binder::generic_parameter_ids(binding_context.symbols(), function.into())
        .map_err(binding_query_error)?;

    let values = binding_context.semantic_values();

    let substitution = values
        .intern_generic_substitution(
            bray_symbols::GenericSubstitutionData::try_new(
                bray_symbols::GenericOwnerId::try_new(function.into())
                    .expect("a built-in function owns its generic parameters"),
                parameters,
                [GenericArgument::Type(pointee)],
            )
            .expect("a raw place contract declaration takes the pointee as its one generic argument"),
        )
        .map_err(FactQueryError::SemanticValueStore)?;

    let callable: CallableInstanceData = CallableInstanceData::new(
        bray_symbols::CallableDefinitionId::try_new(function.into())
            .expect("a built-in function is a callable definition"),
        substitution,
    );

    let signature = binding_context
        .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(
            callable.definition().callable_symbol(),
        ))
        .map_err(binding_query_error)?;

    let mut diagnostics = signature.diagnostics().clone();

    let checked = compilation.checked_constant_terms_for_templates_with_cancellation(
        [signature.value().callable_type(), signature.value().result()],
        cancellation,
    )?;

    diagnostics = diagnostics.merged(checked.diagnostics());

    let signature =
        resolve_callable_signature_template(values, signature.value(), callable.substitution(), checked.value())
            .expect("a built-in raw place contract declaration has a complete signature");

    Ok(DiagnosticResult::new((callable, signature), diagnostics))
}
