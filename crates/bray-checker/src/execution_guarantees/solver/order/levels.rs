//! Everything that follows from comparisons and the ranges of operations.

use std::collections::BTreeSet;

use bray_bound_tree::BoundOperator;
use bray_symbols::{ConstantValueKind, RealConstantBits};
use hashbrown::HashMap;
use num_bigint::{BigInt, Sign};

use super::super::super::ExecutionConditionKind as K;
use super::super::range::{Range, operation_range};
use super::limits::{Comparison, Limit, Limits};
use super::terms::{Part, Term, Terms};

/// The ranges of operations by the ranges of their operands. The same ones come up at most points of a body.
pub(in crate::execution_guarantees::solver) type OperationRanges = HashMap<(BoundOperator, Vec<Range>), Option<Range>>;

impl Terms {
    /// Everything that follows from comparisons. Returns nothing when they contradict each other.
    pub(in crate::execution_guarantees::solver) fn limits<'a>(
        &self,
        facts: impl Iterator<Item = (&'a Comparison, bool)>,
        ranges: &mut OperationRanges,
    ) -> Option<Limits> {
        let mut known = Limits::new(self.sums.len());

        for (comparison, holds) in facts {
            if let Some((left, right, limit)) = comparison.fact(holds) {
                known.add(left, right, &limit);
            }
        }

        let mut numbers = Vec::new();

        for (id, sum) in self.sums.keys().iter().enumerate() {
            let [(part, _)] = sum.as_slice() else {
                continue;
            };

            if self.levels[id] > 0 {
                continue;
            }

            if let Some(range) = &self.ranges[*part] {
                known.add_range(id, range);
            }

            if let Part::Value(value) = &self.parts.keys()[*part] && let K::Literal(literal) = value.kind()
                && let number @ ConstantValueKind::Real(bits) = literal.kind()
                // NaN doesn't equal itself.
                && crate::constant::fold_binary(BoundOperator::Equal, number, number, 0) == Ok(ConstantValueKind::Boolean(true))
            {
                numbers.push((real_position(*bits), id));
            }
        }

        numbers.sort();

        // Chains relate the numbers that aren't next to each other.
        for [(lower, left), (higher, right)] in numbers.array_windows() {
            // The length says which type the numbers have.
            if lower.0 != higher.0 {
                continue;
            }

            let is_equal = lower == higher;

            known.add(*left, *right, &Limit { offset: BigInt::ZERO, inclusive: is_equal });

            if is_equal {
                known.add(*right, *left, &Limit::new(BigInt::ZERO));
            }
        }

        if !known.is_possible() {
            return None;
        }

        let highest = self.levels.iter().copied().max().unwrap_or(0);
        let mut operations = vec![Vec::new(); highest + 1];

        for (id, level) in self.levels.iter().enumerate() {
            operations[*level].push(id);
        }

        let mut shifts = Shifts::new(self, &mut known);

        for operations in &operations[1..] {
            let limits = shifts.apply(&mut known)?;

            let results = operations
                .iter()
                .filter_map(|id| Some((*id, self.range_of_parts(*id, limits, ranges)?)))
                .collect::<Vec<_>>();

            for (id, range) in results {
                known.add_range(id, &range);
            }
        }

        shifts.apply(&mut known)?;

        let mut limits = shifts.limits.unwrap_or(known);

        // A contradiction stays one on every higher level.
        limits.is_possible().then_some(limits)
    }

    fn range_of_parts(&self, id: usize, limits: &Limits, ranges: &mut OperationRanges) -> Option<Range> {
        let sum = &self.sums.keys()[id];

        if let [(part, factor)] = sum.as_slice()
            && *factor == BigInt::from(1)
            && let Part::Operation(operator, operands) = &self.parts.keys()[*part]
        {
            let operands = operands.iter().map(|operand| limits.range(operand)).collect::<Vec<_>>();

            return ranges
                .entry((*operator, operands))
                .or_insert_with_key(|(operator, operands)| operation_range(*operator, operands))
                .clone();
        }

        let mut range = Range {
            minimum: Some(BigInt::ZERO),
            maximum: Some(BigInt::ZERO),
        };

        for (part, factor) in sum {
            let mut part = limits.range(&Term { sum: self.single(*part), constant: BigInt::ZERO });

            if *factor < BigInt::ZERO {
                std::mem::swap(&mut part.minimum, &mut part.maximum);
            }

            range.minimum = range.minimum.zip(part.minimum).map(|(sum, value)| sum + value * factor);
            range.maximum = range.maximum.zip(part.maximum).map(|(sum, value)| sum + value * factor);
        }

        Some(range)
    }
}

