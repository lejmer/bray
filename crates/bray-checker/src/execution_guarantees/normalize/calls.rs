use std::collections::BTreeMap;

use bray_bound_tree::{BoundExpressionId, SemanticSelection};
use bray_symbols::SemanticValueStore;

use crate::ExecutionCondition;
use crate::execution_guarantees::{ExecutionCallResult, ExecutionCallee};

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

    if let Some(callable) = call.resolution().known_declaration()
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
pub(crate) fn sequence_length(
    values: &SemanticValueStore,
    known: &bray_symbols::AvailableCompilerKnownSymbols,
) -> Option<(
    bray_symbols::CallableInstanceData,
    crate::execution_guarantees::ExecutionCallResult,
)> {
    let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new("SequenceLength")
        .expect("closed sequence length key must be valid");

    let symbol = *known.provider().declaration_symbols().get(&key)?;

    let definition =
        bray_symbols::CallableDefinitionId::try_new(symbol).expect("the sequence length declaration is callable");

    let owner = bray_symbols::GenericOwnerId::try_new(symbol)
        .expect("the sequence length declaration owns an empty substitution");

    let substitution = bray_symbols::GenericSubstitutionData::try_new(owner, [], [])
        .expect("sequence length has no generic parameters");

    let substitution = values
        .intern_generic_substitution(substitution)
        .expect("the sequence length substitution belongs to this semantic store");

    let length = known
        .representation_symbol::<bray_symbols::StructSymbolId>(bray_compiler_known::RepresentationRole::ScalarUsize)
        .expect("every target has the type of a length");

    let length = crate::representation::intern_named_type(values, bray_symbols::NamedTypeSymbolId::Struct(length));

    Some((
        bray_symbols::CallableInstanceData::new(definition, substitution),
        crate::execution_guarantees::ExecutionCallResult::new(values, length),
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

/// Returns what a call passes, from the receiver on and then in declaration order. An omitted argument is named by its
/// default and what the default can read, so what it evaluates to is looked up only where a proof needs it.
fn call_argument_conditions<V, E>(
    call: &bray_bound_tree::SelectedCall,
    normalization: &Normalization<'_, V, E>,
) -> Vec<ExecutionCondition>
where
    V: crate::execution_guarantees::ExecutionValues + ?Sized,
    E: Fn(BoundExpressionId) -> Option<ExecutionCondition>,
{
    use bray_bound_tree::{ConversionTarget, SelectedArgument};

    let mut arguments = Vec::new();

    if let Some(receiver) = call.receiver() {
        arguments.push(expression_condition(normalization, receiver.expression()));
    }

    let mut parameters = call.arguments().iter().collect::<Vec<_>>();

    parameters.sort_by_key(|argument| match argument {
        SelectedArgument::Explicit { ordinal, .. } | SelectedArgument::Default { ordinal, .. } => *ordinal,
    });

    for argument in parameters {
        let condition = match argument {
            SelectedArgument::Explicit { expression, conversion, .. } => match conversion.target() {
                ConversionTarget::Identity | ConversionTarget::CallableContract | ConversionTarget::BuiltInScalar => {
                    expression_condition(normalization, *expression)
                }
                ConversionTarget::NullablePresent => expression_condition(normalization, *expression).present(),
                _ => ExecutionCondition::unknown(),
            },
            SelectedArgument::Default { provider, ty, .. } => match call.resolution().declaration_source() {
                Some(callable) => ExecutionCondition::call(
                    ExecutionCallee::Default(
                        bray_symbols::DefaultValueProvider::CallableParameter(*provider),
                        callable.substitution(),
                    ),
                    call.implementation(),
                    call.resolution().implementation_witnesses().iter().copied(),
                    arguments.clone(),
                    Some(ExecutionCallResult::new(normalization.values, *ty)),
                ),
                None => ExecutionCondition::unknown(),
            },
        };

        arguments.push(condition);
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

    let condition = ExecutionCondition::predicate(predicate, arguments);

    // Contents say nothing about storage, so what a condition says about storage takes evidence too.
    if declared.is_some_and(|declared| {
        matches!(
            declared.domain(),
            bray_symbols::PredicateDomain::Storage | bray_symbols::PredicateDomain::Trusted
        )
    }) {
        ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(condition)))
    } else {
        condition
    }
}
