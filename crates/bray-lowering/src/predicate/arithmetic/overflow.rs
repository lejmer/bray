use bray_ir::{MirBinaryOperator, MirBlockId, MirOperand, MirOperationKind, MirUnaryOperator};
use bray_symbols::{ConstantBinaryOperation, ConstantTermData, ConstantTermId, ConstantValueKind, TypeData, TypeId};

use super::super::core::{PredicateLowerer, PredicateLoweringContext};
use super::integer::machine_operator;
use crate::overflow::{PassedLimit, integer_limits, is_below, passed_limit};

/// A condition that keeps the result of an integer operator within one limit of its operand type.
pub(in crate::predicate) struct ResultLimit {
    operator: MirBinaryOperator,
    left: ConstantTermId,
    right: ConstantTermId,
    /// Whether the limit is the minimum of the type. Otherwise it is the maximum.
    is_minimum: bool,
    ty: TypeId,
    signed: bool,
}

impl<C: PredicateLoweringContext + ?Sized> PredicateLowerer<'_, C> {
    /// Returns the limit that a comparison states, when it compares the exact sum, difference or product of two inputs
    /// of one integer type with the minimum or the maximum of that type.
    pub(in crate::predicate) fn result_limit(
        &self,
        operation: ConstantBinaryOperation,
        result: ConstantTermId,
        limit: ConstantTermId,
    ) -> Option<ResultLimit> {
        let is_minimum = match operation {
            ConstantBinaryOperation::GreaterOrEqual => true,
            ConstantBinaryOperation::LessOrEqual => false,
            _ => return None,
        };

        let values = self.context.semantic_values();

        let (ConstantTermData::Binary { operation, left, right }, ConstantTermData::Value(limit)) =
            (values.constant_term_data(result), values.constant_term_data(limit))
        else {
            return None;
        };

        let operator = match operation {
            ConstantBinaryOperation::Add | ConstantBinaryOperation::Subtract | ConstantBinaryOperation::Multiply => {
                machine_operator(*operation)
            }
            _ => return None,
        };

        let ty = self.input_type(*left)?;
        let shape = self.integer_type_shape(ty)?;

        if self.input_type(*right) != Some(ty) {
            return None;
        }

        let ConstantValueKind::Integer(limit) = values.constant_value_data(*limit).kind() else {
            return None;
        };

        let (minimum, maximum) = integer_limits(shape);

        let expected = if is_minimum {
            minimum
        } else {
            maximum
        };

        (*limit == expected).then_some(ResultLimit {
            operator,
            left: *left,
            right: *right,
            is_minimum,
            ty,
            signed: shape.1,
        })
    }

    /// Returns the type of the value that a term reads from an input, through its borrow.
    fn input_type(&self, term: ConstantTermId) -> Option<TypeId> {
        let values = self.context.semantic_values();

        let ConstantTermData::CallableArgument(ordinal) = values.constant_term_data(term) else {
            return None;
        };

        let input = self.inputs.get(usize::try_from(ordinal.raw()).ok()?)?.as_ref()?;
        let ty = self.builder.operand_type(input);

        Some(match values.type_data(ty) {
            TypeData::Borrow { target, .. } => *target,
            _ => ty,
        })
    }

    /// Tells whether a result keeps its limit. Overflow is the unlikely case, and only there the limit that the result
    /// passes matters. The two conditions of an operator therefore share one test where neither fails.
    pub(in crate::predicate) fn keeps_limit(
        &mut self,
        block: MirBlockId,
        limit: &ResultLimit,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        let (ty, boolean) = (limit.ty, self.boolean);

        let (block, left) = self.term(block, limit.left, ty)?;

        let (block, right) = self.term(block, limit.right, ty)?;

        let left = self.observe(block, left)?;
        let right = self.observe(block, right)?;

        let sign = match (passed_limit(limit.operator, limit.signed), limit.is_minimum) {
            (PassedLimit::Minimum, false) | (PassedLimit::Maximum, true) => {
                return Ok((block, self.boolean_value(true)));
            }
            (PassedLimit::Minimum, true) | (PassedLimit::Maximum, false) => None,
            (PassedLimit::BySign(sign), _) => Some(sign),
        };

        let overflow = limit
            .operator
            .overflow()
            .expect("a sum, a difference and a product can overflow");

        let overflows = self.machine(block, overflow, left.clone(), right.clone(), boolean)?;

        let Some(sign) = sign else {
            let keeps = self.value(
                block,
                MirOperationKind::Unary {
                    operator: MirUnaryOperator::Not,
                    operand: overflows,
                },
                boolean,
            )?;

            return Ok((block, keeps));
        };

        self.branch_values(
            block,
            overflows,
            boolean,
            |lowerer, block| {
                let zero = lowerer.integer(ty, 0)?;

                let below = is_below(sign, (left, right), (ty, boolean), zero, |operator, left, right, ty| {
                    lowerer.machine(block, operator, left, right, ty)
                })?;

                if !limit.is_minimum {
                    return Ok((block, below));
                }

                let above = lowerer.value(
                    block,
                    MirOperationKind::Unary { operator: MirUnaryOperator::Not, operand: below },
                    boolean,
                )?;

                Ok((block, above))
            },
            |lowerer, block| Ok((block, lowerer.boolean_value(true))),
        )
    }
}
