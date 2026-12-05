use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundExpressionId, BoundUnit, CheckedExpressionSemantics, SemanticSelection,
};
use bray_symbols::SemanticValueStore;

use crate::ExecutionCondition;

use super::expression_condition;

#[expect(
    clippy::too_many_arguments,
    reason = "condition normalization consumes independent path, pattern, evaluation and predicate facts"
)]
pub(super) fn selected_condition(
    unit: &BoundUnit,
    semantics: &CheckedExpressionSemantics,
    values: &SemanticValueStore,
    known: &bray_symbols::AvailableCompilerKnownSymbols,
    storage: Option<&bray_bound_tree::StoragePlan>,
    literals: &BTreeMap<BoundExpressionId, ExecutionCondition>,
    patterns: &BTreeMap<
        bray_bound_tree::BoundPatternId,
        (bray_bound_tree::BoundOperator, ExecutionCondition),
    >,
    current: &(impl crate::execution_guarantees::ExecutionValues + ?Sized),
    evaluated: &impl Fn(BoundExpressionId) -> Option<ExecutionCondition>,
    expression: BoundExpressionId,
    predicates: Option<
        &BTreeMap<bray_symbols::PredicateInstanceData, crate::PredicateConditionInput>,
    >,
) -> Option<ExecutionCondition> {
    if let Some(SemanticSelection::Call(call)) = semantics.selections().expression(expression) {
        return Some(selected_call_condition(
            values,
            predicates,
            expression,
            call,
            || call_argument_conditions(
                call, unit, semantics, values, known, storage, literals, patterns, current, evaluated, predicates,
            ),
        ));
    }

    if let Some(SemanticSelection::Predicate(predicate)) =
        semantics.selections().expression(expression)
    {
        let mut arguments = predicate
            .arguments()
            .iter()
            .map(|argument| {
                let condition = expression_condition(
                    unit,
                    semantics,
                    values,
                    known,
                    storage,
                    literals,
                    patterns,
                    current,
                    evaluated,
                    argument.expression(),
                    predicates,
                );

                let condition = condition.argument_value(matches!(
                    values.type_data(argument.ty()),
                    bray_symbols::TypeData::Borrow { .. }
                ));

                (argument.parameter(), condition)
            })
            .collect::<Vec<_>>();

        arguments.sort_by_key(|(parameter, _)| *parameter);

        return Some(predicate_condition(
            values,
            predicates,
            bray_symbols::PredicateInstanceData::new(
                predicate.predicate(),
                predicate.substitution(),
            ),
            arguments.into_iter().map(|(_, value)| value).collect(),
        ));
    }

    None
}

