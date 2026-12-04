use bray_bound_tree::BoundOperator as Operator;
use num_bigint::BigInt;

/// The smallest and the largest integer that a value can be. A missing end is unlimited.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Range {
    pub(crate) minimum: Option<BigInt>,
    pub(crate) maximum: Option<BigInt>,
}

impl Range {
    pub(crate) fn new(minimum: BigInt, maximum: BigInt) -> Self {
        Self { minimum: Some(minimum), maximum: Some(maximum) }
    }

    /// Whether every integer of this range is in the other one.
    pub(crate) fn fits(&self, other: &Self) -> bool {
        let low = other.minimum.as_ref().is_none_or(|limit| self.minimum.as_ref().is_some_and(|value| value >= limit));

        low && other.maximum.as_ref().is_none_or(|limit| self.maximum.as_ref().is_some_and(|value| value <= limit))
    }

    /// The only integer in the range.
    pub(crate) fn single(&self) -> Option<&BigInt> {
        self.minimum.as_ref().filter(|minimum| self.maximum.as_ref() == Some(*minimum))
    }
}

/// The smallest range with every result of an operation on operands from these ranges.
pub(super) fn operation_range(operator: Operator, operands: &[Range]) -> Option<Range> {
    let ends = |range: &Range| Some([range.minimum.clone()?, range.maximum.clone()?]);

    let results = match operands {
        [operand] if operator == Operator::BitwiseNot => ends(operand)?.map(|end| -end - 1).to_vec(),
        [left, right] => results(operator, &ends(left)?, &ends(right)?)?,
        _ => return None,
    };

    let (minimum, maximum) = (results.iter().min()?.clone(), results.into_iter().max()?);

    let limit = u64::from(crate::ConstantEvaluationLimits::default().integer_bits());

    (minimum.bits().max(maximum.bits()) <= limit).then(|| Range::new(minimum, maximum))
}

/// Results that include the smallest and the largest one.
fn results(operator: Operator, left: &[BigInt; 2], right: &[BigInt; 2]) -> Option<Vec<BigInt>> {
    let zero = BigInt::ZERO;

    let corners = |right: &[BigInt], apply: &dyn Fn(&BigInt, &BigInt) -> BigInt| {
        left.iter().flat_map(|left| right.iter().map(move |right| apply(left, right))).collect::<Vec<_>>()
    };

    Some(match operator {
        Operator::Multiply => corners(right, &|left, right| left * right),
        // The result changes its direction where the divisor changes its sign.
        Operator::Divide => corners(&divisors(right), &|left, right| left / right),
        Operator::Remainder => {
            let divisor = divisors(right).into_iter().map(|divisor| BigInt::from(divisor.into_parts().1));

            let (smallest, largest) = (divisor.clone().min()?, divisor.max()?);

            let parts = [[(&left[0]).max(&zero).clone(), left[1].clone()], [(-&left[1]).max(zero.clone()), -&left[0]]];

            parts.into_iter().enumerate().filter(|(_, [low, high])| low <= high).flat_map(|(negative, [low, high])| {
                let ends = if smallest == largest && &low / &smallest == &high / &smallest {
                    [low % &smallest, high % &smallest]
                } else {
                    [BigInt::ZERO, high.min(&largest - 1)]
                };

                ends.map(|end| if negative == 1 { -end } else { end })
            }).collect()
        }
        Operator::ShiftLeft | Operator::ShiftRight | Operator::Exponentiate => {
            let counts = [u32::try_from(&right[0]).ok()?, u32::try_from(&right[1]).ok()?];
            let bits = left.iter().map(BigInt::bits).max()?;

            let size = match operator {
                Operator::ShiftLeft => bits + u64::from(counts[1]),
                Operator::Exponentiate => bits * u64::from(counts[1]),
                _ => bits,
            };

            if size > u64::from(crate::ConstantEvaluationLimits::default().integer_bits()) { return None; }

            match operator {
                Operator::ShiftLeft => left.iter().flat_map(|left| counts.map(|count| left << count)).collect(),
                Operator::ShiftRight => left.iter().flat_map(|left| counts.map(|count| left >> count)).collect(),
                _ => {
                    // A negative number changes its sign with each exponent. Its square is smallest at zero.
                    let exponents = [counts[0], counts[1], counts[0] + 1, counts[1].saturating_sub(1)].into_iter()
                        .filter(|exponent| (counts[0]..=counts[1]).contains(exponent)).collect::<Vec<_>>();

                    let middle = (left[0] < zero && left[1] > zero).then_some(zero);

                    left.iter().chain(&middle)
                        .flat_map(|base| exponents.iter().map(move |exponent| base.pow(*exponent))).collect()
                }
            }
        }
        Operator::BitwiseAnd | Operator::BitwiseOr | Operator::BitwiseXor => {
            let ends = [left, right];

            vec![bitwise_end(operator, ends, false), bitwise_end(operator, ends, true)]
        }
        _ => return None,
    })
}

