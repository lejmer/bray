use std::num::NonZeroU16;

use bray_bound_tree::BoundOperator;
use bray_compiler_known::{ImplementationHook, IntegerRepresentation, RepresentationRole};
use bray_symbols::{ConstantValueKind, IntegerConstant};
use num_bigint::BigInt;

use super::integer::{fits_integer_representation, from_big_integer, to_big_integer};
use super::operation::{ConstantOperationError, fold_binary, fold_unary};

/// Evaluates a typed machine integer unary operation. Invalid typed inputs are compiler bugs.
pub fn fold_machine_integer_unary(
    operator: BoundOperator,
    operand: &IntegerConstant,
    role: RepresentationRole,
    target_width: NonZeroU16,
) -> ConstantValueKind {
    let representation = role
        .integer_representation()
        .expect("machine integer fold requires an integer role");

    assert!(fits_integer_representation(operand, representation, || { target_width }));

    assert!(matches!(operator, BoundOperator::Subtract | BoundOperator::BitwiseNot));

    let value = fold_unary(operator, &ConstantValueKind::Integer(operand.clone()), Some(role), target_width)
        .expect("validated machine integer unary operation must evaluate");

    normalize_integer(value, representation, target_width)
}

/// Evaluates a typed machine integer binary operation using the checker's exact arithmetic.
/// `None` preserves undefined or trapping runtime operations such as division by zero.
pub fn fold_machine_integer_binary(
    operator: BoundOperator,
    left: &IntegerConstant,
    right: &IntegerConstant,
    representation: IntegerRepresentation,
    target_width: NonZeroU16,
) -> Option<ConstantValueKind> {
    assert!(fits_integer_representation(left, representation, || { target_width }));

    if !matches!(
        operator,
        BoundOperator::ShiftLeft | BoundOperator::ShiftRight | BoundOperator::Exponentiate
    ) {
        assert!(fits_integer_representation(right, representation, || { target_width }));
    }

    let width = width(representation, target_width);

    if matches!(operator, BoundOperator::Divide | BoundOperator::Remainder)
        && matches!(
            representation,
            IntegerRepresentation::Signed(_) | IntegerRepresentation::TargetSigned
        )
        && to_big_integer(left) == -(BigInt::from(1_u8) << usize::from(width - 1))
        && to_big_integer(right) == BigInt::from(-1)
    {
        return None;
    }

    if matches!(operator, BoundOperator::ShiftLeft | BoundOperator::ShiftRight) {
        let count = to_big_integer(right);

        if count < BigInt::from(0_u8) || count >= BigInt::from(width) {
            return None;
        }
    }

    if operator == BoundOperator::Exponentiate {
        let exponent = to_big_integer(right);

        if exponent < BigInt::from(0_u8) {
            return None;
        }

        let modulus = BigInt::from(1_u8) << usize::from(width);
        let value = to_big_integer(left).modpow(&exponent, &modulus);

        return Some(normalize_integer(
            ConstantValueKind::Integer(from_big_integer(value)),
            representation,
            target_width,
        ));
    }

    let maximum_bits = u32::from(width) * 2 + 1;

    let result = match fold_binary(
        operator,
        &ConstantValueKind::Integer(left.clone()),
        &ConstantValueKind::Integer(right.clone()),
        maximum_bits,
    ) {
        Ok(result) => result,
        Err(ConstantOperationError::DivisionByZero) => return None,
        Err(ConstantOperationError::ResourceLimitExceeded { .. }) => return None,
        Err(error) => panic!("validated machine integer binary operation failed: {error:?}"),
    };

    Some(normalize_integer(result, representation, target_width))
}

/// Applies the backend's integer cast to an already typed integer constant.
pub fn fold_machine_integer_truncate(
    operand: &IntegerConstant,
    source: IntegerRepresentation,
    target: IntegerRepresentation,
    target_width: NonZeroU16,
) -> ConstantValueKind {
    assert!(fits_integer_representation(operand, source, || { target_width }));

    normalize_integer(ConstantValueKind::Integer(operand.clone()), target, target_width)
}

