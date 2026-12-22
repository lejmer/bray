use std::collections::BTreeSet;

use hashbrown::HashMap;
use num_bigint::BigInt;

use super::super::range::Range;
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
    fn is_impossible(&self) -> bool {
        *self < Self::new(BigInt::ZERO)
    }
}

/// Says that `left - right` is within the limit.
#[derive(Clone, Eq, Hash, PartialEq)]
pub(in crate::execution_guarantees::solver) struct Comparison {
    left: usize,
    right: usize,
    /// An integer comparison that is false has an opposite that is true. NaN makes both false.
    integer: bool,
    limit: Limit,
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

/// The known limits between sums. Every limit that a chain gives a sum and zero is calculated right away, because the
/// ranges of the operations depend on them. The other chains are followed when someone asks for them.
#[derive(Clone)]
pub(in crate::execution_guarantees::solver) struct Limits {
    /// The most by which each sum exceeds zero, and the most by which zero exceeds each sum.
    ends: [Vec<Option<Limit>>; 2],
    /// What each sum is limited by, and what it limits. Limits that involve zero aren't here.
    links: [Vec<Vec<(usize, Limit)>>; 2],
    /// Which sums links connect, as a sum that each one leads to.
    parents: Vec<usize>,
    /// The sums whose range got smaller, for each end.
    pending: [BTreeSet<usize>; 2],
    chains: HashMap<(usize, bool), HashMap<usize, Limit>>,
}

impl Limits {
    pub(super) fn new(count: usize) -> Self {
        let mut ends = vec![None; count];

        ends[0] = Some(Limit::new(BigInt::ZERO));

        Self {
            ends: [ends.clone(), ends],
            links: [vec![Vec::new(); count], vec![Vec::new(); count]],
            parents: (0..count).collect(),
            pending: [BTreeSet::new(), BTreeSet::new()],
            chains: HashMap::new(),
        }
    }

    /// Adds that `left` exceeds `right` by at most `limit`.
    pub(super) fn add(&mut self, left: usize, right: usize, limit: &Limit) {
        if right == 0 {
            return self.tighten(0, left, limit);
        }

        if left == 0 {
            return self.tighten(1, right, limit);
        }

        let is_known = |links: &[(usize, Limit)]| links.iter().any(|(sum, known)| *sum == right && known <= limit);

        if is_known(&self.links[0][left]) {
            return;
        }

        for (links, from, to) in [(0, left, right), (1, right, left)] {
            let links = &mut self.links[links][from];

            // Both tables keep the limit, so that chains can be followed in both directions.
            match links.iter_mut().find(|(sum, _)| *sum == to) {
                Some((_, known)) => known.clone_from(limit),
                None => links.push((to, limit.clone())),
            }
        }

        let (left_root, right_root) = (self.root(left), self.root(right));

        self.parents[left_root.max(right_root)] = left_root.min(right_root);
        self.chains.clear();

        // What limits one of them limits the other one now, too.
        for (end, sum, through) in [(0, left, right), (1, right, left)] {
            if let Some(known) = &self.ends[end][through] {
                let limit = known.plus(limit);

                self.tighten(end, sum, &limit);
            }
        }
    }

    pub(super) fn add_range(&mut self, id: usize, range: &Range) {
        if let Some(maximum) = &range.maximum {
            self.tighten(0, id, &Limit::new(maximum.clone()));
        }

        if let Some(minimum) = &range.minimum {
            self.tighten(1, id, &Limit::new(-minimum));
        }
    }

    pub(super) fn tighten(&mut self, end: usize, sum: usize, limit: &Limit) {
        if self.ends[end][sum].as_ref().is_none_or(|known| limit < known) {
            self.ends[end][sum] = Some(limit.clone());
            self.pending[end].insert(sum);
        }
    }

    /// Follows the links from every sum whose range got smaller. Returns the sums whose range got smaller by that, or
    /// `None` when a sum would have to be less than itself.
    pub(super) fn settle(&mut self) -> Option<[Vec<usize>; 2]> {
        let mut changed = [Vec::new(), Vec::new()];

        for end in [0, 1] {
            let mut rounds = 0;

            // Sums mostly depend on the ones just before them. Going through them forwards and then backwards follows a
            // long chain of them in one round, whatever its direction is.
            while !self.pending[end].is_empty() {
                // A chain without a sum that occurs twice is shorter.
                if rounds > self.parents.len() {
                    return None;
                }

                let mut last = None;

                while let Some(sum) = self.next_pending(end, last, rounds % 2 == 1) {
                    self.pending[end].remove(&sum);
                    last = Some(sum);

                    let limit = self.ends[end][sum].clone().expect("a range that got smaller has an end");

                    if self.ends[1 - end][sum]
                        .as_ref()
                        .is_some_and(|other| limit.plus(other).is_impossible())
                    {
                        return None;
                    }

                    for index in 0..self.links[1 - end][sum].len() {
                        let (other, link) = &self.links[1 - end][sum][index];

                        let (other, limit) = (*other, limit.plus(link));

                        self.tighten(end, other, &limit);
                    }

                    changed[end].push(sum);
                }

                rounds += 1;
            }

            changed[end].sort_unstable();
            changed[end].dedup();
        }

        Some(changed)
    }

