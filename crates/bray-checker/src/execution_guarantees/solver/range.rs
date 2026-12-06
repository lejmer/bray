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
        let low = other
            .minimum
            .as_ref()
            .is_none_or(|limit| self.minimum.as_ref().is_some_and(|value| value >= limit));

        low && other
            .maximum
            .as_ref()
            .is_none_or(|limit| self.maximum.as_ref().is_some_and(|value| value <= limit))
    }

    /// The only integer in the range.
    pub(crate) fn single(&self) -> Option<&BigInt> {
        self.minimum.as_ref().filter(|minimum| self.maximum.as_ref() == Some(*minimum))
    }
}

/// A missing end is above or below every integer.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum End {
    Lowest,
    Integer(BigInt),
    Highest,
}

impl End {
    fn sign(&self) -> i32 {
        match self {
            Self::Lowest => -1,
            Self::Integer(value) => i32::from(*value > BigInt::ZERO) - i32::from(*value < BigInt::ZERO),
            Self::Highest => 1,
        }
    }

    fn unlimited(sign: i32) -> Self {
        match sign {
            0 => Self::Integer(BigInt::ZERO),
            1.. => Self::Highest,
            _ => Self::Lowest,
        }
    }

    fn map(&self, apply: impl Fn(&BigInt) -> BigInt) -> Self {
        if let Self::Integer(value) = self {
            Self::Integer(apply(value))
        } else {
            self.clone()
        }
    }

    fn negate(&self) -> Self {
        if let Self::Integer(value) = self {
            Self::Integer(-value)
        } else {
            Self::unlimited(-self.sign())
        }
    }
}

/// Larger integers would need too much memory, so they count as missing ends.
fn largest_size() -> u64 {
    crate::ConstantEvaluationLimits::default().integer_bits().into()
}

/// The smallest range with every result of an operation on operands from these ranges.
pub(super) fn operation_range(operator: Operator, operands: &[Range]) -> Option<Range> {
    let ends = |range: &Range| {
        [
            range.minimum.clone().map_or(End::Lowest, End::Integer),
            range.maximum.clone().map_or(End::Highest, End::Integer),
        ]
    };

    let results = match operands {
        [operand] if operator == Operator::BitwiseNot => {
            ends(operand).map(|end| end.negate().map(|value| value - 1)).to_vec()
        }
        [left, right] => results(operator, &ends(left), &ends(right))?,
        _ => return None,
    };

    // A result that is too large is still larger than the largest size.
    let end = |end: End, missing: &End| match end {
        End::Integer(value) => Some(value),
        end if end == *missing => None,
        end => Some(BigInt::from(end.sign()) << largest_size()),
    };

    Some(Range {
        minimum: end(results.iter().min()?.clone(), &End::Lowest),
        maximum: end(results.into_iter().max()?, &End::Highest),
    })
}

