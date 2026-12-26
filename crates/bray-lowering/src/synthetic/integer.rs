use std::num::NonZeroU16;

use bray_bound_tree::{ConstructionInputId, ConstructionTarget};
use bray_compiler_known::{ImplementationHook, IntegerRepresentation, RepresentationRole};
use bray_ir::{
    MirAggregate, MirAggregateKind, MirBinaryOperator, MirBlockId, MirBlockKind, MirConstruction, MirConstructionInput,
    MirEdge, MirImmediateValue, MirNumericConversionKind, MirOperand, MirOperationKind, MirSourceAnchor,
    MirTerminatorKind, MirUnaryOperator, MirUnitBuilder,
};
use bray_symbols::{
    AvailableCompilerKnownSymbols, ConstantValueData, ConstantValueKind, IntegerConstant, NamedTypeSymbolId,
    SemanticValueStore, StructSymbolId, TypeData, TypeId, UnionPayloadFieldSymbolId, UnionVariantSymbolId,
};

use crate::SyntheticLoweringError;
use crate::overflow::{PassedLimit, integer_limits, integer_shape, is_below, passed_limit};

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

/// Returns the operation of the integers `inputs` that counts, rotates or reverses bits.
pub(super) fn bit_operation(hook: ImplementationHook, inputs: Vec<MirOperand>) -> MirOperationKind {
    use ImplementationHook as Hook;

    let mut inputs = inputs.into_iter();
    let mut input = || inputs.next().expect("a bit operation has its declared inputs");

    let operation = match hook {
        Hook::IntegerCountOnes => MirOperationKind::Unary {
            operator: MirUnaryOperator::CountOnes,
            operand: input(),
        },
        Hook::IntegerCountLeadingZeros => MirOperationKind::Unary {
            operator: MirUnaryOperator::CountLeadingZeros,
            operand: input(),
        },
        Hook::IntegerCountTrailingZeros => MirOperationKind::Unary {
            operator: MirUnaryOperator::CountTrailingZeros,
            operand: input(),
        },
        Hook::IntegerReverseBytes => MirOperationKind::Unary {
            operator: MirUnaryOperator::ReverseBytes,
            operand: input(),
        },
        Hook::IntegerRotateLeft => MirOperationKind::Binary {
            operator: MirBinaryOperator::RotateLeft,
            left: input(),
            right: input(),
        },
        Hook::IntegerRotateRight => MirOperationKind::Binary {
            operator: MirBinaryOperator::RotateRight,
            left: input(),
            right: input(),
        },
        _ => panic!("{hook:?} doesn't count, rotate or reverse bits"),
    };

    assert!(inputs.next().is_none(), "{hook:?} uses every input");

    operation
}

/// Builds the body of an integer policy for one integer type: an arithmetic policy or a checked conversion. The machine
/// operators wrap, so the body tests the operator's requirement first and runs the operator only where it has a result,
/// or where the policy wraps.
pub(super) struct IntegerPolicy<'build> {
    pub(super) builder: &'build mut MirUnitBuilder,
    pub(super) values: &'build SemanticValueStore,
    pub(super) symbols: &'build AvailableCompilerKnownSymbols,
    pub(super) source: MirSourceAnchor,
    /// The type of every operand.
    pub(super) ty: TypeId,
    /// The type of the result: the operand type, a nullable of it for a checked policy, or the `Result` of a
    /// conversion.
    pub(super) result: TypeId,
    pub(super) representation: IntegerRepresentation,
    pub(super) pointer_width: u16,
}