/// Pairs of sums with the same difference.
struct ShiftGroup<'a> {
    pairs: &'a [(usize, usize)],
    /// The smallest limit of any pair so far, and of any pair with the opposite difference.
    least: [Option<Limit>; 2],
}

/// The limits of one level, where the same value is added to both sides of a comparison or subtracted from both.
struct Shifts<'a> {
    /// The known limits together with the shifted ones, when there are pairs that can be shifted.
    limits: Option<Limits>,
    groups: Vec<ShiftGroup<'a>>,
    /// The pairs that each sum is a part of, with their group.
    uses: HashMap<usize, Vec<(usize, usize, usize)>>,
    /// Whether nothing was shifted yet.
    is_new: bool,
}

impl<'a> Shifts<'a> {
    fn new(terms: &'a Terms, known: &mut Limits) -> Self {
        let mut groups = Vec::new();
        let mut uses = HashMap::<_, Vec<_>>::new();

        for (group, pairs) in terms.differences.shared().enumerate() {
            for (left, right) in pairs {
                for sum in [left, right] {
                    uses.entry(*sum).or_default().push((group, *left, *right));
                }
            }

            // Operations only get ranges, so the links between sums are the same on every level.
            let least = [false, true].map(|is_opposite| {
                pairs
                    .iter()
                    .filter_map(|pair| {
                        let (left, right) = directed(*pair, is_opposite);

                        known.linked(left, right).cloned()
                    })
                    .min()
            });

            groups.push(ShiftGroup { pairs, least });
        }

        Self {
            limits: (!groups.is_empty()).then(|| known.clone()),
            groups,
            uses,
            is_new: true,
        }
    }

    /// Adds what the known limits say on the next level. Returns the limits of that level.
    fn apply<'b>(&'b mut self, known: &'b mut Limits) -> Option<&'b Limits> {
        let changed = known.settle()?;

        let Some(limits) = &mut self.limits else {
            return Some(known);
        };

        let mut shifted = BTreeSet::new();

        for (end, sums) in changed.iter().enumerate() {
            for sum in sums {
                limits.tighten(end, *sum, known.end(end, *sum).expect("a range that got smaller has an end"));

                for (group, left, right) in self.uses.get(sum).into_iter().flatten() {
                    // A pair is limited through zero when both of its sums are.
                    let is_opposite = (*sum == *left) != (end == 0);

                    let (from, to) = directed((*left, *right), is_opposite);

                    let (Some(from), Some(to)) = (known.end(0, from), known.end(1, to)) else {
                        continue;
                    };

                    let limit = from.plus(to);
                    let least = &mut self.groups[*group].least[usize::from(is_opposite)];

                    if least.as_ref().is_none_or(|least| limit < *least) {
                        *least = Some(limit);
                        shifted.insert((*group, is_opposite));
                    }
                }
            }
        }

        if self.is_new {
            shifted.extend((0..self.groups.len()).flat_map(|group| [(group, false), (group, true)]));
            self.is_new = false;
        }

        for (group, is_opposite) in shifted {
            let ShiftGroup { pairs, least } = &self.groups[group];

            let Some(least) = &least[usize::from(is_opposite)] else {
                continue;
            };

            for pair in *pairs {
                let (left, right) = directed(*pair, is_opposite);

                limits.add(left, right, least);
            }
        }

        limits.settle()?;

        Some(limits)
    }
}

/// A pair of sums, or the pair with the opposite difference.
const fn directed((left, right): (usize, usize), is_opposite: bool) -> (usize, usize) {
    if is_opposite {
        (right, left)
    } else {
        (left, right)
    }
}

/// The length of a real number's encoding and its place in the order of these numbers. `0.0` and `-0.0` share one.
fn real_position(number: RealConstantBits) -> (usize, BigInt) {
    let mut bytes = number.to_be_bytes();
    let is_negative = bytes[0] >= 1 << 7;

    bytes[0] &= !(1 << 7);

    // Without the sign, the encoding of a larger number is a larger integer.
    (
        bytes.len(),
        BigInt::from_bytes_be(
            if is_negative {
                Sign::Minus
            } else {
                Sign::Plus
            },
            &bytes,
        ),
    )
}
