use std::collections::HashMap;

use bray_bound_tree::BoundReferenceTarget;
use bray_symbols::{
    ConstantProjection, ConstantTermData, ConstantTermId, ConstantValueData, ConstantValueKind, SemanticValueStore,
    SemanticValueStoreError, SymbolOrdinal, TypeId,
};

use super::{ExecutionCondition, ExecutionConditionKind as K};
use crate::constant::operator::{binary_operator, binary_term_operation, unary_operator, unary_term_operation};

/// Encodes execution conditions using the existing portable constant-term representation.
/// Inputs use receiver-first ordinals, with the result following the last input.
/// Unsupported or runtime-dependent meaning cannot become portable evidence.
pub fn execution_condition_term(
    values: &SemanticValueStore,
    condition: &ExecutionCondition,
    inputs: &[BoundReferenceTarget],
    boolean_type: TypeId,
) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
    encode(values, condition, inputs, boolean_type, &mut HashMap::new())
}

/// Encodes each part once, even when the condition uses it many times.
fn encode(
    values: &SemanticValueStore,
    condition: &ExecutionCondition,
    inputs: &[BoundReferenceTarget],
    boolean_type: TypeId,
    terms: &mut HashMap<ExecutionCondition, Option<ConstantTermId>>,
) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
    if let Some(term) = terms.get(condition) {
        return Ok(*term);
    }

    let term = encode_part(values, condition, inputs, boolean_type, terms)?;

    terms.insert(condition.clone(), term);

    Ok(term)
}

