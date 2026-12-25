//! What an integer operator does where its exact result is outside the operand type.

use bray_compiler_known::IntegerRepresentation;
use bray_ir::{MirBinaryOperator, MirOperand};
use bray_symbols::{IntegerConstant, IntegerSign, TypeId};

/// The bit count of an integer type, and whether it is signed.
pub(crate) const fn integer_shape(representation: IntegerRepresentation, pointer_width: u16) -> (u16, bool) {
    match representation {
        IntegerRepresentation::Signed(bits) => (bits, true),
        IntegerRepresentation::Unsigned(bits) => (bits, false),
        IntegerRepresentation::TargetSigned => (pointer_width, true),
        IntegerRepresentation::TargetUnsigned => (pointer_width, false),
    }
}

/// Returns the minimum and the maximum of an integer type.
pub(crate) fn integer_limits((bits, signed): (u16, bool)) -> (IntegerConstant, IntegerConstant) {
    let maximum = u128::MAX >> (128 - (bits - u16::from(signed)));

    let minimum = if signed {
        IntegerConstant::new(IntegerSign::Negative, (1_u128 << (bits - 1)).to_be_bytes())
    } else {
        IntegerConstant::from_u64(0)
    };

    (minimum, IntegerConstant::new(IntegerSign::NonNegative, maximum.to_be_bytes()))
}

/// The limit that an exact result passes where it is outside the operand type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PassedLimit {
    Minimum,
    Maximum,
    /// The minimum where a value is negative, and the maximum elsewhere. Without an operator, the value is the left
    /// operand. Otherwise the operator gives it from both operands.
    BySign(Option<MirBinaryOperator>),
}

/// Returns which limit the exact result of `operator` passes when it is outside the operand type.
pub(crate) fn passed_limit(operator: MirBinaryOperator, signed: bool) -> PassedLimit {
    match (operator, signed) {
        (MirBinaryOperator::Subtract, false) => PassedLimit::Minimum,
        (MirBinaryOperator::Add | MirBinaryOperator::Multiply, false) => PassedLimit::Maximum,
        // A signed sum only overflows when both operands have the same sign, and a difference when they don't.
        (MirBinaryOperator::Add | MirBinaryOperator::Subtract, true) => PassedLimit::BySign(None),
        // The exclusive disjunction is negative exactly when the signs of the factors differ.
        (MirBinaryOperator::Multiply, true) => PassedLimit::BySign(Some(MirBinaryOperator::BitwiseXor)),
        _ => panic!("{operator:?} has no overflow test"),
    }
}

/// Returns whether an exact result that is outside the operand type is below the minimum, for a limit that depends on a
/// sign. `binary` applies an operator to operands of the operand type `ty`, and `zero` is its zero.
pub(crate) fn is_below<E>(
    sign: Option<MirBinaryOperator>,
    (left, right): (MirOperand, MirOperand),
    (ty, boolean): (TypeId, TypeId),
    zero: MirOperand,
    mut binary: impl FnMut(MirBinaryOperator, MirOperand, MirOperand, TypeId) -> Result<MirOperand, E>,
) -> Result<MirOperand, E> {
    let signed = match sign {
        Some(operator) => binary(operator, left, right, ty)?,
        None => left,
    };

    binary(MirBinaryOperator::LessThan, signed, zero, boolean)
}
