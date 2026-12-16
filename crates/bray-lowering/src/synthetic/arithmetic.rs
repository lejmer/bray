use std::num::NonZeroU16;

use bray_compiler_known::{ImplementationHook, IntegerRepresentation, RepresentationRole};
use bray_ir::{
    MirAggregate, MirAggregateKind, MirBinaryOperator, MirBlockId, MirBlockKind, MirEdge, MirImmediateValue,
    MirNumericConversionKind, MirOperand, MirOperationKind, MirSourceAnchor, MirTerminatorKind, MirUnitBuilder,
};
use bray_symbols::{
    AvailableCompilerKnownSymbols, ConstantValueData, ConstantValueKind, IntegerConstant, IntegerSign,
    NamedTypeSymbolId, SemanticValueStore, StructSymbolId, TypeData, TypeId,
};

use crate::SyntheticLoweringError;

/// What an integer arithmetic policy gives where the operator has no result.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Policy {
    Wrapping,
    Saturating,
    Checked,
}

fn operation(hook: ImplementationHook) -> (Policy, MirBinaryOperator) {
    use ImplementationHook as Hook;
    use MirBinaryOperator as Operator;

    match hook {
        Hook::IntegerWrappingAdd => (Policy::Wrapping, Operator::Add),
        Hook::IntegerWrappingSubtract => (Policy::Wrapping, Operator::Subtract),
        Hook::IntegerWrappingMultiply => (Policy::Wrapping, Operator::Multiply),
        Hook::IntegerSaturatingAdd => (Policy::Saturating, Operator::Add),
        Hook::IntegerSaturatingSubtract => (Policy::Saturating, Operator::Subtract),
        Hook::IntegerSaturatingMultiply => (Policy::Saturating, Operator::Multiply),
        Hook::IntegerCheckedAdd => (Policy::Checked, Operator::Add),
        Hook::IntegerCheckedSubtract => (Policy::Checked, Operator::Subtract),
        Hook::IntegerCheckedMultiply => (Policy::Checked, Operator::Multiply),
        Hook::IntegerCheckedDivide => (Policy::Checked, Operator::Divide),
        Hook::IntegerCheckedRemainder => (Policy::Checked, Operator::Remainder),
        Hook::IntegerCheckedShiftLeft => (Policy::Checked, Operator::ShiftLeft),
        Hook::IntegerCheckedShiftRight => (Policy::Checked, Operator::ShiftRight),
        _ => panic!("{hook:?} isn't an integer arithmetic policy"),
    }
}

/// Builds the body of an integer arithmetic policy for one integer type. The machine operators wrap, so the body tests
/// the operator's requirement first and runs the operator only where it has a result, or where the policy wraps.
pub(super) struct IntegerArithmetic<'build> {
    pub(super) builder: &'build mut MirUnitBuilder,
    pub(super) values: &'build SemanticValueStore,
    pub(super) symbols: &'build AvailableCompilerKnownSymbols,
    pub(super) source: MirSourceAnchor,
    /// The type of both operands.
    pub(super) ty: TypeId,
    /// The type of the result: the operand type, or a nullable of it for a checked policy.
    pub(super) result: TypeId,
    pub(super) representation: IntegerRepresentation,
    pub(super) pointer_width: u16,
}

