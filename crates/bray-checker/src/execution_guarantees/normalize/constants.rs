use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{BoundUnit, CheckedExpressionSemantics, SemanticSelection};
use bray_symbols::{CallableConstness, ConstantValueId, ConstantValueKind, SemanticValueStore};

use super::{condition_literals, expression_condition};
use crate::{ExecutionCondition, ExecutionConditionKind as K};

/// Returns the calls of `const` functions in the expressions of the unit.
pub fn constant_calls(
    unit: &BoundUnit,
    semantics: &CheckedExpressionSemantics,
    values: &SemanticValueStore,
    known: &bray_symbols::AvailableCompilerKnownSymbols,
    constants: &BTreeMap<crate::ExecutionPlace, ExecutionCondition>,
) -> BTreeSet<ExecutionCondition> {
    let mut literals = None;
    let mut calls = BTreeSet::new();

    for (expression, _) in unit.tree().expressions() {
        if !matches!(semantics.selections().expression(expression),
            Some(SemanticSelection::Call(call)) if call.constness() == CallableConstness::Constant)
        {
            continue;
        }

        let literals = literals.get_or_insert_with(|| condition_literals(semantics, values));

        expression_condition(
            unit, semantics, values, known, None, literals, &BTreeMap::new(), constants, &|_| None, expression, None,
        ).collect_calls(&mut calls);
    }

    calls
}

impl ExecutionCondition {
    /// Returns the condition that a call has this result. There is none for types whose equal values can differ.
    pub fn constant_result(self, values: &SemanticValueStore, result: ConstantValueId) -> Option<Self> {
        match values.constant_value_data(result).kind() {
            ConstantValueKind::Boolean(true) => Some(self),
            ConstantValueKind::Boolean(false) => Some(Self::operation(bray_bound_tree::BoundOperator::LogicalNot, vec![self])),
            ConstantValueKind::Integer(_) | ConstantValueKind::Character(_) | ConstantValueKind::String(_) => {
                let result = Self::new(K::Literal(values.shared_constant_value_data(result)));

                Some(Self::operation(bray_bound_tree::BoundOperator::Equal, vec![self, result]))
            }
            _ => None,
        }
    }
}
