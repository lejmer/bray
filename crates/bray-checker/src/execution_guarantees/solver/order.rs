//! Comparisons and integer arithmetic.

use std::collections::{BTreeMap, VecDeque};

use bray_bound_tree::BoundOperator;
use hashbrown::HashMap;
use num_bigint::BigInt;

use super::super::{ExecutionCondition, ExecutionConditionKind as K};
use super::interned::Interned;
use super::range::{Range, operation_range};
use super::types::ValueTypes;

/// An integer, or another value that can only be compared. It is a sum and a constant.
#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct Term {
    pub(super) sum: usize,
    pub(super) constant: BigInt,
}

#[derive(Clone, Eq, Hash, PartialEq)]
enum Part {
    Value(ExecutionCondition),
    Operation(BoundOperator, Vec<Term>),
}

/// The parts of a sum and how often each one occurs.
type Sum = Vec<(usize, BigInt)>;

/// The most by which one value exceeds another.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Limit {
    offset: BigInt,
    strict: bool,
}

impl Limit {
    fn new(offset: BigInt, strict: bool) -> Self { Self { offset, strict } }

    fn plus(&self, other: &Self) -> Self { Self::new(&self.offset + &other.offset, self.strict || other.strict) }

    fn is_below(&self, other: &Self) -> bool {
        self.offset < other.offset || self.offset == other.offset && self.strict && !other.strict
    }
}

/// `left - right` is at most `limit`, or below it.
#[derive(Clone, Eq, Hash, PartialEq)]
pub(super) struct Comparison {
    pub(super) left: usize,
    pub(super) right: usize,
    pub(super) limit: BigInt,
    strict: bool,
    /// An integer comparison that is false has an opposite that is true. NaN makes both false.
    pub(super) integer: bool,
}

impl Comparison {
    /// Returns the comparison and whether it has the opposite meaning.
    pub(super) fn new(left: &Term, right: &Term, strict: bool, integer: bool) -> (Self, bool) {
        let mut limit = &right.constant - &left.constant;

        if integer && strict { limit -= 1; }

        let strict = strict && !integer;

        if integer && left.sum > right.sum {
            (Self { left: right.sum, right: left.sum, limit: -limit - 1, strict, integer }, true)
        } else {
            (Self { left: left.sum, right: right.sum, limit, strict, integer }, false)
        }
    }

    /// The comparison that holds when this one is true or false.
    fn fact(&self, holds: bool) -> Option<(usize, usize, Limit)> {
        if holds {
            Some((self.left, self.right, Limit::new(self.limit.clone(), self.strict)))
        } else {
            self.integer.then(|| (self.right, self.left, Limit::new(-&self.limit - 1, false)))
        }
    }
}

pub(super) struct Terms {
    parts: Interned<Part>,
    /// What each value's type says about it.
    ranges: Vec<Option<Range>>,
    /// The first sum is empty. It stands for the number zero.
    sums: Interned<Sum>,
    levels: Vec<usize>,
}

impl Terms {
    pub(super) fn new() -> Self {
        let mut terms = Self { parts: Interned::new(), ranges: Vec::new(), sums: Interned::new(), levels: Vec::new() };

        terms.sum(BTreeMap::new());

        terms
    }

    pub(super) fn mark(&self) -> [usize; 2] { [self.parts.len(), self.sums.len()] }

    pub(super) fn undo(&mut self, [parts, sums]: [usize; 2]) {
        self.parts.truncate(parts);
        self.ranges.truncate(parts);
        self.sums.truncate(sums);
        self.levels.truncate(sums);
    }

    fn sum(&mut self, parts: BTreeMap<usize, BigInt>) -> usize {
        let sum = parts.into_iter().filter(|(_, factor)| *factor != BigInt::ZERO).collect::<Sum>();

        if let Some(id) = self.sums.get(&sum) { return id; }

        let single = matches!(sum.as_slice(), [(_, factor)] if *factor == BigInt::from(1));

        let level = if single {
            match &self.parts.keys()[sum[0].0] {
                Part::Value(_) => 0,
                Part::Operation(_, operands) =>
                    1 + operands.iter().map(|operand| self.levels[operand.sum]).max().unwrap_or(0),
            }
        } else {
            let parts = sum.iter().map(|(part, _)| *part).collect::<Vec<_>>();

            // Each part of a sum is a value of its own.
            parts.into_iter().map(|part| {
                let part = self.part(part);

                self.levels[part] + 1
            }).max().unwrap_or(0)
        };

        let (id, _) = self.sums.insert(sum);

        self.levels.push(level);

        id
    }