/// Results that include the smallest and the largest one.
fn results(operator: Operator, left: &[End; 2], right: &[End; 2]) -> Option<Vec<End>> {
    let zero = End::Integer(BigInt::ZERO);

    Some(match operator {
        Operator::Multiply => corners(left, right, |left, right| match (left, right) {
            (End::Integer(left), End::Integer(right)) if left.bits() + right.bits() <= largest_size() + 1 => {
                End::Integer(left * right)
            }
            _ => End::unlimited(left.sign() * right.sign()),
        }),
        // The result changes its direction where the divisor changes its sign.
        Operator::Divide => corners(left, &divisors(right), |left, right| match (left, right) {
            (End::Integer(left), End::Integer(right)) => End::Integer(left / right),
            (End::Integer(_), _) => zero.clone(),
            _ => End::unlimited(left.sign() * right.sign()),
        }),
        Operator::Remainder => {
            let divisor = divisors(right).into_iter().map(|end| {
                if end.sign() < 0 {
                    end.negate()
                } else {
                    end
                }
            });

            let (smallest, largest) = (divisor.clone().min()?, divisor.max()?);

            let parts = [left.clone(), [left[1].negate(), left[0].negate()]];

            parts
                .into_iter()
                .enumerate()
                .filter(|(_, [_, high])| *high >= zero)
                .flat_map(|(negative, [low, high])| {
                    let ends = match (&low.max(zero.clone()), &high, &smallest) {
                        (End::Integer(low), End::Integer(high), End::Integer(divisor))
                            if smallest == largest && low / divisor == high / divisor =>
                        {
                            [End::Integer(low % divisor), End::Integer(high % divisor)]
                        }
                        _ => [zero.clone(), high.min(largest.map(|value| value - 1))],
                    };

                    ends.map(|end| {
                        if negative == 1 {
                            end.negate()
                        } else {
                            end
                        }
                    })
                })
                .collect()
        }
        Operator::ShiftLeft | Operator::ShiftRight | Operator::Exponentiate => {
            let first = match &right[0] {
                End::Integer(first) => first.max(&BigInt::ZERO).clone(),
                _ => BigInt::ZERO,
            };

            let last = match &right[1] {
                End::Integer(last) => last.clone(),
                _ => (&first).max(&largest_size().into()) + 2,
            };

            if last < first {
                return None;
            }

            match operator {
                Operator::ShiftLeft => corners(left, &[first, last], shift_left),
                Operator::ShiftRight => corners(left, &[first, last], |value, count| {
                    value.map(|value| {
                        // Nothing changes after the last bit is gone.
                        value >> u64::try_from(count).map_or(value.bits(), |count| count.min(value.bits()))
                    })
                }),
                _ => {
                    // A negative number changes its sign with each exponent. Its square is smallest at zero.
                    let exponents = [first.clone(), last.clone(), &first + 1, &last - 1]
                        .into_iter()
                        .filter(|exponent| (&first..=&last).contains(&exponent))
                        .collect::<Vec<_>>();

                    let middle = (left[0] < zero && left[1] > zero).then_some(zero);

                    corners(&left.iter().cloned().chain(middle).collect::<Vec<_>>(), &exponents, power)
                }
            }
        }
        Operator::BitwiseAnd | Operator::BitwiseOr | Operator::BitwiseXor => {
            // One more bit than the known ends have shows whether a result is unlimited.
            let size = left
                .iter()
                .chain(right)
                .map(|end| {
                    if let End::Integer(value) = end {
                        value.bits()
                    } else {
                        0
                    }
                })
                .max()
                .unwrap_or(0);

            let outside = BigInt::from(1) << size;

            let ends = [left, right].map(|ends| {
                ends.clone().map(|end| match end {
                    End::Lowest => &outside * -2,
                    End::Integer(value) => value,
                    End::Highest => &outside * 2 - 1,
                })
            });

            [false, true]
                .map(|largest| match bitwise_end(operator, ends.each_ref(), largest) {
                    end if end >= outside => End::Highest,
                    end if end < -&outside => End::Lowest,
                    end => End::Integer(end),
                })
                .to_vec()
        }
        _ => return None,
    })
}

fn corners<T>(left: &[End], right: &[T], apply: impl Fn(&End, &T) -> End) -> Vec<End> {
    left.iter()
        .flat_map(|left| right.iter().map(|right| apply(left, right)))
        .collect()
}

fn shift_left(value: &End, count: &BigInt) -> End {
    match (value, u64::try_from(count)) {
        (End::Integer(value), Ok(count)) if value.bits().saturating_add(count) <= largest_size() => {
            End::Integer(value << count)
        }
        _ => End::unlimited(value.sign()),
    }
}

fn power(base: &End, exponent: &BigInt) -> End {
    // The base's sign and the sizes of its powers only depend on whether the exponent is odd.
    let parity = u32::from(exponent.bit(0));
    let small = u32::try_from(exponent).ok();

    match (base, small) {
        (_, Some(0)) => End::Integer(BigInt::from(1)),
        (End::Integer(base), _) if base.bits() <= 1 => End::Integer(base.pow(2 - parity)),
        (End::Integer(base), Some(exponent)) if (base.bits() - 1) * u64::from(exponent) <= largest_size() => {
            End::Integer(base.pow(exponent))
        }
        _ => End::unlimited(base.sign().pow(2 - parity)),
    }
}