/// The divisors at which a result can be smallest or largest.
fn divisors([low, high]: &[BigInt; 2]) -> Vec<BigInt> {
    [low.clone(), BigInt::from(-1), BigInt::from(1), high.clone()].into_iter()
        .filter(|divisor| *divisor != BigInt::ZERO && low <= divisor && divisor <= high).collect()
}

/// Chooses the best bit of the result at each position, from the highest to the lowest.
fn bitwise_end(operator: Operator, ends: [&[BigInt; 2]; 2], largest: bool) -> BigInt {
    let width = ends.iter().flat_map(|ends| ends.iter()).map(BigInt::bits).max().unwrap_or(0) + 1;

    // For each operand, whether its bits so far are those of its lowest and its highest value.
    let mut states = std::collections::BTreeSet::from([[[true; 2]; 2]]);
    let mut result = BigInt::ZERO;

    for position in (0..width).rev() {
        let mut next = [std::collections::BTreeSet::new(), std::collections::BTreeSet::new()];

        for state in &states {
            for bits in [[false, false], [false, true], [true, false], [true, true]] {
                let mut state = *state;

                let possible = (0..2).all(|operand| (0..2).all(|end| {
                    let bit = ends[operand][end].bit(position);

                    // A set sign bit makes a number smaller.
                    let inside = bits[operand] == bit || (bits[operand] == (end == 0)) != (position == width - 1);
                    let possible = !state[operand][end] || inside;

                    state[operand][end] &= bits[operand] == bit;

                    possible
                }));

                let bit = match operator {
                    Operator::BitwiseAnd => bits[0] && bits[1],
                    Operator::BitwiseOr => bits[0] || bits[1],
                    _ => bits[0] != bits[1],
                };

                if possible { next[usize::from(bit)].insert(state); }
            }
        }

        let mut bit = largest != (position == width - 1);

        if next[usize::from(bit)].is_empty() { bit = !bit; }

        states = std::mem::take(&mut next[usize::from(bit)]);

        if bit {
            let value = BigInt::from(1) << position;

            if position == width - 1 { result -= value; } else { result += value; }
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundOperator as Operator;
    use num_bigint::BigInt;

    use super::{Range, operation_range};

    /// Every result of the operation on integers from the two ranges.
    fn results(operator: Operator, left: [i64; 2], right: [i64; 2]) -> Vec<i64> {
        (left[0]..=left[1]).flat_map(|left| (right[0]..=right[1]).filter_map(move |right| Some(match operator {
            Operator::Multiply => left * right,
            Operator::Divide => left.checked_div(right)?,
            Operator::Remainder => left.checked_rem(right)?,
            Operator::ShiftLeft => left * 2_i64.pow(u32::try_from(right).ok()?),
            Operator::ShiftRight => left >> right,
            Operator::Exponentiate => left.pow(u32::try_from(right).ok()?),
            Operator::BitwiseAnd => left & right,
            Operator::BitwiseOr => left | right,
            Operator::BitwiseXor => left ^ right,
            _ => unreachable!("the test lists the operators"),
        }))).collect()
    }

    #[test]
    fn ranges_contain_every_result_and_nothing_more() {
        let range = |[low, high]: [i64; 2]| Range::new(BigInt::from(low), BigInt::from(high));

        for operator in [Operator::Multiply, Operator::Divide, Operator::Remainder, Operator::ShiftLeft,
            Operator::ShiftRight, Operator::Exponentiate, Operator::BitwiseAnd, Operator::BitwiseOr, Operator::BitwiseXor]
        {
            let counts = matches!(operator, Operator::ShiftLeft | Operator::ShiftRight | Operator::Exponentiate);
            let first = if counts { 0 } else { -5 };

            for left in (-5..=5).flat_map(|low| (low..=5).map(move |high| [low, high])) {
                for right in (first..=5).flat_map(|low| (low..=5).map(move |high| [low, high])) {
                    let results = results(operator, left, right);
                    let actual = operation_range(operator, &[range(left), range(right)]);

                    let Some((low, high)) = results.iter().min().zip(results.iter().max()) else {
                        assert_eq!(actual, None, "{operator:?} {left:?} {right:?}");

                        continue;
                    };

                    let actual = actual.expect("small ranges have results");
                    let exact = range([*low, *high]);

                    // The exact range of a remainder depends on the factors of every possible dividend.
                    if operator == Operator::Remainder && right[0] != right[1] {
                        assert!(exact.fits(&actual), "{operator:?} {left:?} {right:?}: {actual:?}");
                    } else {
                        assert_eq!(actual, exact, "{operator:?} {left:?} {right:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn results_that_are_too_large_have_no_range() {
        let limit = BigInt::from(crate::ConstantEvaluationLimits::default().integer_bits());
        let single = |value: i32| Range::new(BigInt::from(value), BigInt::from(value));

        for operator in [Operator::ShiftLeft, Operator::Exponentiate] {
            assert_eq!(operation_range(operator, &[single(2), Range::new(BigInt::ZERO, limit.clone())]), None);
        }

        assert_eq!(operation_range(Operator::ShiftRight, &[single(2), Range::new(BigInt::ZERO, limit)]),
            Some(Range::new(BigInt::ZERO, BigInt::from(2))));
    }
}