fn encode_part(
    values: &SemanticValueStore,
    condition: &ExecutionCondition,
    inputs: &[BoundReferenceTarget],
    boolean_type: TypeId,
    parts: &mut HashMap<ExecutionCondition, Option<ConstantTermId>>,
) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
    let data = match condition.kind() {
        K::CapturedValue { value, .. } | K::DeferredValue { value, .. } => {
            return encode(values, value, inputs, boolean_type, parts);
        }
        K::Boolean(value) => ConstantTermData::Value(
            values.intern_constant_value(ConstantValueData::new(boolean_type, ConstantValueKind::Boolean(*value)))?,
        ),
        K::Literal(value) => {
            // The semantic store owns the immutable literal independently of this condition.
            ConstantTermData::Value(values.intern_constant_value(value.as_ref().clone())?)
        }
        K::Input(name) => return encode_input(values, name, inputs),
        K::JoinPath(path) => ConstantTermData::PathCondition(*path),
        K::Result => {
            let Ok(ordinal) = u32::try_from(inputs.len()) else {
                return Ok(None);
            };

            ConstantTermData::CallableArgument(SymbolOrdinal::new(ordinal))
        }
        K::VariantTest(variant, subject) => {
            let Some(subject) = encode(values, subject, inputs, boolean_type, parts)? else {
                return Ok(None);
            };

            ConstantTermData::VariantTest { subject, variant: *variant }
        }
        K::Present(value) => {
            let Some(value) = encode(values, value, inputs, boolean_type, parts)? else {
                return Ok(None);
            };

            ConstantTermData::NullablePresent(value)
        }
        K::Descriptor(kind, value) => {
            let Some(operand) = encode(values, value, inputs, boolean_type, parts)? else {
                return Ok(None);
            };

            ConstantTermData::Unary {
                operation: match kind {
                    super::ExecutionDescriptorKind::Reference => {
                        bray_symbols::ConstantUnaryOperation::DescriptorObservation
                    }
                    super::ExecutionDescriptorKind::Value => {
                        bray_symbols::ConstantUnaryOperation::ValueDescriptorObservation
                    }
                },
                operand,
            }
        }
        K::Borrowed(value) => {
            let Some(operand) = encode(values, value, inputs, boolean_type, parts)? else {
                return Ok(None);
            };

            ConstantTermData::Unary {
                operation: bray_symbols::ConstantUnaryOperation::BorrowObservation,
                operand,
            }
        }
        K::Entry { condition, captured: false } => {
            let Some(operand) = encode(values, condition, inputs, boolean_type, parts)? else {
                return Ok(None);
            };

            ConstantTermData::Unary {
                operation: bray_symbols::ConstantUnaryOperation::EntryCondition,
                operand,
            }
        }
        K::Entry { captured: true, .. } => return Ok(None),
        K::Trusted(value) => {
            let Some(operand) = encode(values, value, inputs, boolean_type, parts)? else {
                return Ok(None);
            };

            ConstantTermData::Unary {
                operation: bray_symbols::ConstantUnaryOperation::PredicateTrust,
                operand,
            }
        }
        K::Operation(operator, operands) => {
            let terms = operands
                .iter()
                .map(|operand| encode(values, operand, inputs, boolean_type, parts))
                .collect::<Result<Option<Vec<_>>, _>>()?;

            let Some(terms) = terms else {
                return Ok(None);
            };

            match terms.as_slice() {
                [operand] => {
                    let Some(operation) = unary_term_operation(*operator) else {
                        return Ok(None);
                    };

                    ConstantTermData::Unary { operation, operand: *operand }
                }
                [left, right] => {
                    let Some(operation) = binary_term_operation(*operator) else {
                        return Ok(None);
                    };

                    ConstantTermData::Binary { operation, left: *left, right: *right }
                }
                _ => return Ok(None),
            }
        }
        K::Call(callable, implementation, witnesses, arguments, returned) => {
            let Some(arguments) = arguments
                .iter()
                .map(|argument| encode(values, argument, inputs, boolean_type, parts))
                .collect::<Result<Option<Vec<_>>, _>>()?
            else {
                return Ok(None);
            };

            let call = ConstantTermData::call(
                values.intern_callable_instance(*callable)?,
                implementation
                    .map(|witness| values.intern_implementation_instance(witness))
                    .transpose()?,
                witnesses
                    .iter()
                    .map(|witness| values.intern_implementation_instance(*witness))
                    .collect::<Result<Vec<_>, _>>()?,
                arguments,
            );

            if let Some(returned) = returned {
                let term = values.intern_constant_term(call)?;

                return values
                    .intern_constant_term(ConstantTermData::typed(term, returned.ty))
                    .map(Some);
            }

            call
        }
        K::Predicate(predicate, substitution, arguments) => {
            let terms = arguments
                .iter()
                .map(|argument| encode(values, argument, inputs, boolean_type, parts))
                .collect::<Result<Option<Vec<_>>, _>>()?;

            let Some(arguments) = terms else {
                return Ok(None);
            };

            ConstantTermData::PredicateCall {
                predicate: bray_symbols::PredicateInstanceData::new(*predicate, *substitution),
                arguments: arguments.into(),
            }
        }
        K::Projection(field, value) => {
            let Some(value) = encode(values, value, inputs, boolean_type, parts)? else {
                return Ok(None);
            };

            let Some(field) = crate::storage::constant_projection(*field) else {
                return Ok(None);
            };

            return values
                .intern_constant_term(ConstantTermData::Projection(ConstantProjection::new(value, field)))
                .map(Some);
        }
        // The solver reads an alias of two values as their equality.
        K::ValueAlias(left, right) => {
            let (Some(left), Some(right)) = (
                encode(values, left, inputs, boolean_type, parts)?,
                encode(values, right, inputs, boolean_type, parts)?,
            ) else {
                return Ok(None);
            };

            let operation =
                binary_term_operation(bray_bound_tree::BoundOperator::Equal).expect("equality has a portable form");

            ConstantTermData::Binary { operation, left, right }
        }
        K::Unknown
        | K::StorageValue(_, _)
        | K::Tagged(_, _)
        | K::Variant(_)
        | K::Constructed(_, _)
        | K::Observation { .. }
        | K::Expression(_)
        | K::ScopedCapability(_)
        | K::PostState(_, _)
        | K::InitializedSnapshot(_, _, _)
        | K::Joined(..)
        | K::Discriminant(_)
        | K::ScalarValue(_) => return Ok(None),
    };

    values.intern_constant_term(data).map(Some)
}

fn encode_input(
    values: &SemanticValueStore,
    name: &super::ValueName,
    inputs: &[BoundReferenceTarget],
) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
    let mut term = if let Some(term) = name.constant_term() {
        term
    } else if let Some(BoundReferenceTarget::Surface(bray_symbols::AnySymbolId::GenericConstParameter(parameter))) =
        name.reference()
    {
        values.intern_constant_term(ConstantTermData::Parameter(parameter))?
    } else if let super::ValueOrigin::Argument(ordinal) = name.root
        && usize::try_from(ordinal.raw()).is_ok_and(|index| is_output(index, inputs.len()))
    {
        values.intern_constant_term(ConstantTermData::CallableArgument(ordinal))?
    } else {
        let Some(ordinal) = inputs
            .iter()
            .position(|input| Some(*input) == name.reference())
            .and_then(|index| u32::try_from(index).ok())
        else {
            return Ok(None);
        };

        values.intern_constant_term(ConstantTermData::CallableArgument(SymbolOrdinal::new(ordinal)))?
    };

    for field in &*name.projections {
        let Some(field) = crate::storage::constant_projection(*field) else {
            return Ok(None);
        };

        term = values.intern_constant_term(ConstantTermData::Projection(ConstantProjection::new(term, field)))?;
    }

    Ok(Some(term))
}