/// The divisors at which a result can be smallest or largest.
fn divisors([low, high]: &[End; 2]) -> Vec<End> {
    let one = BigInt::from(1);

    [
        low.clone(),
        End::Integer(-&one),
        End::Integer(one),
        high.clone(),
    ]
    .into_iter()
    .filter(|divisor| divisor.sign() != 0 && low <= divisor && divisor <= high)
    .collect()
}

/// Chooses the best bit of the result at each position, from the highest to the lowest.
fn bitwise_end(operator: Operator, ends: [&[BigInt; 2]; 2], largest: bool) -> BigInt {
    let width = ends.iter().flat_map(|ends| ends.iter()).map(BigInt::bits).max().unwrap_or(0) + 1;

    // For each operand, whether its bits so far are those of its lowest and its highest value.
    let mut states = std::collections::BTreeSet::from([[[true; 2]; 2]]);
    let mut result = BigInt::ZERO;

    for position in (0..width).rev() {
        let mut next = [
            std::collections::BTreeSet::new(),
            std::collections::BTreeSet::new(),
        ];

        for state in &states {
            for bits in [[false, false], [false, true], [true, false], [true, true]] {
                let mut state = *state;

                let possible = (0..2).all(|operand| {
                    (0..2).all(|end| {
                        let bit = ends[operand][end].bit(position);

                        // A set sign bit makes a number smaller.
                        let inside = bits[operand] == bit || (bits[operand] == (end == 0)) != (position == width - 1);
                        let possible = !state[operand][end] || inside;

                        state[operand][end] &= bits[operand] == bit;

                        possible
                    })
                });

                let bit = match operator {
                    Operator::BitwiseAnd => bits[0] && bits[1],
                    Operator::BitwiseOr => bits[0] || bits[1],
                    _ => bits[0] != bits[1],
                };

                if possible {
                    next[usize::from(bit)].insert(state);
                }
            }
        }

        let mut bit = largest != (position == width - 1);

        if next[usize::from(bit)].is_empty() {
            bit = !bit;
        }

        states = std::mem::take(&mut next[usize::from(bit)]);

        if bit {
            let value = BigInt::from(1) << position;

            if position == width - 1 {
                result -= value;
            } else {
                result += value;
            }
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundOperator as Operator;
    use num_bigint::BigInt;

    use super::{Range, operation_range};

    fn range(minimum: impl Into<Option<i64>>, maximum: impl Into<Option<i64>>) -> Range {
        Range {
            minimum: minimum.into().map(BigInt::from),
            maximum: maximum.into().map(BigInt::from),
        }
    }

    /// Every result of the operation on integers from the two ranges.
    fn results(operator: Operator, left: [i64; 2], right: [i64; 2]) -> Vec<i64> {
        (left[0]..=left[1])
            .flat_map(|left| {
                (right[0]..=right[1]).filter_map(move |right| {
                    Some(match operator {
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
                    })
                })
            })
            .collect()
    }

    #[test]
    fn ranges_contain_every_result_and_nothing_more() {
        for operator in [
            Operator::Multiply,
            Operator::Divide,
            Operator::Remainder,
            Operator::ShiftLeft,
            Operator::ShiftRight,
            Operator::Exponentiate,
            Operator::BitwiseAnd,
            Operator::BitwiseOr,
            Operator::BitwiseXor,
        ] {
            let counts = matches!(operator, Operator::ShiftLeft | Operator::ShiftRight | Operator::Exponentiate);

            let first = if counts {
                0
            } else {
                -5
            };

            for left in (-5..=5).flat_map(|low| (low..=5).map(move |high| [low, high])) {
                for right in (first..=5).flat_map(|low| (low..=5).map(move |high| [low, high])) {
                    let results = results(operator, left, right);
                    let actual = operation_range(operator, &[range(left[0], left[1]), range(right[0], right[1])]);

                    let Some((low, high)) = results.iter().min().zip(results.iter().max()) else {
                        assert_eq!(actual, None, "{operator:?} {left:?} {right:?}");

                        continue;
                    };

                    let actual = actual.expect("small ranges have results");
                    let exact = range(*low, *high);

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
    fn missing_ends_only_leave_the_ends_open_that_depend_on_them() {
        // No result of known ends is as large as the results of the number that a missing end stands for.
        let (far, limit) = (1_i64 << 12, 1_i64 << 8);

        for operator in [
            Operator::Multiply,
            Operator::Divide,
            Operator::Remainder,
            Operator::ShiftRight,
            Operator::BitwiseAnd,
            Operator::BitwiseOr,
            Operator::BitwiseXor,
        ] {
            for end in -4..=4 {
                for known in (-4..=4).flat_map(|low| (low..=4).map(move |high| [low, high])) {
                    for (open, open_range) in [
                        ([end, far], range(end, None)),
                        ([-far, end], range(None, end)),
                    ] {
                        let known_range = range(known[0], known[1]);

                        for (left, right, ranges) in [
                            (open, known, [open_range.clone(), known_range.clone()]),
                            (known, open, [known_range, open_range]),
                        ] {
                            if operator == Operator::ShiftRight && (right == open || right[0] < 0) {
                                continue;
                            }

                            let results = results(operator, left, right);

                            let exact = results.iter().min().zip(results.iter().max()).map(|(low, high)| {
                                range((*low > -limit).then_some(*low), (*high < limit).then_some(*high))
                            });

                            let actual = operation_range(operator, &ranges);

                            if operator == Operator::Remainder && right == open {
                                assert!(
                                    exact.zip(actual).is_some_and(|(exact, actual)| exact.fits(&actual)),
                                    "{left:?} {right:?}"
                                );
                            } else {
                                assert_eq!(actual, exact, "{operator:?} {left:?} {right:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn large_counts_only_leave_the_ends_open_that_they_reach() {
        let counts = [Range::new(BigInt::ZERO, u64::MAX.into()), range(None, None)];

        for (operator, base, expected) in [
            (Operator::ShiftLeft, range(1, 5), range(1, None)),
            (Operator::ShiftLeft, range(-5, -1), range(None, -1)),
            (Operator::ShiftLeft, range(0, 0), range(0, 0)),
            (Operator::ShiftRight, range(-5, 5), range(-5, 5)),
            (Operator::Exponentiate, range(2, 3), range(1, None)),
            (Operator::Exponentiate, range(-3, -2), range(None, None)),
            (Operator::Exponentiate, range(-1, 1), range(-1, 1)),
        ] {
            for counts in &counts {
                assert_eq!(
                    operation_range(operator, &[base.clone(), counts.clone()]),
                    Some(expected.clone())
                );
            }
        }

        let largest = Range::new(u64::MAX.into(), u64::MAX.into());
        let result = operation_range(Operator::ShiftLeft, &[range(1, 1), largest]).expect("each count has a result");

        assert!(result.minimum > Some(BigInt::from(1)) && result.maximum.is_none());
    }

    #[test]
    fn results_at_the_largest_size_stay_inside_their_range() {
        let power = |exponent: u64| BigInt::from(1) << exponent;
        let single = |value: &BigInt| Range::new(value.clone(), value.clone());
        let half = super::largest_size() / 2;

        for (left, right) in [(half, half - 1), (half, half), (half + 1, half)] {
            let product = power(left + right);

            let range = operation_range(Operator::Multiply, &[single(&power(left)), single(&power(right))])
                .expect("a product has a range");

            assert!(single(&product).fits(&range), "2^{left} * 2^{right}");
        }
    }
}
