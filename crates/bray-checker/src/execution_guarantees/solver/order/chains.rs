use std::collections::{BTreeSet, VecDeque};

use hashbrown::HashMap;
use num_bigint::BigInt;

use super::super::range::Range;
use super::limits::{Limit, LimitByLevel};
use super::terms::Term;

/// The known limits between sums, with everything that chains of them say. Every limit that a chain gives a sum and zero
/// is calculated right away, because the ranges of the operations depend on them. The other chains are followed when
/// someone asks for them. The newest limits can be removed again.
#[derive(Clone)]
pub(super) struct Chains {
    /// The most by which each sum exceeds zero, and the most by which zero exceeds each sum.
    ends: [Vec<LimitByLevel>; 2],
    /// What each sum is limited by, and what it limits. Limits that involve zero aren't here.
    links: [Vec<Vec<(usize, LimitByLevel)>>; 2],
    /// Which sums links connect, as a sum that each one leads to.
    parents: Vec<usize>,
    /// The level, the end and the sum of each range that got smaller.
    pending: BTreeSet<(usize, usize, usize)>,
    /// What the links say about the sums that a sum reaches in one direction.
    routes: HashMap<(usize, bool), HashMap<usize, Limit>>,
    changes: Vec<Change>,
}

/// What a limit replaced.
#[derive(Clone)]
enum Change {
    End(usize, usize, LimitByLevel),
    Link(usize, usize, Option<LimitByLevel>),
    /// A sum that didn't lead to another one before.
    Parent(usize),
}

impl Chains {
    pub(super) fn new() -> Self {
        Self {
            ends: [Vec::new(), Vec::new()],
            links: [Vec::new(), Vec::new()],
            parents: Vec::new(),
            pending: BTreeSet::new(),
            routes: HashMap::new(),
            changes: Vec::new(),
        }
    }

    /// Goes on from other limits, which stay as they are.
    pub(super) fn after(other: &Self) -> Self {
        Self { changes: Vec::new(), ..other.clone() }
    }

    pub(super) fn add_sum(&mut self) {
        let mut zero = LimitByLevel::default();

        if self.parents.is_empty() {
            zero.tighten(0, Limit::new(BigInt::ZERO));
        }

        self.parents.push(self.parents.len());

        for side in [0, 1] {
            self.ends[side].push(zero.clone());
            self.links[side].push(Vec::new());
        }
    }

    pub(super) const fn changes(&self) -> usize {
        self.changes.len()
    }

    /// Goes back to when there were this many changes and sums.
    pub(super) fn undo(&mut self, changes: usize, sums: usize) {
        for change in self.changes.drain(changes..).rev() {
            match change {
                Change::End(end, sum, old) => self.ends[end][sum] = old,
                Change::Link(left, right, old) => {
                    for (links, from, to) in [(0, left, right), (1, right, left)] {
                        let links = &mut self.links[links][from];

                        match &old {
                            Some(old) => find(links, to).expect("the link was there before").clone_from(old),
                            None => {
                                links.pop();
                            }
                        }
                    }

                    self.routes.clear();
                }
                Change::Parent(sum) => self.parents[sum] = sum,
            }
        }

        self.pending.clear();
        self.parents.truncate(sums);

        for side in [0, 1] {
            self.ends[side].truncate(sums);
            self.links[side].truncate(sums);
        }
    }

    /// Adds that `left` exceeds `right` by at most `limit` from a level on. Returns whether that is a new link.
    pub(super) fn add(&mut self, left: usize, right: usize, level: usize, limit: &Limit) -> bool {
        if right == 0 {
            self.tighten(0, left, level, limit);

            return false;
        }

        if left == 0 {
            self.tighten(1, right, level, limit);

            return false;
        }

        let old = find(&mut self.links[0][left], right).cloned();

        if old.as_ref().is_some_and(|known| known.is_within(level, limit)) {
            return false;
        }

        let mut new = old.clone().unwrap_or_default();

        new.tighten(level, limit.clone());

        // Both tables keep the limit, so that chains can be followed in both directions.
        for (links, from, to) in [(0, left, right), (1, right, left)] {
            let links = &mut self.links[links][from];

            match find(links, to) {
                Some(known) => known.clone_from(&new),
                None => links.push((to, new.clone())),
            }
        }

        self.changes.push(Change::Link(left, right, old));
        self.routes.clear();

        let (left_root, right_root) = (self.root(left), self.root(right));

        if left_root != right_root {
            let last = left_root.max(right_root);

            self.parents[last] = left_root.min(right_root);
            self.changes.push(Change::Parent(last));
        }

        // What limits one of them limits the other one now, too.
        for (end, sum, through) in [(0, left, right), (1, right, left)] {
            for (from, known) in self.ends[end][through].clone().iter() {
                self.tighten(end, sum, level.max(*from), &known.plus(limit));
            }
        }

        true
    }

    pub(super) fn add_range(&mut self, sum: usize, level: usize, range: &Range) {
        if let Some(maximum) = &range.maximum {
            self.tighten(0, sum, level, &Limit::new(maximum.clone()));
        }

        if let Some(minimum) = &range.minimum {
            self.tighten(1, sum, level, &Limit::new(-minimum));
        }
    }

    pub(super) fn tighten(&mut self, end: usize, sum: usize, level: usize, limit: &Limit) {
        let known = &mut self.ends[end][sum];

        if known.is_within(level, limit) {
            return;
        }

        self.changes.push(Change::End(end, sum, known.clone()));
        known.tighten(level, limit.clone());
        self.pending.insert((level, end, sum));
    }

    pub(super) fn next_level(&self) -> Option<usize> {
        self.pending.first().map(|(level, ..)| *level)
    }

