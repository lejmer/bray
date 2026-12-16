use bray_ir::{
    MirBinaryOperator as Op, MirBlockId, MirBlockKind, MirEdge, MirOperand, MirOperationKind, MirTerminatorKind,
};
use bray_symbols::{ConstantBinaryOperation, TypeId};

use super::super::core::{PredicateLowerer, PredicateLoweringContext, capacity};

/// Returns whether the power comes first, its base and exponent, and the other operand, when `operation` compares a
/// power with another value. `power` returns the base and exponent of an operand that is a power.
///
/// A compared power only needs to grow past the other operand, so it never needs more bits than that operand has.
pub(in crate::predicate) fn power_comparison<T: Copy>(
    operation: ConstantBinaryOperation,
    left: T,
    right: T,
    power: impl Fn(T) -> Option<(T, T)>,
) -> Option<(bool, T, T, T)> {
    if !matches!(
        operation,
        ConstantBinaryOperation::Equal
            | ConstantBinaryOperation::NotEqual
            | ConstantBinaryOperation::Less
            | ConstantBinaryOperation::LessOrEqual
            | ConstantBinaryOperation::Greater
            | ConstantBinaryOperation::GreaterOrEqual
    ) {
        return None;
    }

    power(left)
        .map(|(base, exponent)| (true, base, exponent, right))
        .or_else(|| power(right).map(|(base, exponent)| (false, base, exponent, left)))
}

