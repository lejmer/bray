use bray_bound_tree::{BoundCallResult, ConstructionInputId, ConstructionTarget, ConversionTarget, SelectedConversion};
use bray_ir::{MirCallArgument, MirCallTarget, MirCallableReference};
use bray_symbols::DefaultValueProvider;
use bray_symbols::{AnySymbolId, SymbolGraph};

use super::data::MirInspectionModelError;
use super::operation::{MirInspectionContext, OperationParts};
use super::runtime::runtime_reference;
use super::text::{callable_abi, compact_id, conversion_kind, generated_lifecycle_role};

pub(super) fn call_parts(
    call: &bray_ir::MirCall,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<(), MirInspectionModelError> {
    if call.is_cleanup() {
        parts.attribute("cleanup", "true");
    }

    match call.target() {
        MirCallTarget::Lifecycle { role, ty } => {
            parts.attribute("dispatch", "lifecycle_frame");
            parts.attribute("role", generated_lifecycle_role(*role));
            parts.r#type("owner", *ty, context)?;
        }
        MirCallTarget::Direct(reference) => {
            parts.attribute("dispatch", "direct");
            callable_reference("callee", *reference, parts, context);
        }
        MirCallTarget::Predicate(reference) => {
            parts.attribute("dispatch", "predicate");

            match reference {
                bray_ir::MirPredicateReference::Clause { callable, ordinal } => {
                    parts.attribute("predicate_kind", "clause");
                    parts.attribute("clause", ordinal.raw());
                    callable_reference("owner", *callable, parts, context);
                }
                bray_ir::MirPredicateReference::Predicate(predicate) => {
                    parts.attribute("predicate_kind", "predicate");

                    parts.symbol("predicate", predicate.definition().into_any(), context.symbols);

                    parts.semantic_value(
                        "predicate_substitution",
                        "generic_substitution",
                        predicate.substitution().slot(),
                        None,
                    );
                }
                bray_ir::MirPredicateReference::Condition { condition, input_types } => {
                    parts.attribute("predicate_kind", "condition");
                    parts.semantic_value("condition", "constant_term", condition.slot(), None);

                    for (ordinal, ty) in input_types.iter().enumerate() {
                        parts.r#type(format!("input[{ordinal}]"), *ty, context)?;
                    }
                }
            }
        }
        MirCallTarget::DefaultValue { owner, provider } => {
            parts.attribute("dispatch", "default_value");

            match owner {
                bray_ir::MirDefaultOwner::Callable(callable) => {
                    callable_reference("owner", callable.reference(), parts, context)
                }
                bray_ir::MirDefaultOwner::Type { target, ty } => {
                    construction_target(*target, parts, context)?;
                    parts.r#type("owner", *ty, context)?;
                }
            }

            parts.symbol(
                "default_provider",
                construction_default_provider_symbol(*provider),
                context.symbols,
            );
        }
        MirCallTarget::Runtime(reference) => {
            parts.attribute("dispatch", "runtime");
            runtime_reference("callee", *reference, parts);
        }
        MirCallTarget::Indirect { callee, abi } => {
            parts.attribute("dispatch", "indirect");
            parts.attribute("callable_abi", callable_abi(*abi));
            parts.operand("callee", callee, context)?;
        }
    }

    match call.result() {
        BoundCallResult::Immediate(ty) => {
            parts.attribute("result_mode", "immediate");
            parts.r#type("result", ty, context)?;
        }
        BoundCallResult::LazyFuture(result) => {
            parts.attribute("result_mode", "lazy_future");
            parts.r#type("completion", result.completion_type(), context)?;
            parts.r#type("result", result.future_type(), context)?;
        }
    }

    for argument in call.arguments() {
        match argument {
            MirCallArgument::Receiver { parameter, value } => {
                parts.symbol("receiver_parameter", (*parameter).into(), context.symbols);
                parts.operand("receiver", value, context)?;
            }
            MirCallArgument::Explicit { parameter, ordinal, value } => {
                if let Some(parameter) = parameter {
                    parts.symbol(format!("parameter[{ordinal}]"), (*parameter).into(), context.symbols);
                }

                parts.operand(format!("argument[{ordinal}]"), value, context)?;
            }
        }
    }

    if let Some(behaviors) = call.phase_behaviors() {
        parts.attribute(
            "execution",
            match behaviors.execution() {
                bray_symbols::CallableExecution::Synchronous => "synchronous",
                bray_symbols::CallableExecution::Asynchronous => "asynchronous",
            },
        );

        phase_behavior("invocation", behaviors.invocation(), parts, context.symbols);

        if let Some(deferred) = behaviors.deferred_execution() {
            phase_behavior("deferred", deferred, parts, context.symbols);
        }
    }

    if let Some(contract) = call.contract() {
        match contract {
            bray_symbols::CallableContractTemplate::Source(contract) => {
                parts.attribute("contract_kind", "source");

                parts.symbol("contract_owner", contract.owner().into_any(), context.symbols);

                parts.attribute("contract_expression_count", compact_id(contract.expressions().len()));

                parts.attribute("contract_capability_count", compact_id(contract.capabilities().len()));
            }
            bray_symbols::CallableContractTemplate::Resolved(contract) => {
                parts.attribute("contract_kind", "resolved");

                parts.attribute(
                    "contract_precondition_count",
                    compact_id(contract.invocation_preconditions().len()),
                );

                parts.attribute(
                    "contract_postcondition_count",
                    compact_id(contract.normal_completion_postconditions().len()),
                );
            }
        }
    }

    for (index, witness) in call.dispatch_witnesses().iter().enumerate() {
        parts.semantic_value(
            format!("dispatch_implementation[{index}]"),
            "implementation_instance",
            witness.slot(),
            None,
        );
    }

    for (index, witness) in call.witnesses().iter().enumerate() {
        parts.semantic_value(
            format!("implementation[{index}]"),
            "implementation_instance",
            witness.witness().slot(),
            None,
        );

        parts.r#type(
            format!("implementation_subject[{index}]"),
            witness.requirement().subject(),
            context,
        )?;

        parts.semantic_value(
            format!("implementation_trait[{index}]"),
            "trait_application",
            witness.requirement().trait_application().slot(),
            None,
        );
    }

    Ok(())
}

