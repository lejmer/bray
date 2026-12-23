//! Everything that follows from comparisons and the ranges of operations.

use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::BoundOperator;
use bray_symbols::{ConstantValueKind, RealConstantBits};
use hashbrown::{HashMap, HashSet};
use num_bigint::{BigInt, Sign};

use super::super::super::ExecutionConditionKind as K;
use super::super::range::{Range, operation_range};
use super::chains::Chains;
use super::limits::{Comparison, Limit, LimitByLevel};
use super::terms::{Part, Term, Terms};

/// The known limits between sums, and everything that follows from them level by level. A new limit only calculates what
/// it changes, and the newest limits can be removed again.
pub(in crate::execution_guarantees::solver) struct Limits {
    /// The known comparisons and the ranges.
    known: Chains,
    /// The known limits together with those of the same value added to both sides of a comparison or subtracted from
    /// both, when there are pairs of sums for that.
    shifted: Option<Chains>,
    /// The operations and sums that each sum is a part of.
    users: Vec<Vec<usize>>,
    /// The operations with a calculated range.
    calculated: HashSet<usize>,
    /// The level and the sum of each operation whose range has to be calculated again.
    outdated: BTreeSet<(usize, usize)>,
    /// The pairs that each sum is a part of, with their group.
    pairs: Vec<Vec<(usize, usize, usize)>>,
    /// The smallest limit of any pair of a group, and of any pair with the opposite difference.
    least: HashMap<usize, [LimitByLevel; 2]>,
    /// The level, the group and the direction of the limits that pairs of a group have to get, with the first pair.
    unshared: BTreeMap<(usize, usize, bool), usize>,
    /// The real numbers in order, with their sums.
    numbers: BTreeSet<(RealPosition, usize)>,
    /// How many pairs were looked at.
    joined: usize,
    /// The sums whose range got smaller since the last question about it.
    narrowed: BTreeSet<usize>,
    /// The known links that are new since then.
    linked: Vec<(usize, usize)>,
    /// Whether there are new links since then.
    is_linked: bool,
    changes: Vec<Change>,
    /// Outlives the limits, because it doesn't depend on them. The same ranges come up at most points of a body.
    ranges: HashMap<(BoundOperator, Vec<Range>), Option<Range>>,
    #[cfg(test)]
    calculations: usize,
    #[cfg(test)]
    comparisons: usize,
}

/// What new facts say together with the known ones.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::execution_guarantees::solver) enum Learned {
    Possible,
    Impossible,
    /// An operation has no result anymore, as when a divisor can only be zero. What its range said is still there, so
    /// only new limits are right.
    Outdated,
}

/// What the limits consisted of.
#[derive(Clone, Copy)]
pub(in crate::execution_guarantees::solver) struct LimitsMark {
    sums: usize,
    joined: usize,
    changes: usize,
    known: usize,
    shifted: Option<usize>,
}

enum Change {
    User(usize),
    Calculated(usize),
    Pair(usize),
    Group(usize),
    Least(usize, bool, LimitByLevel),
    Number((RealPosition, usize)),
}

/// The length of a real number's encoding and its place in the order of these numbers.
type RealPosition = (usize, BigInt);

impl Limits {
    pub(in crate::execution_guarantees::solver) fn new() -> Self {
        Self {
            known: Chains::new(),
            shifted: None,
            users: Vec::new(),
            calculated: HashSet::new(),
            outdated: BTreeSet::new(),
            pairs: Vec::new(),
            least: HashMap::new(),
            unshared: BTreeMap::new(),
            numbers: BTreeSet::new(),
            joined: 0,
            narrowed: BTreeSet::new(),
            linked: Vec::new(),
            is_linked: false,
            changes: Vec::new(),
            ranges: HashMap::new(),
            #[cfg(test)]
            calculations: 0,
            #[cfg(test)]
            comparisons: 0,
        }
    }

    /// Returns how often the range of an operation was calculated.
    #[cfg(test)]
    pub(in crate::execution_guarantees::solver) const fn calculations(&self) -> usize {
        self.calculations
    }