/// Counts, rotates or reverses the two's complement bits of typed machine integers.
pub(super) fn fold_machine_integer_bits(
    hook: ImplementationHook,
    operands: &[IntegerConstant],
    representation: IntegerRepresentation,
    target_width: NonZeroU16,
) -> ConstantValueKind {
    use ImplementationHook as Hook;

    let width = u32::from(width(representation, target_width));

    let modulus = BigInt::from(1_u8) << width;

    let bits = |operand: &IntegerConstant| {
        assert!(fits_integer_representation(operand, representation, || { target_width }));

        u128::try_from(((to_big_integer(operand) % &modulus) + &modulus) % &modulus)
            .expect("an integer type has at most 128 bits")
    };

    // The bits above the width leave the result when it takes its type.
    let rotated_left = |value: u128, count: u32| match count {
        0 => value,
        count => value << count | value >> (width - count),
    };

    let result = match (hook, operands) {
        (Hook::IntegerCountOnes, [value]) => u128::from(bits(value).count_ones()),
        (Hook::IntegerCountLeadingZeros, [value]) => u128::from(bits(value).leading_zeros() - (u128::BITS - width)),
        (Hook::IntegerCountTrailingZeros, [value]) => u128::from(bits(value).trailing_zeros().min(width)),
        (Hook::IntegerReverseBytes, [value]) => bits(value).swap_bytes() >> (u128::BITS - width),
        (Hook::IntegerRotateLeft | Hook::IntegerRotateRight, [value, count]) => {
            let count = u32::try_from(bits(count) % u128::from(width)).expect("a count below the width fits 32 bits");

            if hook == Hook::IntegerRotateLeft {
                rotated_left(bits(value), count)
            } else {
                rotated_left(bits(value), (width - count) % width)
            }
        }
        _ => panic!(
            "{hook:?} doesn't count, rotate or reverse the bits of {} integers",
            operands.len()
        ),
    };

    normalize_integer(
        ConstantValueKind::Integer(from_big_integer(BigInt::from(result))),
        representation,
        target_width,
    )
}

fn normalize_integer(
    value: ConstantValueKind,
    representation: IntegerRepresentation,
    target_width: NonZeroU16,
) -> ConstantValueKind {
    let ConstantValueKind::Integer(value) = value else {
        return value;
    };

    let width = width(representation, target_width);
    let modulus = BigInt::from(1_u8) << usize::from(width);
    let mut reduced = to_big_integer(&value) % &modulus;

    if reduced < BigInt::from(0_u8) {
        reduced += &modulus;
    }

    if matches!(
        representation,
        IntegerRepresentation::Signed(_) | IntegerRepresentation::TargetSigned
    ) && reduced >= (&modulus >> 1)
    {
        reduced -= modulus;
    }

    ConstantValueKind::Integer(from_big_integer(reduced))
}