impl IntegerArithmetic<'_> {
    pub(super) fn lower(
        mut self,
        hook: ImplementationHook,
        entry: MirBlockId,
        left: MirOperand,
        right: MirOperand,
    ) -> Result<(), SyntheticLoweringError> {
        let (policy, operator) = operation(hook);

        if policy == Policy::Wrapping {
            let value = self.binary(entry, operator, left, right, self.ty)?;

            self.ret(entry, value);

            return Ok(());
        }

        let boolean = self.boolean()?;

        let fails = match operator {
            MirBinaryOperator::Add | MirBinaryOperator::Subtract | MirBinaryOperator::Multiply => {
                let (below, above) = self.exact_outside(entry, operator, left.clone(), right.clone())?;

                if policy == Policy::Saturating {
                    return self.saturate(entry, operator, (left, right), (below, above));
                }

                self.binary(entry, MirBinaryOperator::BitwiseOr, below, above, boolean)?
            }
            MirBinaryOperator::Divide | MirBinaryOperator::Remainder => {
                let zero = self.integer(self.ty, &IntegerConstant::from_u64(0))?;
                let by_zero = self.binary(entry, MirBinaryOperator::Equal, right.clone(), zero, boolean)?;

                if self.signed() {
                    // The result of the minimum divided by -1 is one past the maximum.
                    let minimum = self.integer(self.ty, &self.minimum())?;
                    let negative_one = self.integer(self.ty, &IntegerConstant::from_u64(1).negated())?;

                    let at_minimum = self.binary(entry, MirBinaryOperator::Equal, left.clone(), minimum, boolean)?;

                    let by_negative_one =
                        self.binary(entry, MirBinaryOperator::Equal, right.clone(), negative_one, boolean)?;

                    let overflows =
                        self.binary(entry, MirBinaryOperator::BitwiseAnd, at_minimum, by_negative_one, boolean)?;

                    self.binary(entry, MirBinaryOperator::BitwiseOr, by_zero, overflows, boolean)?
                } else {
                    by_zero
                }
            }
            MirBinaryOperator::ShiftLeft | MirBinaryOperator::ShiftRight => {
                let width = self.integer(self.ty, &IntegerConstant::from_u64(u64::from(self.bits())))?;

                let too_far =
                    self.binary(entry, MirBinaryOperator::GreaterThanOrEqual, right.clone(), width, boolean)?;

                if self.signed() {
                    let zero = self.integer(self.ty, &IntegerConstant::from_u64(0))?;
                    let negative = self.binary(entry, MirBinaryOperator::LessThan, right.clone(), zero, boolean)?;

                    self.binary(entry, MirBinaryOperator::BitwiseOr, negative, too_far, boolean)?
                } else {
                    too_far
                }
            }
            _ => panic!("integer arithmetic policy has an integer operator, actual: {operator:?}"),
        };

        let absent = self.block()?;
        let present = self.block()?;

        self.builder.set_terminator(
            entry,
            self.source.clone(),
            MirTerminatorKind::Branch {
                condition: fails,
                then_edge: MirEdge::new(absent, []),
                else_edge: MirEdge::new(present, []),
            },
        );

        let none = MirOperand::Immediate {
            value: MirImmediateValue::NullableAbsent,
            ty: self.result,
        };

        self.ret(absent, none);

        let value = self.binary(present, operator, left, right, self.ty)?;

        let value = self.push(
            present,
            MirOperationKind::Aggregate(MirAggregate::new(MirAggregateKind::NullablePresent, [value])),
            self.result,
        )?;

        self.ret(present, value);

        Ok(())
    }

    /// Returns whether the exact result of an operator is below and above the range of the operand type. The exact
    /// result is calculated in an integer type wide enough for every result.
    fn exact_outside(
        &mut self,
        entry: MirBlockId,
        operator: MirBinaryOperator,
        left: MirOperand,
        right: MirOperand,
    ) -> Result<(MirOperand, MirOperand), SyntheticLoweringError> {
        let bits = self.bits();

        let wide_bits = match operator {
            MirBinaryOperator::Multiply => 2 * bits + 1,
            _ => bits + 2,
        };

        let wide = self
            .values
            .intern_type(TypeData::ExactInteger {
                bits: NonZeroU16::new(wide_bits).expect("a wide integer has bits"),
                signed: true,
            })
            .map_err(SyntheticLoweringError::SemanticValue)?;

        let widen = |this: &mut Self, operand| {
            this.push(
                entry,
                MirOperationKind::NumericConversion {
                    kind: MirNumericConversionKind::Truncate,
                    operand,
                    contract: None,
                },
                wide,
            )
        };

        let left = widen(self, left)?;
        let right = widen(self, right)?;

        let exact = self.binary(entry, operator, left, right, wide)?;

        let boolean = self.boolean()?;
        let minimum = self.integer(wide, &self.minimum())?;
        let maximum = self.integer(wide, &self.maximum())?;

        let below = self.binary(entry, MirBinaryOperator::LessThan, exact.clone(), minimum, boolean)?;
        let above = self.binary(entry, MirBinaryOperator::GreaterThan, exact, maximum, boolean)?;

        Ok((below, above))
    }

    fn saturate(
        mut self,
        entry: MirBlockId,
        operator: MirBinaryOperator,
        (left, right): (MirOperand, MirOperand),
        (below, above): (MirOperand, MirOperand),
    ) -> Result<(), SyntheticLoweringError> {
        let to_maximum = self.block()?;
        let not_above = self.block()?;
        let to_minimum = self.block()?;
        let fits = self.block()?;

        // A value belongs to its block, so the second test reaches the next block as its parameter.
        let boolean = self.boolean()?;

        let below_in_next = self
            .builder
            .push_block_parameter(not_above, self.source.clone(), boolean)
            .map_err(SyntheticLoweringError::Capacity)?;

        self.builder.set_terminator(
            entry,
            self.source.clone(),
            MirTerminatorKind::Branch {
                condition: above,
                then_edge: MirEdge::new(to_maximum, []),
                else_edge: MirEdge::new(not_above, [below]),
            },
        );

        self.builder.set_terminator(
            not_above,
            self.source.clone(),
            MirTerminatorKind::Branch {
                condition: MirOperand::Value(below_in_next),
                then_edge: MirEdge::new(to_minimum, []),
                else_edge: MirEdge::new(fits, []),
            },
        );

        let maximum = self.integer(self.ty, &self.maximum())?;
        let minimum = self.integer(self.ty, &self.minimum())?;

        self.ret(to_maximum, maximum);
        self.ret(to_minimum, minimum);

        let value = self.binary(fits, operator, left, right, self.ty)?;

        self.ret(fits, value);

        Ok(())
    }

    fn bits(&self) -> u16 {
        match self.representation {
            IntegerRepresentation::Signed(bits) | IntegerRepresentation::Unsigned(bits) => bits,
            IntegerRepresentation::TargetSigned | IntegerRepresentation::TargetUnsigned => self.pointer_width,
        }
    }

    const fn signed(&self) -> bool {
        matches!(
            self.representation,
            IntegerRepresentation::Signed(_) | IntegerRepresentation::TargetSigned
        )
    }

    fn minimum(&self) -> IntegerConstant {
        if self.signed() {
            IntegerConstant::new(IntegerSign::Negative, (1_u128 << (self.bits() - 1)).to_be_bytes())
        } else {
            IntegerConstant::from_u64(0)
        }
    }

    fn maximum(&self) -> IntegerConstant {
        let magnitude_bits = self.bits() - u16::from(self.signed());

        IntegerConstant::new(IntegerSign::NonNegative, (u128::MAX >> (128 - magnitude_bits)).to_be_bytes())
    }

    fn boolean(&self) -> Result<TypeId, SyntheticLoweringError> {
        let symbol = self
            .symbols
            .representation_symbol::<StructSymbolId>(RepresentationRole::ScalarBool)
            .expect("an integer arithmetic policy has the bool representation");

        self.values
            .intern_non_generic_named_type(NamedTypeSymbolId::Struct(symbol))
            .map_err(SyntheticLoweringError::SemanticValue)
    }

    fn integer(&self, ty: TypeId, value: &IntegerConstant) -> Result<MirOperand, SyntheticLoweringError> {
        let value = self
            .values
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Integer(value.clone())))
            .map_err(SyntheticLoweringError::SemanticValue)?;

        Ok(MirOperand::Constant { value, ty })
    }

    fn block(&mut self) -> Result<MirBlockId, SyntheticLoweringError> {
        self.builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(SyntheticLoweringError::Capacity)
    }

    fn binary(
        &mut self,
        block: MirBlockId,
        operator: MirBinaryOperator,
        left: MirOperand,
        right: MirOperand,
        ty: TypeId,
    ) -> Result<MirOperand, SyntheticLoweringError> {
        self.push(block, MirOperationKind::Binary { operator, left, right }, ty)
    }

    fn push(
        &mut self,
        block: MirBlockId,
        operation: MirOperationKind,
        ty: TypeId,
    ) -> Result<MirOperand, SyntheticLoweringError> {
        let commit = self
            .builder
            .push_operation(block, self.source.clone(), operation, Some(ty))
            .map_err(SyntheticLoweringError::Capacity)?;

        Ok(MirOperand::Value(
            commit.result().expect("integer arithmetic operation produces its typed value"),
        ))
    }

    fn ret(&mut self, block: MirBlockId, value: MirOperand) {
        self.builder
            .set_terminator(block, self.source.clone(), MirTerminatorKind::Return { value: Some(value) });
    }
}
