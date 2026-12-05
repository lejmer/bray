use std::collections::BTreeMap;

use bray_bound_tree::BoundReferenceTarget;

use super::ExecutionCondition;

/// Checks whether entry assumptions establish a condition after matching callable inputs.
/// Unmapped inputs remain unknown and cannot establish a guarantee.
pub fn execution_condition_is_implied(
    condition: &ExecutionCondition,
    assumptions: &[ExecutionCondition],
    inputs: &BTreeMap<BoundReferenceTarget, BoundReferenceTarget>,
    constant_calls: &std::sync::Arc<super::ConstantCalls>,
) -> bool {
    let condition = remap_execution_condition_inputs(condition, inputs);
    let mut known = Default::default();

    for assumption in assumptions {
        // The proof set retains the immutable terms for the duration of this implication.
        assumption.clone().assume(true, &mut known);
    }

    let calls = std::sync::Arc::clone(constant_calls);

    super::ExecutionProof::with_types(&known, &Default::default(), Default::default(), calls).proves(&condition)
}

/// Matches callable input identities while preserving field paths and completion results.
/// Unmapped inputs cannot supply logical evidence.
pub fn remap_execution_condition_inputs(
    condition: &ExecutionCondition,
    inputs: &BTreeMap<BoundReferenceTarget, BoundReferenceTarget>,
) -> ExecutionCondition {
    condition.substitute(
        &|name| {
            let Some(root) = name
                .reference()
                .and_then(|reference| inputs.get(&reference))
            else {
                return ExecutionCondition::unknown();
            };

            let mut mapped = super::ValueName::from(*root);

            for field in name.projections.iter() {
                mapped = mapped.component(*field);
            }

            ExecutionCondition::new(crate::ExecutionConditionKind::Input(mapped))
        },
        &ExecutionCondition::result(),
    )
}