    fn part(&mut self, part: usize) -> usize { self.sum(BTreeMap::from([(part, BigInt::from(1))])) }

    pub(super) fn constant(constant: BigInt) -> Term { Term { sum: 0, constant } }

    pub(super) fn operation(&mut self, operator: BoundOperator, mut operands: Vec<Term>) -> Term {
        if operator == BoundOperator::Multiply { operands.sort_unstable(); }

        let (part, new) = self.parts.insert(Part::Operation(operator, operands));

        if new { self.ranges.push(None); }

        Term { sum: self.part(part), constant: BigInt::ZERO }
    }

    fn add(&mut self, left: &Term, right: &Term, factor: i8) -> Term {
        let mut parts = self.sums.keys()[left.sum].iter().cloned().collect::<BTreeMap<_, _>>();

        for (part, count) in &self.sums.keys()[right.sum] {
            *parts.entry(*part).or_default() += count * factor;
        }

        Term { sum: self.sum(parts), constant: &left.constant + &right.constant * factor }
    }

    /// The operands when this sum is only the result of one operation.
    pub(super) fn operands(&self, sum: usize, operator: BoundOperator) -> Option<[Term; 2]> {
        let [(part, factor)] = self.sums.keys()[sum].as_slice() else { return None; };

        let Part::Operation(other, operands) = &self.parts.keys()[*part] else { return None; };

        (*factor == BigInt::from(1) && *other == operator).then(|| operands.clone().try_into().ok()).flatten()
    }

    pub(super) fn term(&mut self, value: &ExecutionCondition, types: &ValueTypes) -> Term {
        let value = value.computed_value();

        match value.kind() {
            K::Literal(literal) if let Some(integer) = super::types::literal_integer(literal) => Self::constant(integer),
            K::Operation(operator, operands) if types.is_integer(value) => {
                let operands = operands.iter().map(|operand| self.term(operand, types)).collect::<Vec<_>>();

                match (operator, operands.as_slice()) {
                    (BoundOperator::Add, [operand]) => operand.clone(),
                    (BoundOperator::Subtract, [operand]) => self.add(&Self::constant(BigInt::ZERO), operand, -1),
                    (BoundOperator::Add, [left, right]) => self.add(left, right, 1),
                    (BoundOperator::Subtract, [left, right]) => self.add(left, right, -1),
                    (BoundOperator::BitwiseNot, _) => {
                        let range = types.operation_range(value);
                        let result = self.operation(*operator, operands);

                        match range.map(|range| (&range.minimum, &range.maximum)) {
                            // An unsigned type has no sign bit that could change.
                            Some((Some(minimum), Some(maximum))) if *minimum == BigInt::ZERO =>
                                self.operation(BoundOperator::BitwiseAnd, vec![result, Self::constant(maximum.clone())]),
                            Some(_) => result,
                            None => self.value(value, None),
                        }
                    }
                    _ => self.operation(*operator, operands),
                }
            }
            _ => self.value(value, types.range(value)),
        }
    }

    fn value(&mut self, value: &ExecutionCondition, range: Option<&Range>) -> Term {
        // The table outlives the question.
        let (part, new) = self.parts.insert(Part::Value(value.clone()));

        if new { self.ranges.push(range.cloned()); }

        Term { sum: self.part(part), constant: BigInt::ZERO }
    }