pub(super) fn callable_reference(
    role: &str,
    reference: MirCallableReference,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) {
    let instance = reference.instance();

    parts.symbol(role, instance.definition().symbol(), context.symbols);

    parts.attribute(format!("{role}_abi"), callable_abi(reference.abi()));

    parts.semantic_value(
        format!("{role}_substitution"),
        "generic_substitution",
        instance.substitution().slot(),
        None,
    );
}

fn phase_behavior(
    role: &str,
    behavior: &bray_symbols::CallablePhaseBehavior,
    parts: &mut OperationParts,
    symbols: &SymbolGraph,
) {
    parts.semantic_value(
        format!("{role}_dependency_contract"),
        "dependency_contract_template",
        behavior.dependency_contract().slot(),
        None,
    );

    for (index, effect) in behavior.effects().iter().enumerate() {
        parts.symbol(format!("{role}_effect[{index}]"), effect.declaration(), symbols);
    }

    for (index, capability) in behavior.capabilities().iter().enumerate() {
        parts.symbol(format!("{role}_capability[{index}]"), capability.declaration(), symbols);
    }

    for (index, requirement) in behavior.execution_requirements().iter().enumerate() {
        parts.symbol(
            format!("{role}_execution_requirement[{index}]"),
            requirement.declaration(),
            symbols,
        );
    }

    parts.attribute(
        format!("{role}_may_cancel"),
        matches!(
            behavior.current_run_cancellation(),
            bray_symbols::CurrentRunCancellation::MayEnter
        ),
    );
}

