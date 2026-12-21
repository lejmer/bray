use std::collections::BTreeMap;

use bray_bound_tree::{BoundExpressionId, SemanticSelection};
use bray_symbols::SemanticValueStore;

use crate::ExecutionCondition;

use super::expression::{Normalization, expression_condition};

pub(super) fn selected_condition<V, E>(
    normalization: &Normalization<'_, V, E>,
    expression: BoundExpressionId,
) -> Option<ExecutionCondition>
where
    V: crate::execution_guarantees::ExecutionValues + ?Sized,
    E: Fn(BoundExpressionId) -> Option<ExecutionCondition>,
{
    let Normalization { semantics, values, predicates, .. } = *normalization;

    if let Some(SemanticSelection::Call(call)) = semantics.selections().expression(expression) {
        return Some(selected_call_condition(values, predicates, expression, call, || {
            call_argument_conditions(call, normalization)
        }));
    }

    if let Some(SemanticSelection::Predicate(predicate)) = semantics.selections().expression(expression) {
        let mut arguments = predicate
            .arguments()
            .iter()
            .map(|argument| {
                let condition = expression_condition(normalization, argument.expression());

                let condition = condition
                    .argument_value(matches!(values.type_data(argument.ty()), bray_symbols::TypeData::Borrow { .. }));

                (argument.parameter(), condition)
            })
            .collect::<Vec<_>>();

        arguments.sort_by_key(|(parameter, _)| *parameter);

        return Some(predicate_condition(
            values,
            predicates,
            bray_symbols::PredicateInstanceData::new(predicate.predicate(), predicate.substitution()),
            arguments.into_iter().map(|(_, value)| value).collect(),
        ));
    }

    None
}

pub(crate) fn selected_call_condition(
    values: &SemanticValueStore,
    predicates: Option<&BTreeMap<bray_symbols::PredicateInstanceData, crate::PredicateConditionInput>>,
    expression: BoundExpressionId,
    call: &bray_bound_tree::SelectedCall,
    arguments: impl FnOnce() -> Vec<ExecutionCondition>,
) -> ExecutionCondition {
    use bray_compiler_known::ImplementationHook as Hook;

    if matches!(
        call.implementation_hook(),
        Some(
            Hook::RawPointerReinterpret
                | Hook::FunctionPointerReinterpret
                | Hook::FunctionPointerFromData
                | Hook::FunctionPointerToData
                | Hook::RawPointerByteAddress
        )
    ) && let [bray_bound_tree::SelectedArgument::Explicit { conversion, .. }] = call.arguments()
        && matches!(conversion.target(), bray_bound_tree::ConversionTarget::Identity)
    {
        return arguments().into_iter().next().expect("pointer projection has its single input");
    }

    let argument_values = || {
        let mut arguments = arguments();

        if let Some(receiver) = call.receiver() {
            arguments[0] = arguments[0].clone().argument_value(matches!(
                values.type_data(receiver.target_type()),
                bray_symbols::TypeData::Borrow { .. }
            ));
        }

        for input in call.arguments() {
            let (ordinal, ty) = match input {
                bray_bound_tree::SelectedArgument::Explicit { ordinal, conversion, .. } => {
                    (*ordinal, conversion.target_type())
                }
                bray_bound_tree::SelectedArgument::Default { ordinal, ty, .. } => (*ordinal, *ty),
            };

            let index =
                usize::try_from(ordinal).expect("input ordinal fits host") + usize::from(call.receiver().is_some());

            arguments[index] = arguments[index]
                .clone()
                .argument_value(matches!(values.type_data(ty), bray_symbols::TypeData::Borrow { .. }));
        }

        arguments
    };

    if let bray_bound_tree::BoundCallableTarget::Predicate(predicate) = call.target() {
        return predicate_condition(values, predicates, predicate, argument_values());
    }

    if call.implementation_hook() == Some(Hook::SequenceLength)
        && let Some(receiver) = call.receiver()
        && let bray_bound_tree::BoundCallResult::Immediate(ty) = call.resolution().result()
        && let Some(length) = array_length(values, receiver.source_type(), ty)
    {
        return length;
    }

    let observed_intrinsic = matches!(
        call.implementation_hook(),
        Some(Hook::SequenceLength | Hook::SequenceIsEmpty | Hook::RawPointerIsNull)
    );

    if let Some(callable) = call.resolution().declaration_source()
        && (observed_intrinsic || call.constness() == bray_symbols::CallableConstness::Constant)
    {
        // Predicate terms and runtime observations use the same selected borrow
        // inputs. A reference value must not become a different const-call key.
        let mut arguments = argument_values();

        if observed_intrinsic {
            let kind = if call.implementation_hook() == Some(Hook::RawPointerIsNull) {
                crate::execution_guarantees::ExecutionDescriptorKind::Value
            } else {
                crate::execution_guarantees::ExecutionDescriptorKind::Reference
            };

            for value in &mut arguments {
                *value = value.descriptor(kind);
            }
        }

        let condition = ExecutionCondition::call(
            callable,
            call.implementation(),
            call.resolution().implementation_witnesses().iter().copied(),
            arguments,
            match call.resolution().result() {
                bray_bound_tree::BoundCallResult::Immediate(ty) => {
                    Some(crate::execution_guarantees::ExecutionCallResult::new(values, ty))
                }
                _ => None,
            },
        );

        return if condition == ExecutionCondition::unknown() {
            ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression))
        } else {
            condition
        };
    }

    ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression))
}