    /// Everything that follows from comparisons. Returns nothing when they contradict each other.
    pub(super) fn limits<'a>(
        &self,
        facts: impl Iterator<Item = (&'a Comparison, bool)>,
    ) -> Option<Limits> {
        let mut known = Limits::new(self.sums.len());

        for (comparison, holds) in facts {
            if let Some((left, right, limit)) = comparison.fact(holds) { known.add(left, right, limit); }
        }

        for (id, sum) in self.sums.keys().iter().enumerate() {
            if self.levels[id] == 0 && let [(part, _)] = sum.as_slice()
                && let Some(range) = &self.ranges[*part]
            {
                known.add_range(id, range);
            }
        }

        let highest = self.levels.iter().copied().max().unwrap_or(0);
        let shifts = if highest == 0 { Vec::new() } else { self.equal_differences() };

        for level in 0..=highest {
            let mut limits = known.clone();

            if !limits.is_possible() { return None; }

            let shifted = shifts.iter().filter_map(|pairs| {
                let least = pairs.iter().filter_map(|(left, right)| limits.between(*left, *right))
                    .reduce(|least, limit| if limit.is_below(&least) { limit } else { least })?;

                Some((pairs, least))
            }).collect::<Vec<_>>();

            let changed = !shifted.is_empty();

            for (pairs, least) in shifted {
                for (left, right) in pairs { limits.add(*left, *right, least.clone()); }
            }

            if changed && !limits.is_possible() { return None; }

            if level == highest { return Some(limits); }

            for id in (0..self.sums.len()).filter(|id| self.levels[*id] == level + 1) {
                if let Some(range) = self.range_of_parts(id, &mut limits) { known.add_range(id, &range); }
            }
        }

        unreachable!("the highest level returns")
    }

    /// Pairs of sums with the same difference. A limit for one pair is a limit for all of them.
    fn equal_differences(&self) -> Vec<Vec<(usize, usize)>> {
        let one = BigInt::from(1);
        let sums = self.sums.keys();
        let is_value = |sum: &Sum| sum.len() < 2 && sum.iter().all(|(_, factor)| *factor == one);
        let mut pairs = HashMap::<Sum, Vec<(usize, usize)>>::new();

        // Two single values have a difference of their own, so at least one pair contains a longer sum.
        for left in (0..sums.len()).filter(|id| !is_value(&sums[*id])) {
            for right in (0..sums.len()).filter(|right| *right < left || is_value(&sums[*right])) {
                for (left, right) in [(left, right), (right, left)] {
                    pairs.entry(difference(&sums[left], &sums[right])).or_default().push((left, right));
                }
            }
        }

        for (difference, pairs) in &mut pairs {
            let (positive, negative) = difference.iter().partition::<Vec<_>, _>(|(_, factor)| *factor > BigInt::ZERO);

            let [positive, negative] = [positive, negative].map(|parts| {
                parts.into_iter().map(|(part, factor)| (*part, factor.magnitude().clone().into())).collect::<Sum>()
            });

            if is_value(&positive) && is_value(&negative)
                && let Some(left) = self.sums.get(&positive) && let Some(right) = self.sums.get(&negative)
            {
                pairs.push((left, right));
            }
        }

        pairs.into_values().filter(|pairs| pairs.len() > 1).collect()
    }

    fn range_of_parts(&self, id: usize, limits: &mut Limits) -> Option<Range> {
        let sum = &self.sums.keys()[id];

        if let [(part, factor)] = sum.as_slice() && *factor == BigInt::from(1)
            && let Part::Operation(operator, operands) = &self.parts.keys()[*part]
        {
            let operands = operands.iter().map(|operand| limits.range(operand)).collect::<Vec<_>>();

            return operation_range(*operator, &operands);
        }

        let mut range = Range { minimum: Some(BigInt::ZERO), maximum: Some(BigInt::ZERO) };

        for (part, factor) in sum {
            let single = self.sums.get(&vec![(*part, BigInt::from(1))]).expect("each part of a sum is a value of its own");
            let mut part = limits.range(&Term { sum: single, constant: BigInt::ZERO });

            if *factor < BigInt::ZERO { std::mem::swap(&mut part.minimum, &mut part.maximum); }

            range.minimum = range.minimum.zip(part.minimum).map(|(sum, value)| sum + value * factor);
            range.maximum = range.maximum.zip(part.maximum).map(|(sum, value)| sum + value * factor);
        }

        Some(range)
    }
}

fn difference(left: &Sum, right: &Sum) -> Sum {
    let mut difference = left.iter().cloned().collect::<BTreeMap<_, _>>();

    for (part, count) in right { *difference.entry(*part).or_default() -= count; }

    difference.into_iter().filter(|(_, count)| *count != BigInt::ZERO).collect()
}

/// The known limits between sums. The limits of a chain are calculated when someone asks for them.
#[derive(Clone)]
pub(super) struct Limits {
    edges: Vec<Vec<(usize, Limit)>>,
    rows: HashMap<usize, Vec<Option<Limit>>>,
}