    /// Returns how often the links between a pair of sums were followed.
    #[cfg(test)]
    pub(in crate::execution_guarantees::solver) const fn comparisons(&self) -> usize {
        self.comparisons
    }

    pub(in crate::execution_guarantees::solver) fn mark(&self) -> LimitsMark {
        LimitsMark {
            sums: self.users.len(),
            joined: self.joined,
            changes: self.changes.len(),
            known: self.known.changes(),
            shifted: self.shifted.as_ref().map(Chains::changes),
        }
    }

    pub(in crate::execution_guarantees::solver) fn undo(&mut self, mark: LimitsMark) {
        for change in self.changes.drain(mark.changes..).rev() {
            match change {
                Change::User(sum) => {
                    self.users[sum].pop();
                }
                Change::Calculated(sum) => {
                    self.calculated.remove(&sum);
                }
                Change::Pair(sum) => {
                    self.pairs[sum].pop();
                }
                Change::Group(group) => {
                    self.least.remove(&group);
                }
                Change::Least(group, is_opposite, old) => {
                    self.least.get_mut(&group).expect("the group was there before")[usize::from(is_opposite)] = old;
                }
                Change::Number(number) => {
                    self.numbers.remove(&number);
                }
            }
        }

        self.known.undo(mark.known, mark.sums);

        match (&mut self.shifted, mark.shifted) {
            (Some(shifted), Some(changes)) => shifted.undo(changes, mark.sums),
            (shifted, _) => *shifted = None,
        }

        self.users.truncate(mark.sums);
        self.pairs.truncate(mark.sums);
        self.joined = mark.joined;
        self.outdated.clear();
        self.unshared.clear();
        self.narrowed.clear();
        self.is_linked = false;
    }

    /// Adds new sums and facts with everything that follows from them.
    pub(in crate::execution_guarantees::solver) fn learn<'a>(
        &mut self,
        terms: &Terms,
        facts: impl Iterator<Item = (&'a Comparison, bool)>,
    ) -> Learned {
        self.narrowed.clear();
        self.linked.clear();
        self.is_linked = false;

        for sum in self.users.len()..terms.sums.len() {
            self.add_sum(terms, sum);
        }

        for (comparison, holds) in facts {
            if let Some((left, right, limit)) = comparison.fact(holds)
                && !self.add(left, right, &limit)
            {
                return Learned::Impossible;
            }
        }

        self.compare_pairs(terms);

        match self.settle(terms) {
            Learned::Possible if self.is_linked && !self.shifted.as_mut().is_none_or(Chains::is_possible) => {
                Learned::Impossible
            }
            learned => learned,
        }
    }

    fn add_sum(&mut self, terms: &Terms, id: usize) {
        self.known.add_sum();
        self.users.push(Vec::new());
        self.pairs.push(Vec::new());

        if let Some(shifted) = &mut self.shifted {
            shifted.add_sum();
        }

        let sum = &terms.sums.keys()[id];

        if let [(part, factor)] = sum.as_slice()
            && *factor == BigInt::from(1)
        {
            match &terms.parts.keys()[*part] {
                Part::Value(value) => {
                    if let Some(range) = &terms.ranges[*part] {
                        self.known.add_range(id, 0, range);
                    }

                    if let K::Literal(literal) = value.kind() {
                        self.add_number(literal.kind(), id);
                    }

                    return;
                }
                Part::Operation(_, operands) => {
                    for operand in operands {
                        self.add_user(operand.sum, id);
                    }
                }
            }
        } else {
            for (part, _) in sum {
                self.add_user(terms.single(*part), id);
            }
        }

        if terms.levels[id] > 0 {
            self.outdated.insert((terms.levels[id], id));
        }
    }

    fn add_user(&mut self, sum: usize, user: usize) {
        self.users[sum].push(user);
        self.changes.push(Change::User(sum));
    }