fn width(representation: IntegerRepresentation, target_width: NonZeroU16) -> u16 {
    match representation {
        IntegerRepresentation::Signed(width) | IntegerRepresentation::Unsigned(width) => width,
        IntegerRepresentation::TargetSigned | IntegerRepresentation::TargetUnsigned => target_width.get(),
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use bray_bound_tree::BoundOperator;
    use bray_compiler_known::{ImplementationHook, IntegerRepresentation, RepresentationRole};
    use bray_symbols::{ConstantValueKind, IntegerConstant, IntegerSign};

    use super::{
        fold_machine_integer_binary, fold_machine_integer_bits, fold_machine_integer_truncate,
        fold_machine_integer_unary,
    };

    fn integer(sign: IntegerSign, bytes: impl IntoIterator<Item = u8>) -> IntegerConstant {
        IntegerConstant::new(sign, bytes)
    }

    #[test]
    fn integer_boundaries_follow_selected_width_and_signedness() {
        let width = NonZeroU16::new(64).expect("target width is nonzero");
        let positive = IntegerSign::NonNegative;
        let negative = IntegerSign::Negative;
        let zero = integer(positive, []);
        let one = integer(positive, [1]);
        let seven = integer(positive, [7]);
        let eight = integer(positive, [8]);
        let maximum_signed = integer(positive, [0x7f]);
        let minimum_signed = integer(negative, [0x80]);
        let maximum_unsigned = integer(positive, [0xff]);
        let negative_one = integer(negative, [1]);
        let signed = IntegerRepresentation::Signed(8);
        let unsigned = IntegerRepresentation::Unsigned(8);

        let cases = [
            (
                BoundOperator::Add,
                &maximum_signed,
                &one,
                signed,
                Some(ConstantValueKind::Integer(minimum_signed.clone())),
            ),
            (
                BoundOperator::Add,
                &maximum_unsigned,
                &one,
                unsigned,
                Some(ConstantValueKind::Integer(zero.clone())),
            ),
            (
                BoundOperator::Multiply,
                &maximum_unsigned,
                &maximum_unsigned,
                unsigned,
                Some(ConstantValueKind::Integer(one.clone())),
            ),
            (BoundOperator::Divide, &one, &zero, signed, None),
            (BoundOperator::Divide, &minimum_signed, &negative_one, signed, None),
            (BoundOperator::Remainder, &minimum_signed, &negative_one, signed, None),
            (BoundOperator::Remainder, &one, &zero, unsigned, None),
            (BoundOperator::ShiftLeft, &one, &eight, unsigned, None),
            (
                BoundOperator::ShiftRight,
                &minimum_signed,
                &seven,
                signed,
                Some(ConstantValueKind::Integer(negative_one.clone())),
            ),
            (
                BoundOperator::Less,
                &minimum_signed,
                &one,
                signed,
                Some(ConstantValueKind::Boolean(true)),
            ),
            (
                BoundOperator::Greater,
                &maximum_unsigned,
                &one,
                unsigned,
                Some(ConstantValueKind::Boolean(true)),
            ),
        ];

        for (operator, left, right, representation, expected) in cases {
            assert_eq!(
                fold_machine_integer_binary(operator, left, right, representation, width),
                expected
            );
        }
    }

    #[test]
    fn bit_operations_use_the_selected_width_and_signedness() {
        use ImplementationHook as Hook;

        let positive = |value| IntegerConstant::from_u64(value);
        let negative = |value| IntegerConstant::from_u64(value).negated();
        let target_width = NonZeroU16::new(64).expect("target width is nonzero");
        let signed = IntegerRepresentation::Signed(8);
        let unsigned = IntegerRepresentation::Unsigned(16);
        let machine = IntegerRepresentation::TargetUnsigned;

        for (hook, operands, representation, expected) in [
            (Hook::IntegerCountOnes, vec![negative(1)], signed, positive(8)),
            (Hook::IntegerCountLeadingZeros, vec![positive(1)], signed, positive(7)),
            (Hook::IntegerCountLeadingZeros, vec![positive(0)], unsigned, positive(16)),
            (Hook::IntegerCountTrailingZeros, vec![negative(128)], signed, positive(7)),
            (Hook::IntegerCountTrailingZeros, vec![positive(0)], machine, positive(64)),
            (Hook::IntegerRotateLeft, vec![positive(1), positive(7)], signed, negative(128)),
            (Hook::IntegerRotateLeft, vec![positive(1), negative(1)], signed, negative(128)),
            (Hook::IntegerRotateLeft, vec![positive(5), positive(16)], unsigned, positive(5)),
            (
                Hook::IntegerRotateRight,
                vec![positive(1), positive(1)],
                unsigned,
                positive(0x8000),
            ),
            (Hook::IntegerReverseBytes, vec![positive(0x1234)], unsigned, positive(0x3412)),
        ] {
            assert_eq!(
                fold_machine_integer_bits(hook, &operands, representation, target_width),
                ConstantValueKind::Integer(expected),
                "{hook:?} of {operands:?}"
            );
        }
    }

    #[test]
    fn machine_power_keeps_fixed_width_for_large_typed_exponents() {
        let one = IntegerConstant::from_u64(1);
        let two = IntegerConstant::from_u64(2);
        let maximum = IntegerConstant::from_u64(255);
        let width = NonZeroU16::new(64).expect("target width is nonzero");

        assert_eq!(
            fold_machine_integer_binary(
                BoundOperator::Exponentiate,
                &two,
                &maximum,
                bray_compiler_known::IntegerRepresentation::Unsigned(8),
                width
            ),
            Some(ConstantValueKind::Integer(IntegerConstant::from_u64(0)))
        );

        assert_eq!(
            fold_machine_integer_binary(
                BoundOperator::Exponentiate,
                &maximum,
                &maximum,
                bray_compiler_known::IntegerRepresentation::Unsigned(8),
                width
            ),
            Some(ConstantValueKind::Integer(maximum))
        );

        assert_eq!(
            fold_machine_integer_binary(
                BoundOperator::Exponentiate,
                &one,
                &two,
                bray_compiler_known::IntegerRepresentation::Unsigned(8),
                width
            ),
            Some(ConstantValueKind::Integer(one))
        );
    }

    #[test]
    fn unary_and_truncation_preserve_target_bits() {
        let width = NonZeroU16::new(64).expect("target width is nonzero");
        let positive = IntegerSign::NonNegative;
        let negative = IntegerSign::Negative;
        let zero = integer(positive, []);
        let signed_minimum = integer(negative, [0x80]);
        let unsigned_maximum = integer(positive, [0xff]);
        let wider = integer(positive, [0x12, 0x34]);

        assert_eq!(
            fold_machine_integer_unary(BoundOperator::Subtract, &signed_minimum, RepresentationRole::ScalarI8, width),
            ConstantValueKind::Integer(signed_minimum),
        );

        assert_eq!(
            fold_machine_integer_unary(BoundOperator::BitwiseNot, &zero, RepresentationRole::ScalarU8, width),
            ConstantValueKind::Integer(unsigned_maximum.clone()),
        );

        assert_eq!(
            fold_machine_integer_truncate(
                &wider,
                IntegerRepresentation::Unsigned(16),
                IntegerRepresentation::Unsigned(8),
                width
            ),
            ConstantValueKind::Integer(integer(positive, [0x34])),
        );

        assert_eq!(
            fold_machine_integer_truncate(
                &unsigned_maximum,
                IntegerRepresentation::Unsigned(8),
                IntegerRepresentation::Signed(8),
                width
            ),
            ConstantValueKind::Integer(integer(negative, [1])),
        );
    }
}
