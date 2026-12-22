use std::collections::BTreeMap;

use bray_bound_tree::BoundReferenceTarget;

use super::ExecutionCondition;

/// Checks whether entry assumptions establish a condition after matching callable inputs.
/// Unmapped inputs remain unknown and cannot establish a guarantee.
pub fn execution_condition_is_implied(
    condition: &ExecutionCondition,
    assumptions: &[ExecutionCondition],
    inputs: &BTreeMap<BoundReferenceTarget, BoundReferenceTarget>,
) -> bool {
    execution_condition_follows(&remap_execution_condition_inputs(condition, inputs), assumptions)
}

/// Checks whether assumptions that hold together establish a condition over the same inputs.
pub fn execution_condition_follows(condition: &ExecutionCondition, assumptions: &[ExecutionCondition]) -> bool {
    let mut known = Default::default();

    for assumption in assumptions {
        // The proof set retains the immutable terms for the duration of this implication.
        assumption.clone().assume(true, &mut known);
    }

    condition.prove(&known) == Some(true)
}

/// Matches callable input identities while preserving field paths and completion results.
/// Unmapped inputs cannot supply logical evidence.
pub fn remap_execution_condition_inputs(
    condition: &ExecutionCondition,
    inputs: &BTreeMap<BoundReferenceTarget, BoundReferenceTarget>,
) -> ExecutionCondition {
    condition.substitute(
        &|name| {
            let Some(root) = name.reference().and_then(|reference| inputs.get(&reference)) else {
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

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundOperator;
    use bray_symbols::{CallableParameterSymbolId, SymbolId};

    use super::{BoundReferenceTarget, ExecutionCondition, execution_condition_is_implied};

    #[test]
    fn implication_maps_inputs_and_preserves_unknowns() {
        let input = |index| {
            BoundReferenceTarget::Surface(CallableParameterSymbolId::from_symbol_id(SymbolId::new(index)).into())
        };

        let source = ExecutionCondition::new(crate::ExecutionConditionKind::Input(input(1).into()));
        let target = ExecutionCondition::new(crate::ExecutionConditionKind::Input(input(2).into()));
        let mapping = [(input(1), input(2))].into();

        assert!(execution_condition_is_implied(&source, &[target], &mapping));
        assert!(!execution_condition_is_implied(&source, &[], &mapping));

        assert!(!execution_condition_is_implied(
            &ExecutionCondition::unknown(),
            &[ExecutionCondition::unknown()],
            &mapping,
        ));

        assert!(!execution_condition_is_implied(
            &source,
            std::slice::from_ref(&source),
            &Default::default(),
        ));
    }

    #[test]
    fn conjunction_can_establish_a_weaker_entry_domain() {
        let input = BoundReferenceTarget::Surface(CallableParameterSymbolId::from_symbol_id(SymbolId::new(1)).into());

        let condition = ExecutionCondition::new(crate::ExecutionConditionKind::Input(input.into()));

        let conjunction = ExecutionCondition::operation(
            BoundOperator::LogicalAnd,
            vec![condition.clone(), ExecutionCondition::boolean(true)],
        );

        assert!(execution_condition_is_implied(
            &condition,
            &[conjunction],
            &[(input, input)].into(),
        ));
    }
}