/// Restores a portable condition using the supplied callable's semantic input identities.
/// Unknown forms retain no proof meaning, and neither do the callee's path conditions.
pub fn execution_condition_from_term(
    values: &SemanticValueStore,
    term: ConstantTermId,
    inputs: &[BoundReferenceTarget],
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    let inputs = inputs
        .iter()
        .copied()
        .map(|input| ExecutionCondition::new(crate::ExecutionConditionKind::Input(super::ValueName::from(input))))
        .collect::<Vec<_>>();

    Ok(decode(values, term, &inputs)?.without_callee_names(inputs.len()))
}

/// Restores predicates carried by an opaque callable type using positional input identities. The callee's path
/// conditions retain no proof meaning.
pub fn execution_condition_from_type_term(
    values: &SemanticValueStore,
    term: ConstantTermId,
    parameter_count: usize,
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    Ok(execution_condition_from_call_term(values, term, parameter_count)?.without_callee_names(parameter_count))
}

/// The receiver-first ordinal that names the exit value of an input. Outputs follow the result.
pub(crate) fn output_ordinal(input: usize, input_count: usize) -> SymbolOrdinal {
    SymbolOrdinal::new(u32::try_from(input_count + 1 + input).expect("checked callable outputs fit ordinals"))
}

fn is_output(index: usize, input_count: usize) -> bool {
    index > input_count && index <= 2 * input_count
}

impl ExecutionCondition {
    /// Forgets the callee's path conditions and outputs, which only a call can name.
    fn without_callee_names(&self, input_count: usize) -> Self {
        self.rename_join_paths(&|_| None).substitute(
            &|name| match name.root {
                super::ValueOrigin::Argument(ordinal)
                    if usize::try_from(ordinal.raw()).is_ok_and(|index| is_output(index, input_count)) =>
                {
                    Self::unknown()
                }
                _ => Self::new(K::Input(name.clone())),
            },
            &Self::result(),
        )
    }
}

/// Restores a callee's condition with positional input identities and the callee's own path names.
pub(crate) fn execution_condition_from_call_term(
    values: &SemanticValueStore,
    term: ConstantTermId,
    parameter_count: usize,
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    let inputs = (0..parameter_count)
        .map(|index| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(super::ValueName::argument(
                SymbolOrdinal::new(u32::try_from(index).expect("checked callable parameter count must fit ordinals")),
            )))
        })
        .collect::<Vec<_>>();

    decode(values, term, &inputs)
}

pub(crate) fn decode(
    values: &SemanticValueStore,
    term: ConstantTermId,
    inputs: &[ExecutionCondition],
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    decode_part(values, term, inputs, &mut HashMap::new())
}

/// Decodes each part once, even when the term uses it many times.
fn decode_part(
    values: &SemanticValueStore,
    term: ConstantTermId,
    inputs: &[ExecutionCondition],
    parts: &mut HashMap<ConstantTermId, ExecutionCondition>,
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    if let Some(condition) = parts.get(&term) {
        return Ok(condition.clone());
    }

    let condition = decode_term(values, term, inputs, parts)?;

    parts.insert(term, condition.clone());

    Ok(condition)
}