/// Returns the function that gives the length of a slice, and the type of its result.
pub(crate) fn sequence_length<C: crate::CheckerRequestContext + ?Sized>(
    request: crate::CheckerUnitView<'_, C>,
) -> Option<(
    bray_symbols::CallableInstanceData,
    crate::execution_guarantees::ExecutionCallResult,
)> {
    let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new("SequenceLength")
        .expect("closed sequence length key must be valid");

    let symbol = *request
        .context()
        .available_compiler_known_symbols()
        .provider()
        .declaration_symbols()
        .get(&key)?;

    let definition =
        bray_symbols::CallableDefinitionId::try_new(symbol).expect("the sequence length declaration is callable");

    let owner = bray_symbols::GenericOwnerId::try_new(symbol)
        .expect("the sequence length declaration owns an empty substitution");

    let substitution = bray_symbols::GenericSubstitutionData::try_new(owner, [], [])
        .expect("sequence length has no generic parameters");

    let substitution = request
        .semantic_values()
        .intern_generic_substitution(substitution)
        .expect("the sequence length substitution belongs to this semantic store");

    let length =
        crate::representation::representation_type(request, bray_compiler_known::RepresentationRole::ScalarUsize);

    Some((
        bray_symbols::CallableInstanceData::new(definition, substitution),
        crate::execution_guarantees::ExecutionCallResult::new(request.semantic_values(), length),
    ))
}

/// The length of a fixed-size array or a borrow of one, which is its extent `N`.
pub(crate) fn array_length(
    values: &SemanticValueStore,
    ty: bray_symbols::TypeId,
    length_type: bray_symbols::TypeId,
) -> Option<ExecutionCondition> {
    let bray_symbols::TypeData::Array { length, .. } = values.type_data(values.unborrowed_type(ty)) else {
        return None;
    };

    Some(match values.constant_term_integer(*length) {
        Some(length) => ExecutionCondition::new(crate::ExecutionConditionKind::Literal(std::sync::Arc::new(
            bray_symbols::ConstantValueData::new(length_type, bray_symbols::ConstantValueKind::Integer(length)),
        ))),
        None => crate::execution_guarantees::execution_condition_from_term(values, *length, &[])
            .expect("checked array extent belongs to this semantic store"),
    })
}