/// Maps the checked references, typed literals and inputs in a normalized condition.
pub fn map_execution_condition_references<E>(
    condition: &ExecutionCondition,
    map: &impl Fn(bray_symbols::GenericSubstitutionId) -> Result<bray_symbols::GenericSubstitutionId, E>,
    input: &impl Fn(&super::ValueName) -> Result<ExecutionCondition, E>,
    literal: &impl Fn(
        &std::sync::Arc<bray_symbols::ConstantValueData>,
    ) -> Result<std::sync::Arc<bray_symbols::ConstantValueData>, E>,
    call: &mut impl FnMut(
        bray_symbols::CallableInstanceData,
        Option<bray_symbols::ImplementationInstanceData>,
        Vec<bray_symbols::ImplementationInstanceData>,
        Vec<ExecutionCondition>,
        Option<super::ExecutionCallResult>,
    ) -> Result<ExecutionCondition, E>,
) -> Result<ExecutionCondition, E> {
    Ok(match condition.kind() {
        crate::ExecutionConditionKind::Discriminant(value) => map_execution_condition_references(value, map, input, literal, call)?.discriminant(),
        crate::ExecutionConditionKind::Descriptor(kind, value) => map_execution_condition_references(value, map, input, literal, call)?.descriptor(*kind),
        crate::ExecutionConditionKind::ValueAlias(left, right) => ExecutionCondition::value_alias(
            map_execution_condition_references(left, map, input, literal, call)?,
            map_execution_condition_references(right, map, input, literal, call)?,
        ),
        crate::ExecutionConditionKind::Input(name) => input(name)?,
        crate::ExecutionConditionKind::Literal(value) => ExecutionCondition::new(crate::ExecutionConditionKind::Literal(literal(value)?)),
        crate::ExecutionConditionKind::Trusted(value) => ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(
            map_execution_condition_references(value, map, input, literal, call)?,
        ))),
        crate::ExecutionConditionKind::VariantTest(variant, value) => {
            map_execution_condition_references(value, map, input, literal, call)?
                .matches_variant(*variant)
        }
        crate::ExecutionConditionKind::Tagged(variant, value) => ExecutionCondition::new(crate::ExecutionConditionKind::Tagged(
            *variant,
            std::sync::Arc::new(map_execution_condition_references(
                value, map, input, literal, call,
            )?),
        )),
        crate::ExecutionConditionKind::Present(value) => {
            ExecutionCondition::new(crate::ExecutionConditionKind::Present(std::sync::Arc::new(map_execution_condition_references(
                value, map, input, literal, call,
            )?)))
        }
        crate::ExecutionConditionKind::Borrowed(value) => {
            map_execution_condition_references(value, map, input, literal, call)?.borrowed()
        }
        crate::ExecutionConditionKind::Entry {
            condition,
            captured,
        } => ExecutionCondition::new(crate::ExecutionConditionKind::Entry {
            condition: std::sync::Arc::new(map_execution_condition_references(
                condition, map, input, literal, call,
            )?),
            captured: *captured,
        }),
        crate::ExecutionConditionKind::Predicate(predicate, substitution, operands) => {
            ExecutionCondition::predicate(
                *predicate,
                map(*substitution)?,
                operands
                    .iter()
                    .map(|operand| {
                        map_execution_condition_references(operand, map, input, literal, call)
                    })
                    .collect::<Result<_, _>>()?,
            )
        }
        crate::ExecutionConditionKind::Operation(operator, operands) => ExecutionCondition::operation(
            *operator,
            operands
                .iter()
                .map(|operand| {
                    map_execution_condition_references(operand, map, input, literal, call)
                })
                .collect::<Result<_, _>>()?,
        ),
        crate::ExecutionConditionKind::Call(callable, implementation, witnesses, operands, returned) => {
            let callable = bray_symbols::CallableInstanceData::new(
                callable.definition(),
                map(callable.substitution())?,
            );

            let implementation = implementation
                .map(|witness| {
                    Ok::<_, E>(bray_symbols::ImplementationInstanceData::new(
                        witness.definition(),
                        map(witness.substitution())?,
                    ))
                })
                .transpose()?;

            let witnesses = witnesses
                .iter()
                .map(|witness| {
                    Ok(bray_symbols::ImplementationInstanceData::new(
                        witness.definition(),
                        map(witness.substitution())?,
                    ))
                })
                .collect::<Result<Vec<_>, E>>()?;

            let operands = operands
                .iter()
                .map(|operand| {
                    map_execution_condition_references(operand, map, input, literal, call)
                })
                .collect::<Result<Vec<_>, E>>()?;

            call(callable, implementation, witnesses, operands, *returned)?
        }
        crate::ExecutionConditionKind::Projection(field, value) => {
            map_execution_condition_references(value, map, input, literal, call)?.project(*field)
        }
        crate::ExecutionConditionKind::CapturedValue { value, storage } =>
            map_execution_condition_references(value, map, input, literal, call)?.captured_value(storage.clone()),
        crate::ExecutionConditionKind::DeferredValue { value, frame } => {
            let value = map_execution_condition_references(value, map, input, literal, call)?;
            let frame = frame.try_map_conditions(|value| map_execution_condition_references(value, map, input, literal, call))?;

            value.with_deferred_value(std::sync::Arc::new(frame))
        }
        crate::ExecutionConditionKind::StorageValue(operation, operands) => ExecutionCondition::storage_value(*operation,
            operands.iter().map(|value| map_execution_condition_references(value, map, input, literal, call))
                .collect::<Result<_, _>>()?),
        crate::ExecutionConditionKind::Observation { owner, contents, kind } => ExecutionCondition::observation(
            map_execution_condition_references(owner, map, input, literal, call)?,
            map_execution_condition_references(contents, map, input, literal, call)?,
            *kind,
        ),
        crate::ExecutionConditionKind::Constructed(base, fields) => ExecutionCondition::constructed(map_execution_condition_references(
                base, map, input, literal, call,
            )?,
            fields
                .iter()
                .map(|(field, value)| {
                    Ok((
                        *field,
                        map_execution_condition_references(value, map, input, literal, call)?,
                    ))
                })
                .collect::<Result<Vec<_>, E>>()?
                .into(),
        ),
        _ => condition.clone(),
    })
}