pub(super) fn construction_target(
    target: ConstructionTarget,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<(), MirInspectionModelError> {
    match target {
        ConstructionTarget::Struct(symbol) => {
            parts.attribute("target_kind", "struct");
            parts.symbol("target", symbol.into(), context.symbols);
        }
        ConstructionTarget::UnionVariant(symbol) => {
            parts.attribute("target_kind", "union_variant");
            parts.symbol("target", symbol.into(), context.symbols);
        }
        ConstructionTarget::TypeForm { callable, requirement, witness } => {
            parts.attribute("target_kind", "type_form");
            callable_instance("target", callable, parts, context.symbols);
            implementation_requirement("target", requirement, parts, context)?;

            parts.semantic_value("target_witness", "implementation_instance", witness.slot(), None);
        }
    }

    Ok(())
}

pub(super) fn conversion_parts(
    role: &str,
    conversion: &SelectedConversion,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<(), MirInspectionModelError> {
    parts.attribute(format!("{role}_kind"), conversion_kind(conversion.target()));
    parts.r#type(format!("{role}_source"), conversion.source_type(), context)?;
    parts.r#type(format!("{role}_target"), conversion.target_type(), context)?;

    match conversion.target() {
        ConversionTarget::Identity
        | ConversionTarget::CallableContract
        | ConversionTarget::NullablePresent
        | ConversionTarget::BuiltInScalar
        | ConversionTarget::CVariadicPromotion => {}
        ConversionTarget::Composite(elements) => {
            for (index, element) in elements.iter().enumerate() {
                conversion_parts(&format!("{role}[{index}]"), element, parts, context)?;
            }
        }
        ConversionTarget::Trait { member, fulfillment, requirement, witness } => {
            callable_instance(&format!("{role}_member"), *member, parts, context.symbols);

            callable_instance(&format!("{role}_fulfillment"), *fulfillment, parts, context.symbols);

            implementation_requirement(role, *requirement, parts, context)?;

            parts.semantic_value(format!("{role}_witness"), "implementation_instance", witness.slot(), None);
        }
        ConversionTarget::TraitConstraint { member, requirement, dispatch } => {
            let (owner, ordinal) = dispatch.constraint().unwrap_or_else(|| {
                panic!("selected trait-constraint conversion requires constraint dispatch: {dispatch:?}")
            });

            callable_instance(&format!("{role}_member"), *member, parts, context.symbols);
            implementation_requirement(role, *requirement, parts, context)?;

            parts.attribute(format!("{role}_constraint_owner"), owner.symbol().kind().as_str());

            parts.attribute(format!("{role}_constraint_ordinal"), ordinal.raw().to_string());
        }
    }

    Ok(())
}

fn callable_instance(
    role: &str,
    callable: bray_symbols::CallableInstanceData,
    parts: &mut OperationParts,
    symbols: &SymbolGraph,
) {
    parts.symbol(role, callable.definition().symbol(), symbols);

    parts.semantic_value(
        format!("{role}_substitution"),
        "generic_substitution",
        callable.substitution().slot(),
        None,
    );
}

fn implementation_requirement(
    role: &str,
    requirement: bray_symbols::ImplementationRequirementKey,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<(), MirInspectionModelError> {
    parts.r#type(format!("{role}_requirement_subject"), requirement.subject(), context)?;

    parts.semantic_value(
        format!("{role}_requirement_trait"),
        "trait_application",
        requirement.trait_application().slot(),
        None,
    );

    Ok(())
}

pub(super) const fn construction_input_symbol(input: ConstructionInputId) -> AnySymbolId {
    match input {
        ConstructionInputId::StructField(field) => AnySymbolId::StructField(field),
        ConstructionInputId::UnionPayloadField(field) => AnySymbolId::UnionPayloadField(field),
        ConstructionInputId::CallableParameter(parameter) => AnySymbolId::CallableParameter(parameter),
    }
}

const fn construction_default_provider_symbol(provider: DefaultValueProvider) -> AnySymbolId {
    match provider {
        DefaultValueProvider::StructField(provider) => AnySymbolId::StructFieldDefaultProvider(provider),
        DefaultValueProvider::UnionPayload(provider) => AnySymbolId::UnionPayloadDefaultProvider(provider),
        DefaultValueProvider::CallableParameter(provider) => AnySymbolId::CallableParameterDefaultProvider(provider),
    }
}

pub(super) fn construction_input(input: ConstructionInputId) -> &'static str {
    match input {
        ConstructionInputId::StructField(_) => "struct_field",
        ConstructionInputId::UnionPayloadField(_) => "union_payload_field",
        ConstructionInputId::CallableParameter(_) => "callable_parameter",
    }
}