fn call_argument_conditions<V, E>(
    call: &bray_bound_tree::SelectedCall,
    normalization: &Normalization<'_, V, E>,
) -> Vec<ExecutionCondition>
where
    V: crate::execution_guarantees::ExecutionValues + ?Sized,
    E: Fn(BoundExpressionId) -> Option<ExecutionCondition>,
{
    let Normalization { values, current, .. } = *normalization;

    let mut arguments = Vec::new();

    if let Some(receiver) = call.receiver() {
        arguments.push(expression_condition(normalization, receiver.expression()));
    }

    let mut parameters = call
        .arguments()
        .iter()
        .map(|argument| match argument {
            bray_bound_tree::SelectedArgument::Explicit { expression, ordinal, conversion, .. }
                if matches!(
                    conversion.target(),
                    bray_bound_tree::ConversionTarget::Identity
                        | bray_bound_tree::ConversionTarget::CallableContract
                        | bray_bound_tree::ConversionTarget::BuiltInScalar
                        | bray_bound_tree::ConversionTarget::NullablePresent
                ) =>
            {
                let condition = expression_condition(normalization, *expression);

                let condition = if *conversion.target() == bray_bound_tree::ConversionTarget::NullablePresent {
                    condition.present()
                } else {
                    condition
                };

                (*ordinal, condition)
            }
            bray_bound_tree::SelectedArgument::Explicit { ordinal, .. }
            | bray_bound_tree::SelectedArgument::Default { ordinal, .. } => (*ordinal, ExecutionCondition::unknown()),
        })
        .collect::<Vec<_>>();

    parameters.sort_by_key(|(ordinal, _)| *ordinal);
    arguments.extend(parameters.into_iter().map(|(_, value)| value));

    for argument in call.arguments() {
        if let bray_bound_tree::SelectedArgument::Default { provider, ordinal, .. } = argument {
            let place = bray_bound_tree::BoundReferenceTarget::Surface((*provider).into()).into();

            if let Some(meaning) = current.get_value(&place) {
                let meaning = match call.resolution().declaration_source() {
                    Some(callable) => crate::substitute_execution_condition(values, meaning, callable.substitution())
                        .expect("checked default application belongs to this semantic store"),
                    None => meaning.clone(), // Lexical anonymous input paths are already selected.
                };

                let inputs: std::collections::BTreeMap<_, _> = arguments
                    .iter()
                    .enumerate()
                    .map(|(ordinal, value)| {
                        (
                            crate::ValueName::argument(bray_symbols::SymbolOrdinal::new(
                                u32::try_from(ordinal).expect("argument ordinal fits"),
                            )),
                            value.clone(),
                        )
                    })
                    .collect();

                arguments[usize::try_from(*ordinal).expect("default ordinal fits")
                    + usize::from(call.receiver().is_some())] = meaning.substitute(
                    &|name| name.value_in(&inputs).unwrap_or_else(ExecutionCondition::unknown),
                    &ExecutionCondition::unknown(),
                );
            }
        }
    }

    arguments
}

fn predicate_condition(
    values: &SemanticValueStore,
    predicates: Option<&BTreeMap<bray_symbols::PredicateInstanceData, crate::PredicateConditionInput>>,
    predicate: bray_symbols::PredicateInstanceData,
    arguments: Vec<ExecutionCondition>,
) -> ExecutionCondition {
    let declared = predicates.and_then(|predicates| predicates.get(&predicate));

    if let Some(term) = declared.and_then(|declared| declared.condition()) {
        return crate::execution_guarantees::portable::decode_references(values, term, &arguments)
            .expect("checked predicate terms belong to this semantic value store");
    }

    let condition = ExecutionCondition::predicate(predicate.definition(), predicate.substitution(), arguments);

    if declared.is_some_and(|declared| declared.domain() == bray_symbols::PredicateDomain::Trusted) {
        ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(condition)))
    } else {
        condition
    }
}