    /// Follows the links from every sum whose range got smaller on a level. Returns the ends and the sums whose range got
    /// smaller by that, or `None` when a sum would have to be less than itself.
    pub(super) fn settle(&mut self, level: usize) -> Option<BTreeSet<(usize, usize)>> {
        let mut changed = BTreeSet::new();

        for end in [0, 1] {
            let mut rounds = 0;

            // Sums mostly depend on the ones just before them. Going through them forwards and then backwards follows a
            // long chain of them in one round, whatever its direction is.
            while self.next_pending(level, end, None, false).is_some() {
                // A chain without a sum that occurs twice is shorter.
                if rounds > self.parents.len() {
                    return None;
                }

                let mut last = None;

                while let Some(sum) = self.next_pending(level, end, last, rounds % 2 == 1) {
                    self.pending.remove(&(level, end, sum));
                    last = Some(sum);

                    let limit = self.ends[end][sum]
                        .at(level)
                        .cloned()
                        .expect("a range that got smaller has an end");

                    let conflict = self.ends[1 - end][sum]
                        .iter()
                        .find(|(_, other)| limit.plus(other).is_impossible());

                    // A higher level calculates its ranges again before it decides that they contradict the limit.
                    match conflict {
                        Some((from, _)) if *from <= level => return None,
                        Some((from, _)) => {
                            self.pending.insert((*from, end, sum));
                        }
                        None => {}
                    }

                    // The links can't be borrowed while the ends that they lead to change.
                    let links = std::mem::take(&mut self.links[1 - end][sum]);

                    for (other, link) in &links {
                        for (from, link) in link.iter() {
                            self.tighten(end, *other, level.max(*from), &limit.plus(link));
                        }
                    }

                    self.links[1 - end][sum] = links;

                    changed.insert((end, sum));
                }

                rounds += 1;
            }
        }

        Some(changed)
    }

    /// The next sum whose range got smaller, in ascending or in descending order.
    fn next_pending(&self, level: usize, end: usize, last: Option<usize>, is_descending: bool) -> Option<usize> {
        let (first, next) = ((level, end, 0), (level, end + 1, 0));

        let found = match (last, is_descending) {
            (None, false) => self.pending.range(first..next).next(),
            (None, true) => self.pending.range(first..next).next_back(),
            (Some(last), false) => self.pending.range((level, end, last + 1)..next).next(),
            (Some(last), true) => self.pending.range(first..(level, end, last)).next_back(),
        };

        found.map(|(_, _, sum)| *sum)
    }

    pub(super) fn end(&self, end: usize, sum: usize) -> &LimitByLevel {
        &self.ends[end][sum]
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
                for (to, limit) in last_limits(&links[from]) {
                    let candidate = reached[from].plus(limit);

                    if candidate.offset < reached[to].offset {
                        reached[to] = candidate;
                        next.push(to);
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
                last_limits(links)
                    .filter(|(_, limit)| !limit.inclusive)
                    .map(move |(to, limit)| (from, to, limit.clone()))
            })
            .collect::<Vec<_>>();

        strict
            .into_iter()
            .all(|(from, to, limit)| self.allows(from, to, &limit))
    }

    /// Whether `left` can exceed `right` by at most `limit`, as far as the links back say.
    pub(super) fn allows(&mut self, left: usize, right: usize, limit: &Limit) -> bool {
        if left == right {
            return !limit.is_impossible();
        }

        self.linked(right, left)
            .is_none_or(|back| !back.plus(limit).is_impossible())
    }

    /// The most by which `left` exceeds `right`.
    pub(super) fn between(&mut self, left: usize, right: usize) -> Option<Limit> {
        let through_zero = match (self.ends[0][left].last(), self.ends[1][right].last()) {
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
        if self.links[0][left].is_empty() || self.links[1][right].is_empty() || self.root(left) != self.root(right) {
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

        self.routes
            .entry((first, is_reversed))
            .or_insert_with(|| {
                let mut reached = HashMap::<usize, Limit>::new();
                let mut pending = VecDeque::from([(first, Limit::new(BigInt::ZERO))]);

                while let Some((from, start)) = pending.pop_front() {
                    if from != first && reached.get(&from).is_some_and(|reached| *reached != start) {
                        continue;
                    }

                    for (to, limit) in last_limits(&links[from]) {
                        let candidate = start.plus(limit);

                        if reached.get(&to).is_none_or(|known| candidate < *known) {
                            if to != first {
                                pending.push_back((to, candidate.clone()));
                            }

                            reached.insert(to, candidate);
                        }
                    }
                }

                reached
            })
            .get(&last)
    }

    /// The range of a term from a level on.
    pub(super) fn range(&self, term: &Term, level: usize) -> Range {
        let [maximum, minimum] = [0, 1].map(|end| self.ends[end][term.sum].at(level));

        Range {
            minimum: minimum.map(|limit| &term.constant - &limit.offset),
            maximum: maximum.map(|limit| &limit.offset + &term.constant),
        }
    }

    /// Whether links connect a sum with other ones.
    pub(super) fn has_links(&self, sum: usize) -> bool {
        self.links.iter().any(|links| !links[sum].is_empty())
    }

    pub(super) fn root(&self, mut sum: usize) -> usize {
        while self.parents[sum] != sum {
            sum = self.parents[sum];
        }

        sum
    }
}

fn find(links: &mut [(usize, LimitByLevel)], sum: usize) -> Option<&mut LimitByLevel> {
    links.iter_mut().find(|(other, _)| *other == sum).map(|(_, limit)| limit)
}

fn last_limits(links: &[(usize, LimitByLevel)]) -> impl Iterator<Item = (usize, &Limit)> {
    links
        .iter()
        .map(|(sum, limit)| (*sum, limit.last().expect("a link has a limit")))
}
