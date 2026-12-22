use bray_binder::SymbolQueryProvider;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    CallableConstness, CallableExecution, CallableParameterTypeTemplate, CallableSignatureQuery, CallableSignatureTemplate,
    CallableSymbolId, CallableTypeTemplate, RuntimeDefaultPresence, SymbolQueryRequest, TypeData,
    TypeExpressionTemplate,
};

use crate::compilation::binder::binding_query_error;
use crate::fact::FactQueryError;

use super::check::{CompatibilityContext, fulfillment_self_context, generic_surfaces_are_compatible, resolve_query};
use super::contract::callable_contract_mismatch;
use super::mismatch::TraitFulfillmentMismatch;
use super::types::type_templates_are_compatible;

pub(in crate::compilation::implementation::conformance) fn callable_is_compatible(
    context: &CompatibilityContext<'_, '_>,
    requirement: CallableSymbolId,
    fulfillment: CallableSymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<TraitFulfillmentMismatch>, FactQueryError> {
    let symbols = context.symbols;
    let imported = context.imported;
    let values = context.values;
    let binding_context = context.binding_context;
    let fulfillment_context = fulfillment_self_context(binding_context, fulfillment.into_any())?;

    let requirement_signature = resolve_query!(binding_context, diagnostics, CallableSignatureQuery, requirement);

    let fulfillment_signature = resolve_query!(binding_context, diagnostics, CallableSignatureQuery, fulfillment);

    let (generic_mismatch, generic_substitution) =
        generic_surfaces_are_compatible(context, requirement.into_any(), fulfillment.into_any(), diagnostics)?;

    if let Some(mismatch) = generic_mismatch {
        return Ok(Some(TraitFulfillmentMismatch::Generic(mismatch)));
    }

    let requirement_type = callable_type_template(values, requirement.into_any(), requirement_signature.value())?;

    let fulfillment_type = callable_type_template(values, fulfillment.into_any(), fulfillment_signature.value())?;

    let required_receiver = requirement_signature.value().receiver().map(|receiver| receiver.mode());

    let provided_receiver = fulfillment_signature.value().receiver().map(|receiver| receiver.mode());

    if required_receiver != provided_receiver {
        return Ok(Some(TraitFulfillmentMismatch::Receiver {
            required: required_receiver,
            provided: provided_receiver,
        }));
    }

    // An implementation may be `const` where the trait doesn't ask for it.
    if requirement_type.constness() == CallableConstness::Constant
        && fulfillment_type.constness() != CallableConstness::Constant
    {
        return Ok(Some(TraitFulfillmentMismatch::CallableConstness {
            required: requirement_type.constness(),
            provided: fulfillment_type.constness(),
        }));
    }

    if requirement_type.execution() != fulfillment_type.execution() {
        return Ok(Some(TraitFulfillmentMismatch::CallableExecution {
            required: requirement_type.execution(),
            provided: fulfillment_type.execution(),
        }));
    }

    if requirement_type.trust() != fulfillment_type.trust() {
        return Ok(Some(TraitFulfillmentMismatch::CallableTrust {
            required: requirement_type.trust(),
            provided: fulfillment_type.trust(),
        }));
    }

    if requirement_type.abi() != fulfillment_type.abi() {
        return Ok(Some(TraitFulfillmentMismatch::CallableAbi {
            required: requirement_type.abi(),
            provided: fulfillment_type.abi(),
        }));
    }

    let storage_constructor = bray_compiler_known::CompilerKnownDeclarationKey::try_new("StorageCreate")
        .and_then(|key| {
            binding_context
                .compilation()
                .available_compiler_known_symbols()
                .declaration_symbol::<bray_symbols::TraitCallableMemberSymbolId>(&key)
        })
        .is_some_and(|member| requirement == member.into());

    // Storage construction retains the required value prefix and declares policy-specific
    // arguments on the fulfillment. Ordinary trait callables still require identical arity.
    if requirement_type.parameters().len() != fulfillment_type.parameters().len()
        && (!storage_constructor || fulfillment_type.parameters().len() < requirement_type.parameters().len())
    {
        return Ok(Some(TraitFulfillmentMismatch::CallableParameterCount {
            required: requirement_type.parameters().len(),
            provided: fulfillment_type.parameters().len(),
        }));
    }

    for (ordinal, (requirement, fulfillment)) in requirement_type
        .parameters()
        .iter()
        .zip(fulfillment_type.parameters())
        .enumerate()
    {
        if requirement.name() != fulfillment.name() {
            return Ok(Some(TraitFulfillmentMismatch::CallableParameterName {
                ordinal,
                required: bray_diagnostics::DiagnosticName::of(requirement.name()),
                provided: bray_diagnostics::DiagnosticName::of(fulfillment.name()),
            }));
        }

        if requirement.position() != fulfillment.position() {
            return Ok(Some(TraitFulfillmentMismatch::CallableParameterPosition {
                ordinal,
                required: requirement.position(),
                provided: fulfillment.position(),
            }));
        }

        if requirement.mode() != fulfillment.mode() {
            return Ok(Some(TraitFulfillmentMismatch::CallableParameterMode {
                ordinal,
                required: requirement.mode(),
                provided: fulfillment.mode(),
            }));
        }

        if !type_templates_are_compatible(
            context,
            fulfillment_context,
            generic_substitution,
            requirement.ty(),
            fulfillment.ty(),
        )? {
            return Ok(Some(TraitFulfillmentMismatch::CallableParameterType {
                ordinal,
                required: requirement.ty().clone(),
                provided: fulfillment.ty().clone(),
            }));
        }
    }

    // Where the trait member returns `T?`, the implementation member can return `T`. An asynchronous member can't yet: its
    // callers hold a future of `T?`, and nothing turns a future of `T` into one.
    let present_result = match requirement_type.result() {
        _ if fulfillment_type.execution() == CallableExecution::Asynchronous => None,
        TypeExpressionTemplate::Nullable(target) => Some(target.as_ref().clone()),
        TypeExpressionTemplate::Resolved(ty) => match values.type_data(*ty) {
            TypeData::Nullable(target) => Some(TypeExpressionTemplate::Resolved(*target)),
            _ => None,
        },
        _ => None,
    };

    let result_is_compatible = type_templates_are_compatible(
        context,
        fulfillment_context,
        generic_substitution,
        requirement_type.result(),
        fulfillment_type.result(),
    )? || match present_result {
        Some(target) => type_templates_are_compatible(
            context,
            fulfillment_context,
            generic_substitution,
            &target,
            fulfillment_type.result(),
        )?,
        None => false,
    };

    if !result_is_compatible {
        return Ok(Some(TraitFulfillmentMismatch::CallableResultType {
            required: requirement_type.result().clone(),
            provided: fulfillment_type.result().clone(),
        }));
    }

    if let Some(mismatch) = parameter_default_mismatch(
        symbols,
        imported,
        requirement_signature.value().parameters(),
        fulfillment_signature
            .value()
            .parameters()
            .get(..requirement_signature.value().parameters().len())
            .ok_or_else(|| {
                callable_signature_error(
                    fulfillment.into_any(),
                    bray_symbols::CallableSignatureTemplateError::InvalidCallableType,
                )
            })?,
    )? {
        return Ok(Some(mismatch));
    }

    let contract_mismatch =
        callable_contract_mismatch(context, generic_substitution, requirement, fulfillment, diagnostics)?;

    Ok(contract_mismatch.map(TraitFulfillmentMismatch::CallableContract))
}

fn callable_type_template(
    values: &bray_symbols::SemanticValueStore,
    callable: bray_symbols::AnySymbolId,
    signature: &CallableSignatureTemplate,
) -> Result<CallableTypeTemplate, FactQueryError> {
    match signature.callable_type() {
        TypeExpressionTemplate::Callable(callable) => Ok(callable.clone()),
        TypeExpressionTemplate::Resolved(ty) => {
            let data = values.type_data(*ty);

            let TypeData::Callable(callable_data) = data else {
                return Err(callable_signature_error(
                    callable,
                    bray_symbols::CallableSignatureTemplateError::InvalidCallableType,
                ));
            };

            let parameter_types = signature
                .parameter_type_templates(values)
                .map_err(|cause| callable_signature_error(callable, cause))?;

            let parameters = callable_data.parameters().iter().zip(parameter_types).map(|(parameter, ty)| {
                CallableParameterTypeTemplate::new(parameter.name().clone(), parameter.position(), parameter.mode(), ty)
            });

            Ok(CallableTypeTemplate::new(
                parameters,
                signature.result().clone(),
                callable_data.constness(),
                callable_data.trust(),
                callable_data.abi(),
                callable_data.execution(),
            )
            .with_variadic(callable_data.is_variadic())
            .with_phase_behaviors(callable_data.phase_behaviors().clone()))
        }
        _ => Err(callable_signature_error(
            callable,
            bray_symbols::CallableSignatureTemplateError::InvalidCallableType,
        )),
    }
}

pub(super) fn callable_signature_error(
    callable: bray_symbols::AnySymbolId,
    cause: bray_symbols::CallableSignatureTemplateError,
) -> FactQueryError {
    panic!(
        "semantic CallableSignature construction failed: callable={:?}, cause={:?}",
        Some(callable),
        cause
    )
}

fn parameter_default_mismatch(
    symbols: &bray_symbols::SymbolGraph,
    imported: Option<&bray_symbols::ImportedSymbolSkeleton>,
    requirement: &[bray_symbols::CallableParameterSymbolId],
    fulfillment: &[bray_symbols::CallableParameterSymbolId],
) -> Result<Option<TraitFulfillmentMismatch>, FactQueryError> {
    if requirement.len() != fulfillment.len() {
        return Ok(Some(TraitFulfillmentMismatch::CallableParameterCount {
            required: requirement.len(),
            provided: fulfillment.len(),
        }));
    }

    for (ordinal, (requirement, fulfillment)) in requirement.iter().zip(fulfillment).enumerate() {
        let requirement = symbols
            .callable_parameter(*requirement)
            .or_else(|| imported.and_then(|symbols| symbols.callable_parameter(*requirement)))
            .ok_or_else(|| {
                crate::compilation::SemanticQueryFailure::contract(
                    crate::compilation::SemanticQueryContext::Symbol((*requirement).into()),
                    crate::compilation::SemanticQueryViolation::Missing(crate::compilation::SemanticDataKind::Symbol),
                )
            })?;

        let fulfillment = symbols
            .callable_parameter(*fulfillment)
            .or_else(|| imported.and_then(|symbols| symbols.callable_parameter(*fulfillment)))
            .ok_or_else(|| {
                crate::compilation::SemanticQueryFailure::contract(
                    crate::compilation::SemanticQueryContext::Symbol((*fulfillment).into()),
                    crate::compilation::SemanticQueryViolation::Missing(crate::compilation::SemanticDataKind::Symbol),
                )
            })?;

        let required = matches!(requirement.default_presence(), RuntimeDefaultPresence::Present);

        let provided = matches!(fulfillment.default_presence(), RuntimeDefaultPresence::Present);

        if required != provided {
            return Ok(Some(TraitFulfillmentMismatch::CallableParameterDefault {
                ordinal,
                required,
                provided,
            }));
        }
    }

    Ok(None)
}