    /// Relates a real number to its neighbors. Chains relate it to the numbers that aren't next to it.
    fn add_number(&mut self, number: &ConstantValueKind, sum: usize) {
        let ConstantValueKind::Real(bits) = number else {
            return;
        };

        // NaN doesn't equal itself.
        if crate::constant::fold_binary(BoundOperator::Equal, number, number, 0) != Ok(ConstantValueKind::Boolean(true))
        {
            return;
        }

        let number = (real_position(*bits), sum);
        let lower = self.numbers.range(..&number).next_back().cloned();
        let higher = self.numbers.range(&number..).next().cloned();

        for (lower, higher) in [
            (lower, Some(number.clone())),
            (Some(number.clone()), higher),
        ] {
            // The length says which type the numbers have.
            if let (Some((lower, left)), Some((higher, right))) = (lower, higher)
                && lower.0 == higher.0
            {
                let inclusive = lower == higher;

                self.link(left, right, &Limit { offset: BigInt::ZERO, inclusive });

                if inclusive {
                    self.link(right, left, &Limit::new(BigInt::ZERO));
                }
            }
        }

        self.changes.push(Change::Number(number.clone()));
        self.numbers.insert(number);
    }

    /// Adds a known limit, unless the links rule it out.
    fn add(&mut self, left: usize, right: usize, limit: &Limit) -> bool {
        let is_possible = left == 0 || right == 0 || self.known.allows(left, right, limit);

        if is_possible {
            self.link(left, right, limit);
        }

        is_possible
    }

    fn link(&mut self, left: usize, right: usize, limit: &Limit) {
        if self.known.add(left, right, 0, limit) {
            self.linked.push((left, right));
            self.is_linked = true;
        }

        if let Some(shifted) = &mut self.shifted {
            self.is_linked |= shifted.add(left, right, 0, limit);
        }
    }

    /// Finds what the known limits say about the pairs of sums with the same difference.
    fn compare_pairs(&mut self, terms: &Terms) {
        let (joined, groups) = (self.joined, terms.differences.joined());

        let mut new = HashSet::new();

        self.joined = groups.len();

        for (position, group) in groups[joined..].iter().enumerate() {
            let pairs = terms.differences.pairs(*group);

            // A limit for the only pair of a group says nothing about other pairs.
            if pairs.len() < 2 || !new.insert(*group) {
                continue;
            }

            let known = if self.least.contains_key(group) {
                pairs.len() - groups[joined + position..].iter().filter(|other| *other == group).count()
            } else {
                self.least.insert(*group, Default::default());
                self.changes.push(Change::Group(*group));

                0
            };

            for (left, right) in &pairs[known..] {
                for sum in [*left, *right] {
                    self.pairs[sum].push((*group, *left, *right));
                    self.changes.push(Change::Pair(sum));
                }

                for is_opposite in [false, true] {
                    self.compare_pair((*group, *left, *right), is_opposite);
                }
            }

            // The new pairs also get what the older ones said.
            for is_opposite in [false, true] {
                for (level, _) in self.least[group][usize::from(is_opposite)].iter() {
                    let first = self.unshared.entry((*level, *group, is_opposite)).or_insert(known);

                    *first = known.min(*first);
                }
            }
        }

        if self.least.is_empty() {
            return;
        }

        if self.shifted.is_none() {
            self.shifted = Some(Chains::after(&self.known));
        }

        // A new link only says something about pairs that a chain connects through it.
        for (left, right) in std::mem::take(&mut self.linked) {
            let (limited, limiting) = (self.known.connected(1, left), self.known.connected(0, right));

            for sum in limited {
                for index in 0..self.pairs[sum].len() {
                    let pair = self.pairs[sum][index];
                    let is_opposite = sum != pair.1;

                    if limiting.contains(&directed((pair.1, pair.2), is_opposite).1) {
                        self.compare_links(pair, is_opposite);
                    }
                }
            }
        }
    }

    fn compare_pair(&mut self, pair: (usize, usize, usize), is_opposite: bool) {
        self.compare_links(pair, is_opposite);
        self.compare_ends(pair, is_opposite, 0);
    }