impl IntegerPolicy<'_> {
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
                let overflow = operator.overflow().expect("a sum, a difference and a product can overflow");
                let overflows = self.binary(entry, overflow, left.clone(), right.clone(), boolean)?;

                if policy == Policy::Saturating {
                    return self.saturate(entry, operator, (left, right), overflows);
                }

                overflows
            }
            MirBinaryOperator::Divide | MirBinaryOperator::Remainder => {
                let zero = self.integer(self.ty, &IntegerConstant::from_u64(0))?;
                let by_zero = self.binary(entry, MirBinaryOperator::Equal, right.clone(), zero, boolean)?;

                if self.signed() {
                    // The result of the minimum divided by -1 is one past the maximum.
                    let minimum = self.integer(self.ty, &integer_limits(self.shape()).0)?;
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
                let width = self.integer(self.ty, &IntegerConstant::from_u64(u64::from(self.shape().0)))?;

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

        self.branch(entry, fails, absent, present);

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

    /// Converts the operand to an integer type, or gives `ConversionError.OutOfRange` when its value doesn't fit.
    pub(super) fn convert(
        mut self,
        entry: MirBlockId,
        value: MirOperand,
        (target, target_representation): (TypeId, IntegerRepresentation),
    ) -> Result<(), SyntheticLoweringError> {
        let ([_, error], result) = self
            .symbols
            .result_payloads(self.values, self.result)
            .expect("a checked conversion returns a Result");

        let out_of_range = self
            .symbols
            .conversion_out_of_range()
            .expect("a checked conversion has the ConversionError representation");

        let target_shape = integer_shape(target_representation, self.pointer_width);

        // Every value of both types fits one bit wider than the wider type, signed.
        let wide_bits = self.shape().0.max(target_shape.0) + 1;

        let wide = self
            .values
            .intern_type(TypeData::ExactInteger {
                bits: NonZeroU16::new(wide_bits).expect("a wide integer has bits"),
                signed: true,
            })
            .map_err(SyntheticLoweringError::SemanticValue)?;

        let exact = self.push(entry, truncate(value.clone()), wide)?;

        let boolean = self.boolean()?;

        let (minimum, maximum) = integer_limits(target_shape);

        let minimum = self.integer(wide, &minimum)?;
        let maximum = self.integer(wide, &maximum)?;

        let below = self.binary(entry, MirBinaryOperator::LessThan, exact.clone(), minimum, boolean)?;
        let above = self.binary(entry, MirBinaryOperator::GreaterThan, exact, maximum, boolean)?;
        let outside = self.binary(entry, MirBinaryOperator::BitwiseOr, below, above, boolean)?;

        let failed = self.block()?;
        let fits = self.block()?;

        self.branch(entry, outside, failed, fits);

        let reason = self.push(
            failed,
            MirOperationKind::Construct(MirConstruction::new(ConstructionTarget::UnionVariant(out_of_range), [])),
            error,
        )?;

        let failure = self.variant(failed, (result.error_variant(), result.error_field()), reason)?;

        self.ret(failed, failure);

        let converted = self.push(fits, truncate(value), target)?;
        let success = self.variant(fits, (result.success_variant(), result.success_field()), converted)?;

        self.ret(fits, success);

        Ok(())
    }

    /// Constructs a `Result` variant with its one payload.
    fn variant(
        &mut self,
        block: MirBlockId,
        (variant, field): (UnionVariantSymbolId, UnionPayloadFieldSymbolId),
        payload: MirOperand,
    ) -> Result<MirOperand, SyntheticLoweringError> {
        self.push(
            block,
            MirOperationKind::Construct(MirConstruction::new(
                ConstructionTarget::UnionVariant(variant),
                [MirConstructionInput::new(
                    ConstructionInputId::UnionPayloadField(field),
                    0,
                    payload,
                )],
            )),
            self.result,
        )
    }

    /// Returns the operator's result, or where it is outside the operand type the limit that it passes.
    fn saturate(
        mut self,
        entry: MirBlockId,
        operator: MirBinaryOperator,
        (left, right): (MirOperand, MirOperand),
        overflows: MirOperand,
    ) -> Result<(), SyntheticLoweringError> {
        let outside = self.block()?;
        let fits = self.block()?;

        self.branch(entry, overflows, outside, fits);

        let (minimum, maximum) = integer_limits(self.shape());

        let minimum = self.integer(self.ty, &minimum)?;
        let maximum = self.integer(self.ty, &maximum)?;

        match passed_limit(operator, self.signed()) {
            PassedLimit::Minimum => self.ret(outside, minimum),
            PassedLimit::Maximum => self.ret(outside, maximum),
            PassedLimit::BySign(sign) => {
                let boolean = self.boolean()?;
                let zero = self.integer(self.ty, &IntegerConstant::from_u64(0))?;

                let below = is_below(
                    sign,
                    (left.clone(), right.clone()),
                    (self.ty, boolean),
                    zero,
                    |operator, left, right, ty| self.binary(outside, operator, left, right, ty),
                )?;

                let to_minimum = self.block()?;
                let to_maximum = self.block()?;

                self.branch(outside, below, to_minimum, to_maximum);
                self.ret(to_minimum, minimum);
                self.ret(to_maximum, maximum);
            }
        }

        let value = self.binary(fits, operator, left, right, self.ty)?;

        self.ret(fits, value);

        Ok(())
    }

    fn branch(&mut self, block: MirBlockId, condition: MirOperand, holds: MirBlockId, fails: MirBlockId) {
        self.builder.set_terminator(
            block,
            self.source.clone(),
            MirTerminatorKind::Branch {
                condition,
                then_edge: MirEdge::new(holds, []),
                else_edge: MirEdge::new(fails, []),
            },
        );
    }

    /// The bit count of the operand type, and whether it is signed.
    const fn shape(&self) -> (u16, bool) {
        integer_shape(self.representation, self.pointer_width)
    }

    const fn signed(&self) -> bool {
        self.shape().1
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

/// Converts an integer to another integer type of any width, keeping its low bits.
pub(super) const fn truncate(operand: MirOperand) -> MirOperationKind {
    MirOperationKind::NumericConversion {
        kind: MirNumericConversionKind::Truncate,
        operand,
        contract: None,
    }
}