impl Limits {
    fn new(count: usize) -> Self { Self { edges: vec![Vec::new(); count], rows: HashMap::new() } }

    fn add(&mut self, left: usize, right: usize, limit: Limit) {
        self.rows.clear();

        match self.edges[left].iter_mut().find(|(other, _)| *other == right) {
            Some((_, known)) => if limit.is_below(known) { *known = limit; },
            None => self.edges[left].push((right, limit)),
        }
    }

    fn add_range(&mut self, id: usize, range: &Range) {
        // The table's range stays available for the other sums with this type.
        if let Some(maximum) = &range.maximum { self.add(id, 0, Limit::new(maximum.clone(), false)); }

        if let Some(minimum) = &range.minimum { self.add(0, id, Limit::new(-minimum, false)); }
    }

    /// Whether no chain leads back to its start with less than it began with.
    fn is_possible(&mut self) -> bool {
        let mut reached = vec![Limit::new(BigInt::ZERO, false); self.edges.len()];
        let mut pending = (0..self.edges.len()).collect::<Vec<_>>();
        let mut rounds = 0;

        while !pending.is_empty() {
            if rounds > self.edges.len() { return false; }

            let mut next = Vec::new();

            for from in pending {
                for (to, limit) in &self.edges[from] {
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

        let strict = self.edges.iter().enumerate().flat_map(|(from, edges)| edges.iter()
            .filter(|(_, limit)| limit.strict).map(move |(to, limit)| (from, *to, limit.clone()))).collect::<Vec<_>>();

        strict.into_iter().all(|(from, to, limit)| {
            from != to && self.between(to, from).is_none_or(|back| back.offset + limit.offset > BigInt::ZERO)
        })
    }

    /// The most by which `left` exceeds `right`.
    fn between(&mut self, left: usize, right: usize) -> Option<Limit> {
        let edges = &self.edges;

        self.rows.entry(left).or_insert_with(|| {
            let mut reached = vec![None; edges.len()];
            let mut pending = VecDeque::from([(left, Limit::new(BigInt::ZERO, false))]);

            while let Some((from, start)) = pending.pop_front() {
                if from != left && reached[from].as_ref().is_some_and(|reached: &Limit| *reached != start) { continue; }

                for (to, limit) in &edges[from] {
                    let candidate = start.plus(limit);

                    if reached[*to].as_ref().is_none_or(|known| candidate.is_below(known)) {
                        reached[*to] = Some(candidate.clone());

                        if *to != left { pending.push_back((*to, candidate)); }
                    }
                }
            }

            reached
        })[right].clone()
    }

    pub(super) fn range(&mut self, term: &Term) -> Range {
        let zero = || Some(Limit::new(BigInt::ZERO, false));
        let above = if term.sum == 0 { zero() } else { self.between(term.sum, 0) };
        let below = if term.sum == 0 { zero() } else { self.between(0, term.sum) };

        Range {
            minimum: below.map(|limit| &term.constant - limit.offset),
            maximum: above.map(|limit| limit.offset + &term.constant),
        }
    }

    pub(super) fn truth(&mut self, comparison: &Comparison) -> Option<bool> {
        let Comparison { left, right, limit, strict, integer } = comparison;
        let same = || Limit::new(BigInt::ZERO, false);
        let limit = Limit::new(limit.clone(), *strict);

        // A number that isn't an integer is only known to equal itself when it isn't NaN.
        let forward = self.between(*left, *right).or_else(|| (*integer && left == right).then(same));

        if forward.is_some_and(|known| !limit.is_below(&known)) { return Some(true); }

        let backward = self.between(*right, *left).or_else(|| (*integer && left == right).then(same))?;
        let sum = backward.offset + &limit.offset;

        (sum < BigInt::ZERO || sum == BigInt::ZERO && (backward.strict || limit.strict)).then_some(false)
    }

    /// Whether two integers are equal.
    pub(super) fn equal(&mut self, left: &Term, right: &Term) -> bool {
        if left.sum == right.sum { return left.constant == right.constant; }

        let difference = &right.constant - &left.constant;

        self.between(left.sum, right.sum).is_some_and(|limit| limit.offset <= difference)
            && self.between(right.sum, left.sum).is_some_and(|limit| limit.offset <= -difference)
    }
}