impl<C: PredicateLoweringContext + ?Sized> PredicateLowerer<'_, C> {
    /// Compares the power `base ** exponent` with `other`, the power on the left when `power_first` holds.
    ///
    /// The exact power of an unbounded exponent can need more bits than any type has. Once its magnitude passes every
    /// value of `other`, the comparison no longer depends on it, so the power stops growing there. A power whose exact
    /// type is no wider than the bounded one is computed exactly.
    pub(in crate::predicate) fn compared_power(
        &mut self,
        block: MirBlockId,
        operation: ConstantBinaryOperation,
        power_first: bool,
        (base, exponent): (MirOperand, MirOperand),
        other: MirOperand,
        ty: TypeId,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        let (base_bits, base_signed) = self
            .integer_shape(&base)
            .expect("checked exponentiation retains an integer base");

        let (other_bits, _) = self
            .integer_shape(&other)
            .expect("checked power comparison retains an integer operand");

        // Every value of `other` has a magnitude below `2^other_bits`, so `2^other_bits + 1` passes them all. The product
        // of two magnitudes up to that fits in `2 * other_bits + 3` signed bits.
        let bound_bits = u64::from(other_bits);
        let work_bits = (2 * bound_bits + 3).max(u64::from(base_bits) + 1);

        let (block, power) = if u64::from(base_bits).saturating_mul(self.maximum_shift(&exponent)) <= work_bits {
            self.power(block, base, exponent, None)?
        } else {
            self.bounded_power(block, (base, base_signed), exponent, bound_bits, work_bits)?
        };

        let (left, right) = if power_first {
            (power, other)
        } else {
            (other, power)
        };

        self.binary(block, operation, left, right, ty)
    }

    /// Returns `base ** exponent`, or a value of the same sign whose magnitude is `2^bound_bits + 1` when the exact
    /// magnitude is larger.
    fn bounded_power(
        &mut self,
        block: MirBlockId,
        (base, base_signed): (MirOperand, bool),
        exponent: MirOperand,
        bound_bits: u64,
        work_bits: u64,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        let work = self.integer_type(work_bits, true)?;
        let one = self.integer(work, 1)?;
        let shifted = self.machine(block, Op::ShiftLeft, one.clone(), self.integer(work, bound_bits)?, work)?;
        let cap = self.machine(block, Op::Add, shifted, one.clone(), work)?;

        let base = self.convert(block, base, work)?;

        let (block, negative, magnitude) = if base_signed {
            let negative = self.machine(block, Op::LessThan, base.clone(), self.integer(work, 0)?, self.boolean)?;

            let (block, magnitude) = self.negated_when(block, negative.clone(), base, work)?;

            (block, Some(negative), magnitude)
        } else {
            (block, None, base)
        };

        let (block, factor) = self.capped(block, magnitude, &cap, work)?;

        let count_type = self.builder.operand_type(&exponent);

        let header = self
            .builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(capacity)?;

        let body = self
            .builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(capacity)?;

        let done = self
            .builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(capacity)?;

        let count = MirOperand::Value(self.parameter(header, count_type)?);
        let result = MirOperand::Value(self.parameter(header, work)?);
        let square = MirOperand::Value(self.parameter(header, work)?);

        self.terminate(
            block,
            MirTerminatorKind::Goto(MirEdge::new(header, [exponent.clone(), one, factor])),
        )?;

        let zero = self.integer(count_type, 0)?;
        let active = self.machine(header, Op::GreaterThan, count.clone(), zero.clone(), self.boolean)?;

        self.terminate(
            header,
            MirTerminatorKind::Branch {
                condition: active,
                then_edge: MirEdge::new(body, []),
                else_edge: MirEdge::new(done, []),
            },
        )?;

        // Square and multiply: each step uses the low bit of the count, then halves it.
        let low = self.machine(body, Op::BitwiseAnd, count.clone(), self.integer(count_type, 1)?, count_type)?;
        let odd = self.machine(body, Op::NotEqual, low, zero.clone(), self.boolean)?;

        let (continued, result_next) = self.branch_values(
            body,
            odd,
            work,
            |lowerer, block| {
                let product = lowerer.machine(block, Op::Multiply, result.clone(), square.clone(), work)?;

                lowerer.capped(block, product, &cap, work)
            },
            |_, block| Ok((block, result.clone())),
        )?;

        let squared = self.machine(continued, Op::Multiply, square.clone(), square, work)?;

        let (continued, square_next) = self.capped(continued, squared, &cap, work)?;

        let count_next = self.machine(continued, Op::ShiftRight, count, self.integer(count_type, 1)?, count_type)?;

        self.terminate(
            continued,
            MirTerminatorKind::Goto(MirEdge::new(header, [count_next, result_next, square_next])),
        )?;

        let Some(negative) = negative else {
            return Ok((done, result));
        };

        // A negative base gives a negative power when the exponent is odd.
        let low = self.machine(done, Op::BitwiseAnd, exponent, self.integer(count_type, 1)?, count_type)?;
        let odd = self.machine(done, Op::NotEqual, low, zero, self.boolean)?;
        let negative = self.machine(done, Op::BitwiseAnd, negative, odd, self.boolean)?;

        self.negated_when(done, negative, result, work)
    }

    /// Returns `-value` when `condition` holds, and `value` otherwise.
    fn negated_when(
        &mut self,
        block: MirBlockId,
        condition: MirOperand,
        value: MirOperand,
        ty: TypeId,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        self.branch_values(
            block,
            condition,
            ty,
            |lowerer, block| {
                let negated = lowerer.value(
                    block,
                    MirOperationKind::Unary {
                        operator: bray_ir::MirUnaryOperator::Negate,
                        operand: value.clone(),
                    },
                    ty,
                )?;

                Ok((block, negated))
            },
            |_, block| Ok((block, value.clone())),
        )
    }

    /// Returns `value`, or `cap` when `value` is larger.
    fn capped(
        &mut self,
        block: MirBlockId,
        value: MirOperand,
        cap: &MirOperand,
        ty: TypeId,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        let above = self.machine(block, Op::GreaterThan, value.clone(), cap.clone(), self.boolean)?;

        self.branch_values(
            block,
            above,
            ty,
            |_, block| Ok((block, cap.clone())),
            |_, block| Ok((block, value)),
        )
    }
}