pub(crate) fn selected_call_condition(
    values: &SemanticValueStore,
    predicates: Option<
        &BTreeMap<bray_symbols::PredicateInstanceData, crate::PredicateConditionInput>,
    >,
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
        && matches!(
            conversion.target(),
            bray_bound_tree::ConversionTarget::Identity
        )
    {
        return arguments()
            .into_iter()
            .next()
            .expect("pointer projection has its single input");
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
                bray_bound_tree::SelectedArgument::Explicit {
                    ordinal,
                    conversion,
                    ..
                } => (*ordinal, conversion.target_type()),
                bray_bound_tree::SelectedArgument::Default { ordinal, ty, .. } => (*ordinal, *ty),
            };

            let index = usize::try_from(ordinal).expect("input ordinal fits host")
                + usize::from(call.receiver().is_some());

            arguments[index] = arguments[index].clone().argument_value(matches!(
                values.type_data(ty),
                bray_symbols::TypeData::Borrow { .. }
            ));
        }

        arguments
    };

    if let bray_bound_tree::BoundCallableTarget::Predicate(predicate) = call.target() {
        return predicate_condition(
            values,
            predicates,
            predicate,
            argument_values(),
        );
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
            call.dispatch_implementation()
                .map(|witness| *values.implementation_instance_data(witness)),
            call.resolution()
                .implementation_witnesses()
                .iter()
                .map(|witness| *values.implementation_instance_data(*witness)),
            arguments,
            match call.resolution().result() {
                bray_bound_tree::BoundCallResult::Immediate(ty) =>
                    Some(crate::execution_guarantees::ExecutionCallResult::new(values, ty)),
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

#[expect(
    clippy::too_many_arguments,
    reason = "argument normalization consumes independent path, pattern, evaluation and predicate facts"
)]
fn call_argument_conditions(
    call: &bray_bound_tree::SelectedCall,
    unit: &BoundUnit,
    semantics: &CheckedExpressionSemantics,
    values: &SemanticValueStore,
    known: &bray_symbols::AvailableCompilerKnownSymbols,
    storage: Option<&bray_bound_tree::StoragePlan>,
    literals: &BTreeMap<BoundExpressionId, ExecutionCondition>,
    patterns: &BTreeMap<
        bray_bound_tree::BoundPatternId,
        (bray_bound_tree::BoundOperator, ExecutionCondition),
    >,
    current: &(impl crate::execution_guarantees::ExecutionValues + ?Sized),
    evaluated: &impl Fn(BoundExpressionId) -> Option<ExecutionCondition>,
    predicates: Option<
        &BTreeMap<bray_symbols::PredicateInstanceData, crate::PredicateConditionInput>,
    >,
) -> Vec<ExecutionCondition> {
    let mut arguments = Vec::new();

    if let Some(receiver) = call.receiver() {
        arguments.push(expression_condition(
            unit,
            semantics,
            values,
            known,
            storage,
            literals,
            patterns,
            current,
            evaluated,
            receiver.expression(),
            predicates,
        ));
    }

    let mut parameters = call
        .arguments()
        .iter()
        .map(|argument| match argument {
            bray_bound_tree::SelectedArgument::Explicit {
                expression,
                ordinal,
                conversion,
                ..
            } if matches!(
                conversion.target(),
                bray_bound_tree::ConversionTarget::Identity
                    | bray_bound_tree::ConversionTarget::CallableContract
                    | bray_bound_tree::ConversionTarget::BuiltInScalar
                    | bray_bound_tree::ConversionTarget::NullablePresent
            ) =>
            {
                let condition = expression_condition(
                    unit,
                    semantics,
                    values,
                    known,
                    storage,
                    literals,
                    patterns,
                    current,
                    evaluated,
                    *expression,
                    predicates,
                );

                let condition =
                    if *conversion.target() == bray_bound_tree::ConversionTarget::NullablePresent {
                        condition.present()
                    } else {
                        condition
                    };

                (*ordinal, condition)
            }
            bray_bound_tree::SelectedArgument::Explicit { ordinal, .. }
            | bray_bound_tree::SelectedArgument::Default { ordinal, .. } => {
                (*ordinal, ExecutionCondition::unknown())
            }
        })
        .collect::<Vec<_>>();

    parameters.sort_by_key(|(ordinal, _)| *ordinal);
    arguments.extend(parameters.into_iter().map(|(_, value)| value));

    for argument in call.arguments() {
        if let bray_bound_tree::SelectedArgument::Default {
            provider, ordinal, ..
        } = argument
        {
            let place = bray_bound_tree::BoundReferenceTarget::Surface((*provider).into()).into();

            if let Some(meaning) = current.get_value(&place) {
                let meaning = match call.resolution().declaration_source() {
                    Some(callable) => crate::substitute_execution_condition(
                        values,
                        meaning,
                        callable.substitution(),
                    )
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
                    &|name| {
                        name
                            .value_in(&inputs)
                            .unwrap_or_else(ExecutionCondition::unknown)
                    },
                    &ExecutionCondition::unknown(),
                );
            }
        }
    }

    arguments
}

fn predicate_condition(
    values: &SemanticValueStore,
    predicates: Option<
        &BTreeMap<bray_symbols::PredicateInstanceData, crate::PredicateConditionInput>,
    >,
    predicate: bray_symbols::PredicateInstanceData,
    arguments: Vec<ExecutionCondition>,
) -> ExecutionCondition {
    if let Some(term) = predicates
        .and_then(|predicates| predicates.get(&predicate))
        .and_then(|predicate| predicate.condition())
    {
        return crate::execution_guarantees::portable::decode(values, term, &arguments)
            .expect("checked predicate terms belong to this semantic value store");
    }

    ExecutionCondition::predicate(predicate.definition(), predicate.substitution(), arguments)
}