    fn compare_links(&mut self, (group, left, right): (usize, usize, usize), is_opposite: bool) {
        #[cfg(test)]
        {
            self.comparisons += 1;
        }

        let (left, right) = directed((left, right), is_opposite);

        // Operations only get ranges, so the links between sums are the same on every level.
        if let Some(limit) = self.known.linked(left, right).cloned() {
            self.tighten_group(group, is_opposite, 0, limit);
        }
    }

    /// A pair is limited through zero when both of its sums are.
    fn compare_ends(&mut self, (group, left, right): (usize, usize, usize), is_opposite: bool, level: usize) {
        let (left, right) = directed((left, right), is_opposite);

        let (from, to) = (self.known.end(0, left), self.known.end(1, right));

        let limits = from
            .iter()
            .chain(to.iter())
            .map(|(other, _)| level.max(*other))
            .filter_map(|level| Some((level, from.at(level)?.plus(to.at(level)?))))
            .collect::<Vec<_>>();

        for (level, limit) in limits {
            self.tighten_group(group, is_opposite, level, limit);
        }
    }

    fn tighten_group(&mut self, group: usize, is_opposite: bool, level: usize, limit: Limit) {
        let least = &mut self.least.get_mut(&group).expect("the group has pairs")[usize::from(is_opposite)];

        if !least.is_within(level, &limit) {
            self.changes.push(Change::Least(group, is_opposite, least.clone()));
            least.tighten(level, limit);
            self.unshared.insert((level, group, is_opposite), 0);
        }
    }

    /// Goes through the levels on which something changed.
    fn settle(&mut self, terms: &Terms) -> Learned {
        loop {
            let level = [
                self.outdated.first().map(|(level, _)| *level),
                self.known.next_level(),
                self.unshared.first_key_value().map(|((level, ..), _)| *level),
                self.shifted.as_ref().and_then(Chains::next_level),
            ];

            let Some(level) = level.into_iter().flatten().min() else {
                return Learned::Possible;
            };

            while let Some((_, id)) = pop_level(&mut self.outdated, |(first, _)| *first == level) {
                #[cfg(test)]
                {
                    self.calculations += 1;
                }

                match self.range_of_parts(terms, id, level - 1) {
                    Some(range) => {
                        self.known.add_range(id, level, &range);

                        if self.calculated.insert(id) {
                            self.changes.push(Change::Calculated(id));
                        }
                    }
                    None if self.calculated.contains(&id) => return Learned::Outdated,
                    None => {}
                }
            }

            let mut changed = self.known.settle(level);

            if self.shifted.is_some() {
                changed = changed.and_then(|changed| self.shift(terms, level, &changed));
            }

            let Some(changed) = changed else {
                return Learned::Impossible;
            };

            for (_, sum) in changed {
                self.narrowed.insert(sum);

                for user in &self.users[sum] {
                    if terms.levels[*user] > level {
                        self.outdated.insert((terms.levels[*user], *user));
                    }
                }
            }
        }
    }

    /// Adds the same value to both sides of what is known on a level, or subtracts it from both.
    fn shift(
        &mut self,
        terms: &Terms,
        level: usize,
        changed: &BTreeSet<(usize, usize)>,
    ) -> Option<BTreeSet<(usize, usize)>> {
        for (end, sum) in changed {
            for index in 0..self.pairs[*sum].len() {
                let pair = self.pairs[*sum][index];

                self.compare_ends(pair, (*sum == pair.1) != (*end == 0), level);
            }
        }

        let shifted = self.shifted.as_mut().expect("there are pairs");

        for (end, sum) in changed {
            let limit = self.known.end(*end, *sum).at(level);

            shifted.tighten(*end, *sum, level, limit.expect("a range that got smaller has an end"));
        }

        while let Some(entry) = self.unshared.first_entry().filter(|entry| entry.key().0 == level) {
            let ((_, group, is_opposite), first) = entry.remove_entry();

            let limit = self.least[&group][usize::from(is_opposite)]
                .at(level)
                .expect("the group has a limit on this level");

            for pair in &terms.differences.pairs(group)[first..] {
                let (left, right) = directed(*pair, is_opposite);

                self.is_linked |= shifted.add(left, right, level, limit);
            }
        }

        shifted.settle(level)
    }

