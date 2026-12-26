use hashbrown::HashTable;
use num_bigint::{BigInt, Sign};

use super::super::interned::Interned;
use super::terms::Sum;

/// Pairs of sums with the same difference. A limit for one pair is a limit for all of them. The newest sums can be
/// removed again.
#[derive(Default)]
pub(super) struct Differences {
    /// A number for each sum. The numbers of two sums differ by what their difference says, so pairs with the same
    /// difference are found without calculating it.
    numbers: Vec<u128>,
    table: HashTable<usize>,
    groups: Vec<Group>,
    /// The group that each pair joined.
    joined: Vec<usize>,
    /// How many pairs there were when each sum was added.
    marks: Vec<usize>,
}

struct Group {
    number: u128,
    pairs: Vec<(usize, usize)>,
}

impl Differences {
    /// The group that each pair joined, in order.
    pub(super) fn joined(&self) -> &[usize] {
        &self.joined
    }

    pub(super) fn pairs(&self, group: usize) -> &[(usize, usize)] {
        &self.groups[group].pairs
    }

    /// Adds the last sum with its pairs. Two single values have a difference of their own, so they only matter next to a
    /// pair with a longer sum.
    pub(super) fn add_last(&mut self, sums: &Interned<Sum>) {
        let last = sums.len() - 1;

        self.marks.push(self.joined.len());
        self.numbers.push(number(&sums.keys()[last]));

        let is_single = is_value(&sums.keys()[last]);

        for other in 0..last {
            if !is_single || !is_value(&sums.keys()[other]) {
                self.add_pair(sums, last, other);
            }
        }
    }

    pub(super) fn truncate(&mut self, sums: usize) {
        let Some(joined) = self.marks.get(sums).copied() else {
            return;
        };

        for group in self.joined.drain(joined..).rev() {
            let pairs = &mut self.groups[group].pairs;

            pairs.pop();

            if pairs.is_empty() {
                let number = self.groups[group].number;

                self.table
                    .find_entry(hash(number), |other| *other == group)
                    .expect("each group is in the table")
                    .remove();

                self.groups.pop();
            }
        }

        self.marks.truncate(sums);
        self.numbers.truncate(sums);
    }

    fn add_pair(&mut self, sums: &Interned<Sum>, left: usize, right: usize) {
        // The opposite pair has the opposite difference, so one of the two stands for both.
        let number = self.numbers[left].wrapping_sub(self.numbers[right]);
        let opposite = number.wrapping_neg();

        let (number, left, right) = if number <= opposite {
            (number, left, right)
        } else {
            (opposite, right, left)
        };

        let [parts, other_parts] = [left, right].map(|sum| &sums.keys()[sum]);

        let known = self.table.find(hash(number), |group| {
            let Group { number: other, pairs } = &self.groups[*group];

            let (first, second) = pairs[0];

            *other == number && difference(parts, other_parts).eq(difference(&sums.keys()[first], &sums.keys()[second]))
        });

        if let Some(group) = known.copied() {
            return self.join(group, (left, right));
        }

        let group = self.groups.len();

        self.groups.push(Group { number, pairs: Vec::new() });

        self.table
            .insert_unique(hash(number), group, |group| hash(self.groups[*group].number));

        self.join(group, (left, right));

        if let Some(values) = value_pair(sums, left, right) {
            self.join(group, values);
        }
    }

    fn join(&mut self, group: usize, pair: (usize, usize)) {
        self.groups[group].pairs.push(pair);
        self.joined.push(group);
    }
}

/// Returns two single values with the same difference as two longer sums, when there are some.
fn value_pair(sums: &Interned<Sum>, left: usize, right: usize) -> Option<(usize, usize)> {
    let [left, right] = [left, right].map(|sum| &sums.keys()[sum]);

    let one = BigInt::from(1);
    let mut values = [0, 0];

    // Zero stands for itself, so a difference can also be a single value.
    for (part, factor) in difference(left, right) {
        let side = usize::from(factor.sign() == Sign::Minus);

        if values[side] != 0 || *factor.magnitude() != *one.magnitude() {
            return None;
        }

        values[side] = sums
            .get(&vec![(part, one.clone())])
            .expect("each part of a sum is a value of its own");
    }

    Some((values[0], values[1]))
}

/// Whether a sum is zero or a single value.
fn is_value(sum: &Sum) -> bool {
    match sum.as_slice() {
        [] => true,
        [(_, factor)] => *factor == BigInt::from(1),
        _ => false,
    }
}

/// Returns the parts of `left - right` in order.
fn difference<'a>(left: &'a Sum, right: &'a Sum) -> impl Iterator<Item = (usize, BigInt)> + 'a {
    let mut left = left.iter().peekable();
    let mut right = right.iter().peekable();

    std::iter::from_fn(move || {
        loop {
            let part = match (left.peek(), right.peek()) {
                (Some((left, _)), Some((right, _))) => *left.min(right),
                (Some((part, _)), None) | (None, Some((part, _))) => *part,
                (None, None) => return None,
            };

            let added = left.next_if(|(other, _)| *other == part).map(|(_, factor)| factor);
            let removed = right.next_if(|(other, _)| *other == part).map(|(_, factor)| factor);

            match (added, removed) {
                (Some(added), Some(removed)) if added == removed => {}
                (Some(added), Some(removed)) => return Some((part, added - removed)),
                (Some(added), None) => return Some((part, added.clone())),
                (None, Some(removed)) => return Some((part, -removed)),
                (None, None) => unreachable!("one of the sums has the part"),
            }
        }
    })
}

/// Adds up a number for each part. Only the last 128 bits count, and they keep sums and differences.
fn number(sum: &Sum) -> u128 {
    sum.iter().fold(0, |number, (part, factor)| {
        let mut digits = factor.iter_u64_digits();

        let [low, high] = [(); 2].map(|()| u128::from(digits.next().unwrap_or(0)));

        let magnitude = low | high << 64;

        let product = part_number(*part).wrapping_mul(magnitude);

        if factor.sign() == Sign::Minus {
            number.wrapping_sub(product)
        } else {
            number.wrapping_add(product)
        }
    })
}

/// Spreads the parts over all numbers. A multiple of one part must not be the number of another one, as a single
/// multiplication would make it.
fn part_number(part: usize) -> u128 {
    let [low, high] = [2 * part as u64, 2 * part as u64 + 1].map(|seed| {
        let mut mixed = (seed + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);

        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);

        mixed ^ (mixed >> 31)
    });

    u128::from(low) | u128::from(high) << 64
}

#[expect(clippy::cast_possible_truncation, reason = "the upper half depends on all bits of the number")]
const fn hash(number: u128) -> u64 {
    (number ^ (number >> 64)) as u64
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;

    use super::number;

    #[test]
    fn a_multiple_of_a_part_has_its_own_number() {
        for part in 0..64 {
            for factor in 2..=4 {
                for other in (0..256).filter(|other| *other != part) {
                    let [multiple, other] =
                        [(part, factor), (other, 1)].map(|(part, factor)| number(&vec![(part, BigInt::from(factor))]));

                    assert_ne!(multiple, other);
                }
            }
        }
    }
}