/// Applies an already checked generic application to substitutions and generic constant inputs.
pub fn substitute_execution_condition(
    values: &bray_symbols::SemanticValueStore,
    condition: &ExecutionCondition,
    substitution: bray_symbols::GenericSubstitutionId,
) -> Result<ExecutionCondition, bray_symbols::SemanticValueStoreError> {
    map_execution_condition_references(
        condition,
        &|nested| values.substitute_generic_substitution(nested, substitution),
        &|name| {
            if let Some(term) = name.constant_term() {
                let term = values.substitute_constant_term(term, substitution)?;
                let mut value = crate::execution_condition_from_type_term(values, term, 0)?;

                for projection in &*name.projections {
                    value = value.project(*projection);
                }

                return Ok(value);
            }

            let Some(bray_bound_tree::BoundReferenceTarget::Surface(
                bray_symbols::AnySymbolId::GenericConstParameter(parameter),
            )) = name.reference()
            else {
                // The instantiated condition retains the same immutable runtime input path.
                return Ok(ExecutionCondition::new(crate::ExecutionConditionKind::Input(name.clone())));
            };

            let term = values
                .intern_constant_term(bray_symbols::ConstantTermData::Parameter(parameter))?;

            let term = values.substitute_constant_term(term, substitution)?;
            let mut value = crate::execution_condition_from_type_term(values, term, 0)?;

            for projection in &*name.projections {
                value = value.project(*projection);
            }

            Ok(value)
        },
        &|value| {
            // Aggregate payloads are shared. Reuse the store's recursive value substitution.
            let value = values.intern_constant_value((**value).clone())?;
            let value = values.substitute_constant_value(value, substitution)?;

            Ok(values.shared_constant_value_data(value))
        },
        &mut |callable, implementation, witnesses, operands, returned| {
            Ok(ExecutionCondition::call(
                callable,
                implementation,
                witnesses,
                operands,
                returned.map(|returned| returned.map(values, |ty| values.substitute_type(ty, substitution)))
                    .transpose()?,
            ))
        },
    )
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundOperator;
    use bray_symbols::{CallableParameterSymbolId, SymbolId};

    use super::{BTreeMap, BoundReferenceTarget, ExecutionCondition};

    fn is_implied(
        condition: &ExecutionCondition,
        assumptions: &[ExecutionCondition],
        inputs: &BTreeMap<BoundReferenceTarget, BoundReferenceTarget>,
    ) -> bool {
        super::execution_condition_is_implied(condition, assumptions, inputs, &Default::default())
    }

    #[test]
    fn implication_maps_inputs_and_preserves_unknowns() {
        let input = |index| {
            BoundReferenceTarget::Surface(
                CallableParameterSymbolId::from_symbol_id(SymbolId::new(index)).into(),
            )
        };

        let source = ExecutionCondition::new(crate::ExecutionConditionKind::Input(input(1).into()));
        let target = ExecutionCondition::new(crate::ExecutionConditionKind::Input(input(2).into()));
        let mapping = [(input(1), input(2))].into();

        assert!(is_implied(&source, &[target], &mapping));
        assert!(!is_implied(&source, &[], &mapping));

        assert!(!is_implied(
            &ExecutionCondition::unknown(),
            &[ExecutionCondition::unknown()],
            &mapping,
        ));

        assert!(!is_implied(
            &source,
            std::slice::from_ref(&source),
            &Default::default(),
        ));
    }

    #[test]
    fn conjunction_can_establish_a_weaker_entry_domain() {
        let input = BoundReferenceTarget::Surface(
            CallableParameterSymbolId::from_symbol_id(SymbolId::new(1)).into(),
        );

        let condition = ExecutionCondition::new(crate::ExecutionConditionKind::Input(input.into()));

        let conjunction = ExecutionCondition::operation(
            BoundOperator::LogicalAnd,
            vec![condition.clone(), ExecutionCondition::boolean(true)],
        );

        assert!(is_implied(
            &condition,
            &[conjunction],
            &[(input, input)].into(),
        ));
    }

}