    fn range_of_parts(&mut self, terms: &Terms, id: usize, level: usize) -> Option<Range> {
        let sum = &terms.sums.keys()[id];
        let limits = self.shifted.as_ref().unwrap_or(&self.known);

        if let [(part, factor)] = sum.as_slice()
            && *factor == BigInt::from(1)
            && let Part::Operation(operator, operands) = &terms.parts.keys()[*part]
        {
            let operands = operands.iter().map(|operand| limits.range(operand, level)).collect::<Vec<_>>();

            return self
                .ranges
                .entry((*operator, operands))
                .or_insert_with_key(|(operator, operands)| operation_range(*operator, operands))
                .clone();
        }

        let mut range = Range {
            minimum: Some(BigInt::ZERO),
            maximum: Some(BigInt::ZERO),
        };

        for (part, factor) in sum {
            let mut part = limits.range(&Term { sum: terms.single(*part), constant: BigInt::ZERO }, level);

            if *factor < BigInt::ZERO {
                std::mem::swap(&mut part.minimum, &mut part.maximum);
            }

            range.minimum = range.minimum.zip(part.minimum).map(|(sum, value)| sum + value * factor);
            range.maximum = range.maximum.zip(part.maximum).map(|(sum, value)| sum + value * factor);
        }

        Some(range)
    }

    fn highest(&mut self) -> &mut Chains {
        self.shifted.as_mut().unwrap_or(&mut self.known)
    }

    /// Whether the last facts can have decided a comparison.
    pub(in crate::execution_guarantees::solver) fn affect(&mut self, comparison: &Comparison) -> bool {
        let Comparison { left, right, .. } = comparison;

        self.narrowed.contains(left)
            || self.narrowed.contains(right)
            || self.is_linked && self.highest().root(*left) == self.highest().root(*right)
    }

    /// Whether the last facts can have made another integer equal to this one.
    pub(in crate::execution_guarantees::solver) fn may_meet(&mut self, term: &Term) -> bool {
        self.narrowed.contains(&term.sum) && self.meeting_term(term).sum == 0
            || self.is_linked && self.highest().has_links(term.sum)
    }

    pub(in crate::execution_guarantees::solver) fn truth(&mut self, comparison: &Comparison) -> Option<bool> {
        let Comparison { left, right, limit, .. } = comparison;
        let limits = self.highest();

        if limits.between(*left, *right).is_some_and(|known| known <= *limit) {
            return Some(true);
        }

        limits.between(*right, *left)?.plus(limit).is_impossible().then_some(false)
    }

    /// Whether two integers are equal.
    pub(in crate::execution_guarantees::solver) fn equal(&mut self, left: &Term, right: &Term) -> bool {
        if left.sum == right.sum {
            return left.constant == right.constant;
        }

        let difference = &right.constant - &left.constant;
        let limits = self.highest();

        limits
            .between(left.sum, right.sum)
            .is_some_and(|limit| limit.offset <= difference)
            && limits
                .between(right.sum, left.sum)
                .is_some_and(|limit| limit.offset <= -difference)
    }

    /// Returns a term that two integers share whenever they are equal. An integer with only one value has that value,
    /// and any other one can only equal integers that links connect it with.
    pub(in crate::execution_guarantees::solver) fn meeting_term(&mut self, term: &Term) -> Term {
        let limits = self.highest();

        match limits.range(term, usize::MAX) {
            Range { minimum: Some(minimum), maximum: Some(maximum) } if minimum == maximum => {
                Term { sum: 0, constant: minimum }
            }
            _ => Term { sum: limits.root(term.sum), constant: BigInt::ZERO },
        }
    }
}

/// Takes the first entry when it belongs to the level that is next.
fn pop_level<T: Ord>(entries: &mut BTreeSet<T>, is_next: impl Fn(&T) -> bool) -> Option<T> {
    if entries.first().is_some_and(is_next) {
        entries.pop_first()
    } else {
        None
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

/// `0.0` and `-0.0` share a position.
fn real_position(number: RealConstantBits) -> RealPosition {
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
