use bray_bound_tree::{BoundExpression, BoundExpressionId, BoundOperator, SelectedOperation, SemanticSelection};
use num_bigint::BigInt;

use super::flow::ExecutionFlowDomain;
use super::integer::integer;
use super::state::ExecutionState;
use crate::execution_guarantees::Range;
use crate::{CheckerRequestContext, ExecutionCondition};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {}

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis::guarantee) fn operation_is_valid(
        &self,
        state: &ExecutionState,
        expression: BoundExpressionId,
        maximum: &mut Option<(BoundExpressionId, u64)>,
    ) -> bool {
        match self.semantics.selections().expression(expression) {
            Some(SemanticSelection::Call(call)) => {
                let behavior = call.phase_behaviors().invocation();

                behavior.trusted_capabilities().is_empty() && self.predicate_invocation_inputs_fit(state, expression)
            }
            Some(SemanticSelection::Operation(SelectedOperation::Construction(_))) => {
                self.predicate_invocation_inputs_fit(state, expression)
            }
            Some(SemanticSelection::Operation(SelectedOperation::Operator {
                target: bray_bound_tree::OperatorTarget::BuiltIn(operator),
                ..
            })) => self.predicate_builtin_is_valid(state, expression, *operator, maximum),
            Some(SemanticSelection::Operation(SelectedOperation::CompoundAssignment(selected))) => {
                let bray_bound_tree::OperatorTarget::BuiltIn(operator) = selected.target() else {
                    return false;
                };

                self.predicate_builtin_is_valid(state, expression, operator, maximum)
            }
            Some(SemanticSelection::Operation(SelectedOperation::Conversion(conversion))) => {
                let Some(BoundExpression::Conversion(operation)) = self.request.view().expression(expression) else {
                    return true;
                };

                self.fits_type(state, &self.operand(state, operation.operand()), conversion.target_type())
            }
            Some(SemanticSelection::Operation(operation @ SelectedOperation::Index { .. })) => {
                operation.has_restricted_domain(self.request.unit().key().kind().uses_machine_arithmetic())
                    && self.index_in_bounds(state, expression)
            }
            _ => true,
        }
    }

    fn predicate_invocation_inputs_fit(&self, state: &ExecutionState, expression: BoundExpressionId) -> bool {
        // Ordinary bodies materialize machine values of the checked input type.
        // Only exact predicate arithmetic can exceed that representation before a call.
        if self.request.unit().key().kind().uses_machine_arithmetic() {
            return true;
        }

        let selection = self
            .semantics
            .selections()
            .expression(expression)
            .expect("checked invocation retains its input selection");

        selection.inputs().all(|input| {
            let ty = input.ty(self.request.semantic_values());

            if selection.stages_inputs() {
                let site = selection
                    .input_site(expression, input.root())
                    .expect("evaluated invocation retains every input slot");

                self.fits_type(state, &self.current_input(state, site), ty)
            } else {
                input
                    .expression()
                    .is_some_and(|expression| self.fits_type(state, &self.operand(state, expression), ty))
            }
        })
    }

    fn predicate_builtin_is_valid(
        &self,
        state: &ExecutionState,
        expression: BoundExpressionId,
        operator: BoundOperator,
        maximum: &mut Option<(BoundExpressionId, u64)>,
    ) -> bool {
        let operands = match self.request.view().expression(expression).expect("checked operator exists") {
            BoundExpression::Unary(operation) => operation.operands(),
            BoundExpression::Binary(operation) => operation.operands(),
            BoundExpression::Assignment(operation) => operation.operands(),
            _ => unreachable!("built-in operator selection retains its operation"),
        };

        let machine = self.request.unit().key().kind().uses_machine_arithmetic();

        if machine && !self.machine_operation_is_valid(state, operator, operands) {
            return false;
        }

        match (operator, operands) {
            (BoundOperator::ShiftLeft | BoundOperator::ShiftRight | BoundOperator::Exponentiate, _) if machine => true,
            (BoundOperator::Divide | BoundOperator::Remainder, [_, denominator]) => {
                self.valid_denominator(state, *denominator)
            }
            (BoundOperator::ShiftLeft | BoundOperator::ShiftRight | BoundOperator::Exponentiate, [_, count]) => {
                let limit = BigInt::from(crate::ConstantEvaluationLimits::default().integer_bits());

                state
                    .ordinary_proof()
                    .range(&self.operand(state, *count))
                    .filter(|range| range.fits(&Range::new(BigInt::ZERO, limit)))
                    .and_then(|range| range.maximum)
                    .is_some_and(|upper| {
                        *maximum = Some((*count, u64::try_from(upper).expect("bounded nonnegative count fits u64")));

                        true
                    })
            }
            _ => true,
        }
    }

    fn machine_operation_is_valid(
        &self,
        state: &ExecutionState,
        operator: BoundOperator,
        operands: &[BoundExpressionId],
    ) -> bool {
        let [left, right] = operands else {
            return true;
        };

        let left_type = self.expression_type(*left);

        let Some(Range { minimum: Some(minimum), maximum: Some(maximum) }) =
            crate::representation::integer_range(self.request, left_type)
        else {
            return true;
        };

        let condition = |operator, operand, value| {
            ExecutionCondition::operation(operator, vec![self.operand(state, operand), integer(value, left_type)])
        };

        let required = match operator {
            BoundOperator::Exponentiate => condition(BoundOperator::GreaterEqual, *right, BigInt::ZERO),
            BoundOperator::ShiftLeft | BoundOperator::ShiftRight => {
                let width = maximum.bits() + u64::from(minimum < BigInt::ZERO);

                ExecutionCondition::operation(
                    BoundOperator::LogicalAnd,
                    vec![
                        condition(BoundOperator::GreaterEqual, *right, BigInt::ZERO),
                        condition(BoundOperator::Less, *right, BigInt::from(width)),
                    ],
                )
            }
            BoundOperator::Divide | BoundOperator::Remainder if minimum < BigInt::ZERO => {
                ExecutionCondition::operation(
                    BoundOperator::LogicalOr,
                    vec![
                        condition(BoundOperator::NotEqual, *left, minimum),
                        condition(BoundOperator::NotEqual, *right, BigInt::from(-1)),
                    ],
                )
            }
            _ => return true,
        };

        state.ordinary_proof().proves(&required)
    }

    fn valid_denominator(&self, state: &ExecutionState, expression: BoundExpressionId) -> bool {
        let ty = self
            .semantics
            .types()
            .expression(expression)
            .expect("checked denominator type")
            .ty();

        let Some(role) = crate::representation::type_representation(self.request, ty) else {
            return false;
        };

        let integer_zero = bray_symbols::IntegerConstant::from_u64(0);

        let kind = match role.numeric_kind() {
            // Only constant evaluation rejects a real or complex division by zero.
            Some(
                bray_compiler_known::NumericRepresentationKind::Real
                | bray_compiler_known::NumericRepresentationKind::Complex,
            ) if !self.certify_predicate => return true,
            Some(bray_compiler_known::NumericRepresentationKind::Integer) => {
                bray_symbols::ConstantValueKind::Integer(integer_zero)
            }
            Some(bray_compiler_known::NumericRepresentationKind::Real) => bray_symbols::ConstantValueKind::Real(
                crate::constant::floating::integer_to_real(&integer_zero, role)
                    .expect("zero is representable in every real format"),
            ),
            Some(bray_compiler_known::NumericRepresentationKind::Complex) => {
                let component = role.complex_component().expect("complex representation has a component type");

                let zero = crate::constant::floating::integer_to_real(&integer_zero, component)
                    .expect("complex zero is representable");

                bray_symbols::ConstantValueKind::Complex { real: zero, imaginary: zero }
            }
            None => return false,
        };

        let values = self.request.semantic_values();

        let zero = values
            .intern_constant_value(bray_symbols::ConstantValueData::new(ty, kind))
            .expect("typed numeric zero belongs to this store");

        let zero =
            ExecutionCondition::new(crate::ExecutionConditionKind::Literal(values.shared_constant_value_data(zero)));

        let value = self.value(state, expression);

        state
            .ordinary_proof()
            .proves(&ExecutionCondition::operation(BoundOperator::NotEqual, vec![value, zero]))
    }
}
