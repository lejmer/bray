use std::num::NonZeroU16;

use bray_compiler_known::{IntegerRepresentation, RepresentationRole};
use bray_ir::{
    MirBinaryOperator, MirBlockId, MirBlockKind, MirEdge, MirImmediateValue, MirOperand, MirOperationKind, MirPlace,
    MirProjectionKind, MirTerminatorKind,
};
use bray_symbols::{TypeData, TypeId};

use super::integer::truncate;
use super::iteration::IterationLowerer;
use crate::lowering::LoweringError;

/// Where control goes after a step through a range.
pub(crate) struct RangeStep {
    /// Reached with the next item.
    pub(crate) item: MirBlockId,
    /// The item, which only its own block sets.
    pub(crate) value: MirOperand,
    /// Reached when the range has no items left.
    pub(crate) exhausted: MirBlockId,
}

impl IterationLowerer<'_> {
    /// Ends a block by taking the next item of a range. The item goes to one block and the end of the range to another.
    pub(crate) fn range_step(&mut self, block: MirBlockId, cursor: &MirPlace) -> Result<RangeStep, LoweringError> {
        let source = self.source.clone();

        let (next, available) = self.range_position(block, cursor)?;

        let item = self.builder.push_block(source.clone(), MirBlockKind::Ordinary)?;
        let exhausted = self.builder.push_block(source.clone(), MirBlockKind::Ordinary)?;

        self.builder.set_terminator(
            block,
            source,
            MirTerminatorKind::Branch {
                condition: available,
                then_edge: MirEdge::new(item, []),
                else_edge: MirEdge::new(exhausted, []),
            },
        );

        let value = self.take_range_item(item, &next)?;

        Ok(RangeStep { item, value, exhausted })
    }

    /// Takes the next item of a range as a nullable value of type `result`.
    pub(crate) fn range_next(
        &mut self,
        block: MirBlockId,
        cursor: &MirPlace,
        result: TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let (next, available) = self.range_position(block, cursor)?;

        self.next_element(block, available, result, |lowering, item| {
            let value = lowering.take_range_item(item, &next)?;

            lowering.push_nullable_present(item, lowering.source.clone(), value, result)
        })
    }

    /// Counts the items that a range still gives, as a nullable value of type `result`. It is `none` when `usize` can't hold
    /// the number.
    pub(super) fn range_remaining(
        &mut self,
        block: MirBlockId,
        cursor: &MirPlace,
        result: TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let source = self.source.clone();
        let pointer_width = self.builder.target().machine().pointer_width_bits().get();

        let TypeData::Nullable(integer) = *self.values.type_data(result) else {
            panic!("the count of a range is a nullable value");
        };

        let (next, available) = self.range_position(block, cursor)?;

        let end = cursor.clone().project(MirProjectionKind::TupleField(1), next.ty());

        let representation = self
            .symbols
            .type_representation(self.values, next.ty())
            .and_then(|representation| representation.integer_representation())
            .expect("the bounds of a range are integers");

        let width = match representation {
            IntegerRepresentation::Signed(bits) | IntegerRepresentation::Unsigned(bits) => bits,
            IntegerRepresentation::TargetSigned | IntegerRepresentation::TargetUnsigned => pointer_width,
        };

        // Each bound, their difference and the maximum of `usize` fit one bit wider than the wider type, signed.
        let wide = self.values.intern_type(TypeData::ExactInteger {
            bits: NonZeroU16::new(width.max(pointer_width) + 1).expect("a wide integer has bits"),
            signed: true,
        })?;

        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        let [counted, empty, fits, join] =
            [0; 4].map(|_| self.builder.push_block(source.clone(), MirBlockKind::Ordinary));

        let (counted, empty, fits, join) = (counted?, empty?, fits?, join?);

        let output = self.builder.push_block_parameter(join, source.clone(), result)?;

        self.builder.set_terminator(
            block,
            source.clone(),
            MirTerminatorKind::Branch {
                condition: available,
                then_edge: MirEdge::new(counted, []),
                else_edge: MirEdge::new(empty, []),
            },
        );

        let zero = crate::operand::integer_constant(self.values, integer, 0)?;
        let none_left = self.push_nullable_present(empty, source.clone(), zero, result)?;

        self.builder
            .set_terminator(empty, source.clone(), MirTerminatorKind::Goto(MirEdge::new(join, [none_left])));

        let start = self.push_typed_value_operation(counted, source.clone(), truncate(MirOperand::Copy(next)), wide)?;
        let end = self.push_typed_value_operation(counted, source.clone(), truncate(MirOperand::Copy(end)), wide)?;

        let count = self.push_typed_value_operation(
            counted,
            source.clone(),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::Subtract,
                left: end,
                right: start,
            },
            wide,
        )?;

        let maximum = crate::operand::integer_constant(self.values, wide, u64::MAX >> (64 - pointer_width))?;

        let is_counted = self.push_typed_value_operation(
            counted,
            source.clone(),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::LessThanOrEqual,
                left: count.clone(),
                right: maximum,
            },
            boolean,
        )?;

        self.builder.set_terminator(
            counted,
            source.clone(),
            MirTerminatorKind::Branch {
                condition: is_counted,
                then_edge: MirEdge::new(fits, []),
                else_edge: MirEdge::new(
                    join,
                    [Self::immediate_operand(
                        result,
                        MirImmediateValue::NullableAbsent,
                    )],
                ),
            },
        );

        let count = self.push_typed_value_operation(fits, source.clone(), truncate(count), integer)?;
        let present = self.push_nullable_present(fits, source.clone(), count, result)?;

        self.builder
            .set_terminator(fits, source, MirTerminatorKind::Goto(MirEdge::new(join, [present])));

        Ok((join, MirOperand::Value(output)))
    }

    /// Returns the place of the next item of a range, and whether the range still has that item.
    fn range_position(
        &mut self,
        block: MirBlockId,
        cursor: &MirPlace,
    ) -> Result<(MirPlace, MirOperand), LoweringError> {
        let element_type = self
            .symbols
            .unary_representation_argument(self.values, RepresentationRole::Range, cursor.ty())
            .unwrap_or_else(|| panic!("a range step advances a range, not {:?}", cursor.ty()));

        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        // Source can't name the bounds of a range. Its representation is a pair of them.
        let [next, end] =
            [0, 1].map(|bound| cursor.clone().project(MirProjectionKind::TupleField(bound), element_type));

        let available = self.push_typed_value_operation(
            block,
            self.source.clone(),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::LessThan,
                left: MirOperand::Copy(next.clone()),
                right: MirOperand::Copy(end),
            },
            boolean,
        )?;

        Ok((next, available))
    }

    /// Reads the item at `next` and moves the range past it. The item is below the end of the range, so the position
    /// after it fits its type.
    fn take_range_item(&mut self, block: MirBlockId, next: &MirPlace) -> Result<MirOperand, LoweringError> {
        let value =
            self.materialize_synthetic_place(block, self.source.clone(), MirOperand::Copy(next.clone()), next.ty())?;

        self.advance(block, next)?;

        Ok(MirOperand::Copy(value))
    }
}
