use num_bigint::BigInt;

use super::terms::Term;

/// The most by which one value exceeds another.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(in crate::execution_guarantees::solver) struct Limit {
    pub(super) offset: BigInt,
    /// Whether the value can reach the offset.
    pub(super) inclusive: bool,
}

impl Limit {
    pub(super) fn new(offset: BigInt) -> Self {
        Self { offset, inclusive: true }
    }

    pub(super) fn plus(&self, other: &Self) -> Self {
        Self {
            offset: &self.offset + &other.offset,
            inclusive: self.inclusive && other.inclusive,
        }
    }

    /// Whether a value would have to be less than itself.
    pub(super) fn is_impossible(&self) -> bool {
        *self < Self::new(BigInt::ZERO)
    }
}

/// The smallest limit from each level on. A higher level can only make it smaller.
#[derive(Clone, Default)]
pub(super) struct LimitByLevel(Vec<(usize, Limit)>);

impl LimitByLevel {
    /// The limit that the given level starts with or finds.
    pub(super) fn at(&self, level: usize) -> Option<&Limit> {
        self.0.iter().rev().find(|(from, _)| *from <= level).map(|(_, limit)| limit)
    }

    /// The limit that all levels together find.
    pub(super) fn last(&self) -> Option<&Limit> {
        self.0.last().map(|(_, limit)| limit)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &(usize, Limit)> {
        self.0.iter()
    }

    pub(super) fn is_within(&self, level: usize, limit: &Limit) -> bool {
        self.at(level).is_some_and(|known| known <= limit)
    }

    /// Adds a limit that is smaller than the one that the level has.
    pub(super) fn tighten(&mut self, level: usize, limit: Limit) {
        self.0.retain(|(from, known)| *from < level || *known < limit);

        let position = self.0.partition_point(|(from, _)| *from < level);

        self.0.insert(position, (level, limit));
    }
}

/// Says that `left - right` is within the limit.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::execution_guarantees::solver) struct Comparison {
    pub(super) left: usize,
    pub(super) right: usize,
    /// An integer comparison that is false has an opposite that is true. NaN makes both false.
    integer: bool,
    pub(super) limit: Limit,
}

impl Comparison {
    /// Returns the comparison and whether it has the opposite meaning.
    pub(in crate::execution_guarantees::solver) fn new(
        left: &Term,
        right: &Term,
        strict: bool,
        integer: bool,
    ) -> (Self, bool) {
        let mut offset = &right.constant - &left.constant;

        if integer && strict {
            offset -= 1;
        }

        if integer && left.sum > right.sum {
            (
                Self {
                    left: right.sum,
                    right: left.sum,
                    integer,
                    limit: Limit::new(-offset - 1),
                },
                true,
            )
        } else {
            let limit = Limit { offset, inclusive: integer || !strict };

            (Self { left: left.sum, right: right.sum, integer, limit }, false)
        }
    }

    /// The answer of an integer comparison of a value with itself.
    pub(in crate::execution_guarantees::solver) fn constant(&self) -> Option<bool> {
        (self.integer && self.left == self.right).then(|| self.limit.offset >= BigInt::ZERO)
    }

    /// The comparison that holds when this one is true or false.
    pub(super) fn fact(&self, holds: bool) -> Option<(usize, usize, Limit)> {
        if holds {
            Some((self.left, self.right, self.limit.clone()))
        } else {
            self.integer
                .then(|| (self.right, self.left, Limit::new(-&self.limit.offset - 1)))
        }
    }
}
