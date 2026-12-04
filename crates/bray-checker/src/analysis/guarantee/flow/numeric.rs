use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundOperator, OperatorTarget, SelectedOperation,
    SemanticSelection,
};
use bray_symbols::{ConstantValueData, ConstantValueKind};

use super::super::state::ExecutionState;
use super::model::ExecutionFlowDomain;
use crate::{CheckerRequestContext, ExecutionCondition};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    /// Interpret machine operations at their actual execution state, before invalidation.
    /// Symbolic exact arithmetic is retained only when its result cannot wrap.
    pub(super) fn machine_operation_value(
        &self,
        state: &ExecutionState,
        expression: BoundExpressionId,
    ) -> Option<ExecutionCondition> {
        if !self.request.unit().key().kind().uses_machine_arithmetic() {
            return None;
        }

        let (operator, operands, ty) = match (
            self.request.view().expression(expression)?,
            self.semantics.selections().expression(expression)?,
        ) {
            (
                BoundExpression::Unary(operation),
                SemanticSelection::Operation(SelectedOperation::Operator {
                    target: OperatorTarget::BuiltIn(operator),
                    ..
                }),
            ) => (
                *operator,
                operation.operands(),
                self.semantics.types().expression(expression)?.ty(),
            ),
            (
                BoundExpression::Binary(operation),
                SemanticSelection::Operation(SelectedOperation::Operator {
                    target: OperatorTarget::BuiltIn(operator),
                    ..
                }),
            ) => (
                *operator,
                operation.operands(),
                self.semantics.types().expression(expression)?.ty(),
            ),
            (
                BoundExpression::Assignment(operation),
                SemanticSelection::Operation(SelectedOperation::CompoundAssignment(selected)),
            ) => {
                let OperatorTarget::BuiltIn(operator) = selected.target() else {
                    return None;
                };

                (operator, operation.operands(), selected.value_type())
            }
            _ => return None,
        };

        if matches!(
            operator,
            BoundOperator::LogicalAnd
                | BoundOperator::LogicalOr
                | BoundOperator::LogicalNot
                | BoundOperator::Equal
                | BoundOperator::NotEqual
                | BoundOperator::Less
                | BoundOperator::LessEqual
                | BoundOperator::Greater
                | BoundOperator::GreaterEqual
        ) {
            return None;
        }

        let role = crate::representation::type_representation(self.request, ty)?;
        let representation = role.integer_representation()?;
        let values = operands.iter().map(|operand| self.operand(state, *operand)).collect::<Vec<_>>();
        let proof = state.ordinary_proof();

        let constants = values.iter().map(|value| proof.range(value)?.single().cloned().map(crate::constant::from_big_integer))
            .collect::<Option<Vec<_>>>();

        if let Some(kinds) = constants {
            let width = self
                .request
                .selected_target()
                .machine()
                .pointer_width_bits();

            // A signed minimum literal is one checked source value. Its positive spelling
            // is not an intermediate machine operand of the selected signed type.
            let signed_literal = match kinds.as_slice() {
                [value]
                    if operator == BoundOperator::Subtract
                        && matches!(
                            self.request.view().expression(operands[0]),
                            Some(BoundExpression::Literal(_))
                        )
                        && !crate::constant::fits_integer_representation(
                            value,
                            representation,
                            || width,
                        )
                        && crate::constant::fits_integer_representation(
                            &value.negated(),
                            representation,
                            || width,
                        ) =>
                {
                    Some(ConstantValueKind::Integer(value.negated()))
                }
                _ => None,
            };

            let kind = signed_literal.or_else(|| match kinds.as_slice() {
                [value]
                    if matches!(
                        operator,
                        BoundOperator::Subtract | BoundOperator::BitwiseNot
                    ) =>
                {
                    Some(crate::constant::fold_machine_integer_unary(
                        operator, value, role, width,
                    ))
                }
                [value] if operator == BoundOperator::Add => {
                    Some(ConstantValueKind::Integer(value.clone()))
                }
                [left, right] => crate::constant::fold_machine_integer_binary(
                    operator,
                    left,
                    right,
                    representation,
                    width,
                ),
                _ => None,
            });

            if let Some(kind) = kind {
                let values = self.request.semantic_values();

                let value = values
                    .intern_constant_value(ConstantValueData::new(ty, kind))
                    .expect("machine observation retains a value in its semantic store");

                return Some(ExecutionCondition::new(crate::ExecutionConditionKind::Literal(
                    values.shared_constant_value_data(value),
                )));
            }
        }

        let exact = ExecutionCondition::operation(operator, values);

        if self.fits_type(state, &exact, ty) {
            Some(exact)
        } else if let Some(result) = self.private_operator_result(expression) {
            // The checked result still has a scalar representation when its
            // arithmetic can wrap. It is distinct from the assignment's unit value.
            let identity = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&result)));

            let value = ExecutionCondition::post_state(
                bray_bound_tree::StorageMutation::Operation(expression.into()), identity,
            );

            Some(ExecutionCondition::opaque_scalar(value))
        } else {
            Some(ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression)))
        }
    }
}
