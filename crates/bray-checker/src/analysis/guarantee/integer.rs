use bray_bound_tree::{BoundExpressionId, BoundOperator};
use bray_symbols::{ConstantValueData, ConstantValueKind, TypeId};
use num_bigint::BigInt;

use super::flow::ExecutionFlowDomain;
use super::state::ExecutionState;
use crate::{CheckerRequestContext, ExecutionCondition, ExecutionConditionKind};

/// An integer literal in a condition.
pub(super) fn integer(value: BigInt, ty: TypeId) -> ExecutionCondition {
    let value = ConstantValueData::new(ty, ConstantValueKind::Integer(crate::constant::from_big_integer(value)));

    ExecutionCondition::new(ExecutionConditionKind::Literal(std::sync::Arc::new(value)))
}

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    /// Whether the value fits an integer type. Other types have no limits.
    pub(super) fn fits_type(&self, state: &ExecutionState, value: &ExecutionCondition, ty: TypeId) -> bool {
        let Some(range) = crate::representation::integer_range(self.request, ty) else {
            return true;
        };

        let limits = [
            (BoundOperator::GreaterEqual, range.minimum),
            (BoundOperator::LessEqual, range.maximum),
        ];

        limits
            .into_iter()
            .filter_map(|(operator, limit)| Some((operator, limit?)))
            .all(|(operator, limit)| {
                let condition = ExecutionCondition::operation(operator, vec![value.clone(), integer(limit, ty)]);

                state.ordinary_proof().proves(&condition)
            })
    }

    /// The value of an operand. Only its type is known when nothing else is.
    pub(super) fn operand(&self, state: &ExecutionState, expression: BoundExpressionId) -> ExecutionCondition {
        let value = self.value(state, expression);

        if value.is_unknown() {
            ExecutionCondition::new(ExecutionConditionKind::Expression(expression))
        } else {
            value
        }
    }

    pub(super) fn expression_type(&self, expression: BoundExpressionId) -> TypeId {
        self.semantics
            .types()
            .expression(expression)
            .expect("a checked expression has a type")
            .ty()
    }
}