fn decode_term(
    values: &SemanticValueStore,
    term: ConstantTermId,
    inputs: &[ExecutionCondition],
    parts: &mut HashMap<ConstantTermId, ExecutionCondition>,
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    Ok(match values.constant_term_data(term) {
        ConstantTermData::Typed { term, ty } => {
            let condition = decode_part(values, *term, inputs, parts)?;

            if let K::Call(callable, implementation, witnesses, operands, _) = condition.kind() {
                ExecutionCondition::new(K::Call(
                    *callable,
                    *implementation,
                    std::sync::Arc::clone(witnesses),
                    operands.clone(),
                    Some(super::ExecutionCallResult::new(values, *ty)),
                ))
            } else {
                condition
            }
        }
        ConstantTermData::Parameter(parameter) => ExecutionCondition::new(crate::ExecutionConditionKind::Input(
            BoundReferenceTarget::Surface((*parameter).into()).into(),
        )),
        ConstantTermData::DefinitionApplication { .. } | ConstantTermData::TraitConstant { .. } => {
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(super::ValueName::initial(
                &super::ExecutionPlace::constant_reference(term),
            )))
        }
        ConstantTermData::Value(value) => {
            let value = values.shared_constant_value_data(*value);

            match value.kind() {
                ConstantValueKind::Boolean(value) => ExecutionCondition::boolean(*value),
                ConstantValueKind::Error => ExecutionCondition::unknown(),
                _ => ExecutionCondition::new(crate::ExecutionConditionKind::Literal(value)),
            }
        }
        ConstantTermData::VariantTest { subject, variant } => {
            decode_part(values, *subject, inputs, parts)?.matches_variant(*variant)
        }
        ConstantTermData::NullablePresent(value) => ExecutionCondition::new(crate::ExecutionConditionKind::Present(
            std::sync::Arc::new(decode_part(values, *value, inputs, parts)?),
        )),
        ConstantTermData::PathCondition(path) => ExecutionCondition::new(K::JoinPath(*path)),
        ConstantTermData::CallableArgument(ordinal) => {
            let index = usize::try_from(ordinal.raw()).ok();

            match index {
                Some(index) if index == inputs.len() => ExecutionCondition::result(),
                Some(index) if index < inputs.len() => inputs[index].clone(),
                // The exit value of an input stays an output of the call until a call binds it.
                Some(index) if is_output(index, inputs.len()) => {
                    ExecutionCondition::new(K::Input(super::ValueName::argument(*ordinal)))
                }
                _ => ExecutionCondition::unknown(),
            }
        }
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::PredicateTrust,
            operand,
        } => ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(decode_part(
            values, *operand, inputs, parts,
        )?))),
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::BorrowObservation,
            operand,
        } => decode_part(values, *operand, inputs, parts)?.borrowed(),
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::DescriptorObservation,
            operand,
        } => decode_part(values, *operand, inputs, parts)?
            .descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference),
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::ValueDescriptorObservation,
            operand,
        } => decode_part(values, *operand, inputs, parts)?.descriptor(super::ExecutionDescriptorKind::Value),
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::EntryCondition,
            operand,
        } => ExecutionCondition::new(crate::ExecutionConditionKind::Entry {
            condition: std::sync::Arc::new(decode_part(values, *operand, inputs, parts)?),
            captured: false,
        }),
        ConstantTermData::Unary { operation, operand } => ExecutionCondition::operation(
            unary_operator(*operation),
            vec![decode_part(values, *operand, inputs, parts)?],
        ),
        ConstantTermData::Binary { operation, left, right } => ExecutionCondition::operation(
            binary_operator(*operation),
            vec![
                decode_part(values, *left, inputs, parts)?,
                decode_part(values, *right, inputs, parts)?,
            ],
        ),
        ConstantTermData::Call {
            callable,
            arguments,
            selected_implementation,
            implementation_witnesses,
        } => ExecutionCondition::call(
            *values.callable_instance_data(*callable),
            selected_implementation.map(|witness| *values.implementation_instance_data(witness)),
            implementation_witnesses
                .iter()
                .map(|witness| *values.implementation_instance_data(*witness)),
            arguments
                .iter()
                .map(|argument| decode_part(values, *argument, inputs, parts))
                .collect::<Result<_, _>>()?,
            None,
        ),
        ConstantTermData::PredicateCall { predicate, arguments } => ExecutionCondition::predicate(
            predicate.definition(),
            predicate.substitution(),
            arguments
                .iter()
                .map(|argument| decode_part(values, *argument, inputs, parts))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        ConstantTermData::Projection(projection) => {
            let subject = decode_part(values, projection.subject(), inputs, parts)?;

            crate::storage::constant_storage_projection(projection.kind())
                .map_or_else(ExecutionCondition::unknown, |projection| subject.project(projection))
        }
        _ => ExecutionCondition::unknown(),
    })
}

#[cfg(test)]
mod tests {
    use super::{execution_condition_from_term, execution_condition_term};
    use crate::execution_guarantees::ExecutionCondition;
    use crate::test_support::{TestCheckerContext, callable_instance, empty_substitution, semantic_values};
    use bray_bound_tree::BoundReferenceTarget;
    use bray_symbols::{
        CallableParameterSymbolId, FunctionSymbolId, ImplementationInstanceData, ImplementationSymbolId, SymbolId,
        UnnamedTraitImplementationSymbolId,
    };

    #[test]
    fn portable_descriptor_calls_keep_their_observation_after_substitution() {
        let values = semantic_values();
        let context = TestCheckerContext::new(false);

        let boolean_type = crate::representation::representation_type_for_context(
            &context,
            bray_compiler_known::RepresentationRole::ScalarBool,
        );

        let parameter =
            BoundReferenceTarget::Surface(CallableParameterSymbolId::from_symbol_id(SymbolId::new(904)).into());

        let callable = callable_instance(FunctionSymbolId::from_symbol_id(SymbolId::new(905)).into());

        let condition = ExecutionCondition::call(
            callable,
            None,
            [],
            vec![
                ExecutionCondition::new(crate::ExecutionConditionKind::Input(parameter.into()))
                    .descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference),
            ],
            None,
        );