    /// The next sum whose range got smaller, in ascending or in descending order.
    fn next_pending(&self, end: usize, last: Option<usize>, is_descending: bool) -> Option<usize> {
        let pending = &self.pending[end];

        match (last, is_descending) {
            (None, false) => pending.first().copied(),
            (None, true) => pending.last().copied(),
            (Some(last), false) => pending.range(last + 1..).next().copied(),
            (Some(last), true) => pending.range(..last).next_back().copied(),
        }
    }

    pub(super) fn end(&self, end: usize, sum: usize) -> Option<&Limit> {
        self.ends[end][sum].as_ref()
    }

    /// Whether no chain of links leads back to its start with less than it began with.
    pub(super) fn is_possible(&mut self) -> bool {
        let links = &self.links[0];
        let mut reached = vec![Limit::new(BigInt::ZERO); links.len()];
        let mut pending = (0..links.len()).filter(|sum| !links[*sum].is_empty()).collect::<Vec<_>>();
        let mut rounds = 0;

        while !pending.is_empty() {
            if rounds > links.len() {
                return false;
            }

            let mut next = Vec::new();

            for from in pending {
                for (to, limit) in &links[from] {
                    let candidate = reached[from].plus(limit);

                    if candidate.offset < reached[*to].offset {
                        reached[*to] = candidate;
                        next.push(*to);
                    }
                }
            }

            next.sort_unstable();
            next.dedup();
            pending = next;
            rounds += 1;
        }

        let strict = links
            .iter()
            .enumerate()
            .flat_map(|(from, links)| {
                links
                    .iter()
                    .filter(|(_, limit)| !limit.inclusive)
                    .map(move |(to, limit)| (from, *to, limit.clone()))
            })
            .collect::<Vec<_>>();

        strict.into_iter().all(|(from, to, limit)| {
            from != to && self.linked(to, from).is_none_or(|back| !back.plus(&limit).is_impossible())
        })
    }

    /// The most by which `left` exceeds `right`.
    pub(super) fn between(&mut self, left: usize, right: usize) -> Option<Limit> {
        let through_zero = match (&self.ends[0][left], &self.ends[1][right]) {
            (Some(left), Some(right)) => Some(left.plus(right)),
            _ => None,
        };

        let linked = self.linked(left, right);

        match (through_zero, linked) {
            (Some(through_zero), Some(linked)) => Some(through_zero.min(linked.clone())),
            (through_zero, linked) => through_zero.or_else(|| linked.cloned()),
        }
    }

    /// The most by which `left` exceeds `right`, as far as chains that avoid zero say.
    pub(super) fn linked(&mut self, left: usize, right: usize) -> Option<&Limit> {
        if self.links[0][left].is_empty() || self.links[1][right].is_empty() {
            return None;
        }

        // Older sums are compared with more others, so their chains answer more questions.
        let is_reversed = right < left;

        let (first, last) = if is_reversed {
            (right, left)
        } else {
            (left, right)
        };

        let links = &self.links[usize::from(is_reversed)];

        self.chains
            .entry((first, is_reversed))
            .or_insert_with(|| {
                let mut reached = HashMap::<usize, Limit>::new();
                let mut pending = std::collections::VecDeque::from([(first, Limit::new(BigInt::ZERO))]);

                while let Some((from, start)) = pending.pop_front() {
                    if from != first && reached.get(&from).is_some_and(|reached| *reached != start) {
                        continue;
                    }

                    for (to, limit) in &links[from] {
                        let candidate = start.plus(limit);

                        if reached.get(to).is_none_or(|known| candidate < *known) {
                            if *to != first {
                                pending.push_back((*to, candidate.clone()));
                            }

                            reached.insert(*to, candidate);
                        }
                    }
                }

                reached
            })
            .get(&last)
    }

    pub(super) fn range(&self, term: &Term) -> Range {
        let [maximum, minimum] = [0, 1].map(|end| self.end(end, term.sum));

        Range {
            minimum: minimum.map(|limit| &term.constant - &limit.offset),
            maximum: maximum.map(|limit| &limit.offset + &term.constant),
        }
    }

    pub(in crate::execution_guarantees::solver) fn truth(&mut self, comparison: &Comparison) -> Option<bool> {
        let Comparison { left, right, limit, .. } = comparison;

        if self.between(*left, *right).is_some_and(|known| known <= *limit) {
            return Some(true);
        }

        self.between(*right, *left)?.plus(limit).is_impossible().then_some(false)
    }

    /// Whether two integers are equal.
    pub(in crate::execution_guarantees::solver) fn equal(&mut self, left: &Term, right: &Term) -> bool {
        if left.sum == right.sum {
            return left.constant == right.constant;
        }

        let difference = &right.constant - &left.constant;

        self.between(left.sum, right.sum)
            .is_some_and(|limit| limit.offset <= difference)
            && self
                .between(right.sum, left.sum)
                .is_some_and(|limit| limit.offset <= -difference)
    }

    /// Returns a term that two integers share whenever they are equal. An integer with only one value has that value,
    /// and any other one can only equal integers that links connect it with.
    pub(in crate::execution_guarantees::solver) fn meeting_term(&self, term: &Term) -> Term {
        match self.range(term) {
            Range { minimum: Some(minimum), maximum: Some(maximum) } if minimum == maximum => {
                Term { sum: 0, constant: minimum }
            }
            _ => Term { sum: self.root(term.sum), constant: BigInt::ZERO },
        }
    }

    fn root(&self, mut sum: usize) -> usize {
        while self.parents[sum] != sum {
            sum = self.parents[sum];
        }

        sum
    }
}