        let term = execution_condition_term(values, &condition, &[parameter], boolean_type)
            .expect("descriptor call encodes")
            .expect("descriptor call is portable");

        let decoded = execution_condition_from_term(values, term, &[parameter]).expect("descriptor call decodes");

        assert_eq!(decoded, condition);

        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::argument(
            bray_symbols::SymbolOrdinal::new(0),
        )));

        let actual = ExecutionCondition::reference_value(owner.clone().borrowed(), ExecutionCondition::unknown());

        let substituted = decoded.substitute(&|_| actual.clone(), &ExecutionCondition::unknown());

        assert_eq!(
            substituted,
            ExecutionCondition::call(
                callable,
                None,
                [],
                vec![owner.descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference)],
                None
            )
        );

        let raw = ExecutionCondition::new(crate::ExecutionConditionKind::Input(parameter.into()))
            .descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Value);

        let term = execution_condition_term(values, &raw, &[parameter], boolean_type)
            .expect("raw descriptor encodes")
            .expect("raw descriptor is portable");

        let decoded = execution_condition_from_term(values, term, &[parameter]).expect("raw descriptor decodes");

        assert_eq!(decoded, raw);

        assert_eq!(
            decoded.substitute(&|_| actual.clone(), &ExecutionCondition::unknown(),),
            ExecutionCondition::unknown(),
            "a known view descriptor cannot invent the unknown raw pointer stored through it"
        );
    }

    #[test]
    fn portable_calls_preserve_witness_choices_and_argument_substitution() {
        let values = semantic_values();
        let context = TestCheckerContext::new(false);

        let boolean_type = crate::representation::representation_type_for_context(
            &context,
            bray_compiler_known::RepresentationRole::ScalarBool,
        );

        let callable = callable_instance(FunctionSymbolId::from_symbol_id(SymbolId::new(900)).into());

        let witnesses = [901, 902].map(|ordinal| {
            let definition = ImplementationSymbolId::UnnamedTrait(UnnamedTraitImplementationSymbolId::from_symbol_id(
                SymbolId::new(ordinal),
            ));

            ImplementationInstanceData::new(definition, empty_substitution(definition.into_any()))
        });

        let parameter =
            BoundReferenceTarget::Surface(CallableParameterSymbolId::from_symbol_id(SymbolId::new(903)).into());

        let argument = ExecutionCondition::new(crate::ExecutionConditionKind::Input(parameter.into()));

        let condition =
            ExecutionCondition::call(callable, Some(witnesses[0]), [witnesses[1]], vec![argument.clone()], None);

        let other = ExecutionCondition::call(callable, Some(witnesses[0]), [witnesses[0]], vec![argument], None);

        assert_ne!(condition, other);

        let term = execution_condition_term(values, &condition, &[parameter], boolean_type)
            .expect("portable call encodes")
            .expect("checked call is portable");

        let decoded = execution_condition_from_term(values, term, &[parameter]).expect("portable call decodes");

        assert_eq!(decoded, condition);

        let substituted = decoded.substitute(&|_| ExecutionCondition::boolean(true), &ExecutionCondition::unknown());

        let expected = ExecutionCondition::call(
            callable,
            Some(witnesses[0]),
            [witnesses[1]],
            vec![ExecutionCondition::boolean(true)],
            None,
        );

        assert_eq!(substituted, expected);

        let reference_type = values
            .intern_type(bray_symbols::TypeData::Borrow {
                kind: bray_symbols::BorrowKind::Shared,
                target: boolean_type,
            })
            .expect("checked borrowed result type");

        let borrowed = ExecutionCondition::call(
            callable,
            Some(witnesses[0]),
            [witnesses[1]],
            vec![ExecutionCondition::new(
                crate::ExecutionConditionKind::Input(parameter.into()),
            )],
            Some(crate::execution_guarantees::ExecutionCallResult::new(values, reference_type)),
        )
        .borrowed();

        let term = execution_condition_term(values, &borrowed, &[parameter], boolean_type)
            .expect("typed reference computation encodes")
            .expect("typed reference computation is portable");

        assert_eq!(
            execution_condition_from_term(values, term, &[parameter]).expect("typed reference computation decodes"),
            borrowed
        );

        assert_eq!(borrowed.ownership_identity(), None);
    }
}
