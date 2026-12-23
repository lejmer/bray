//! Why the cycles of a body end.

use std::collections::{BTreeMap, BTreeSet};

use bray_base::strongly_connected_components;
use bray_bound_tree::{BoundOperator, StorageProjection};
use bray_ir::MirBlockId;
use bray_symbols::TypeData;
use num_bigint::BigInt;

use super::find::{BodyPremises, Fact, KnownFacts};
use super::merges::replace;
use super::paths::MetValues;
use super::promises::compare;
use crate::flow::promises::{Cycle, cycles_among};
use crate::execution_guarantees::Facts;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// An edge between two blocks.
type Edge = (MirBlockId, MirBlockId);

/// Something that can't get smaller forever. It is stated over the values at the start of a cycle.
enum Measure {
    /// How far `from` is below `to`. It can only get smaller a limited number of times while `from <= to` holds.
    Distance {
        from: ExecutionCondition,
        to: ExecutionCondition,
    },
    /// A whole number that is never negative.
    Amount(ExecutionCondition),
    /// A value that contains the next one.
    Whole(ExecutionCondition),
    /// How many elements a cursor that ends can still return. Only its own `next` changes the cursor in the cycle, so
    /// the number never gets larger. Each condition says that a call of `next` returned an element.
    Elements(Vec<ExecutionCondition>),
}

/// A way around a cycle, from its start back to it.
struct Turn {
    /// The last edge, and an edge on the way when the turn takes a certain one.
    edges: Vec<Edge>,
    facts: Facts,
    /// What the names at the start stand for when the next turn starts.
    next: Vec<(ExecutionCondition, ExecutionCondition)>,
    /// What the values that the turn calculates were calculated from.
    results: CalculatedFrom,
}

/// Shows that a cycle ends by finding what gets smaller in it.
///
/// Every endless way through a cycle passes its start again and again, or leaves the start behind and stays in a smaller
/// cycle. A measure that no turn makes larger can only get smaller a limited number of times. The edges where it always
/// does can then be left out, and the cycles that remain need a measure of their own. Only the turns that another one
/// follows count, because a way that leaves the cycle isn't endless.
pub(super) struct CycleSearch<'a, 'body> {
    premises: &'a BodyPremises<'body>,
    known: &'a KnownFacts,
    /// What holds when the body starts, next to what the body itself requires.
    entry: &'a [ExecutionCondition],
    /// What would have shown that some turn makes a measure smaller.
    pub(super) unproven: Vec<ExecutionCondition>,
}

impl<'a, 'body> CycleSearch<'a, 'body> {
    pub(super) fn new(
        premises: &'a BodyPremises<'body>,
        known: &'a KnownFacts,
        entry: &'a [ExecutionCondition],
    ) -> Self {
        Self { premises, known, entry, unproven: Vec::new() }
    }

    /// Returns where a cycle starts that nothing shows to end, if there is one.
    pub(super) fn endless(&mut self, cycle: &Cycle) -> Option<MirBlockId> {
        let mut pending = vec![cycle.clone()];

        while let Some(mut cycle) = pending.pop() {
            let start = self.premises.facts.first(cycle.keys().copied());
            let shrinking = self.shrinking_edges(start, &cycle);

            if shrinking.is_empty() {
                return Some(start);
            }

            for (from, to) in shrinking {
                cycle
                    .get_mut(&from)
                    .expect("an edge of a cycle leaves one of its blocks")
                    .retain(|target| *target != to);
            }

            pending.extend(cycles_among(&cycle));
        }

        None
    }

    /// Returns edges of a cycle that control takes a limited number of times, because some measure gets smaller in every
    /// turn that takes them and larger in none.
    fn shrinking_edges(&mut self, start: MirBlockId, cycle: &Cycle) -> BTreeSet<Edge> {
        let facts = self.premises.facts;

        if !cycle.keys().all(|block| facts.dominates(start, *block)) {
            return BTreeSet::new();
        }

        let choices = self.choices(start, cycle);
        let mut turns = self.turns(start, cycle, &choices, None);

        for measure in self.measures(start, cycle, &turns) {
            let is_kept = turns.iter_mut().all(|turn| {
                let alternatives = measure.keeps(turn);

                self.shows(turn, alternatives)
            });

            if !is_kept {
                continue;
            }

            let mut shrinking = self.shrinking(&mut turns, &measure);

            // A turn can take different ways, and only some of them may make the measure smaller.
            if shrinking.is_empty() {
                for (block, sources) in choices.iter().filter(|(_, sources)| sources.len() > 1) {
                    for source in sources {
                        let edge = (*source, *block);

                        let mut turns = self.turns(start, cycle, &choices, Some(edge));

                        if self.shrinking(&mut turns, &measure).contains(&edge) {
                            shrinking.insert(edge);
                        }
                    }
                }
            }

            if !shrinking.is_empty() {
                return shrinking;
            }
        }

        BTreeSet::new()
    }

    /// Returns the last edges of some turns, and the edges that they take on the way, where every turn makes a measure
    /// smaller.
    fn shrinking(&mut self, turns: &mut [Turn], measure: &Measure) -> BTreeSet<Edge> {
        let mut edges = turns
            .iter()
            .flat_map(|turn| turn.edges.iter().copied())
            .collect::<BTreeSet<_>>();

        for turn in turns {
            let alternatives = measure.shrinks(turn);

            if !self.shows(turn, alternatives) {
                turn.edges.iter().for_each(|edge| {
                    edges.remove(edge);
                });
            }
        }

        edges
    }

    /// Whether what holds in a turn shows all the conditions of some alternative. A turn that can't happen shows
    /// everything.
    fn shows(&mut self, turn: &mut Turn, alternatives: Vec<Vec<ExecutionCondition>>) -> bool {
        let premises = self.premises;

        if turn.facts.contradict(&premises.groups) {
            return true;
        }

        let mut missing = Vec::new();

        for conditions in alternatives {
            let unproven = conditions
                .into_iter()
                .filter(|condition| !premises.prove(&mut turn.facts, condition))
                .collect::<Vec<_>>();

            if unproven.is_empty() {
                return true;
            }

            missing.extend(unproven);
        }

        self.unproven.extend(missing);

        false
    }

    /// Returns the blocks where the ways through a turn meet, with the blocks in the cycle that lead to each. A turn
    /// passes each of them once at most.
    fn choices(&mut self, start: MirBlockId, cycle: &Cycle) -> BTreeMap<MirBlockId, Vec<MirBlockId>> {
        let successors = |block| {
            cycle
                .get(&block)
                .into_iter()
                .flatten()
                .copied()
                .filter(|target| *target != start)
        };

        let repeated = strongly_connected_components(cycle.keys().copied(), successors)
            .into_iter()
            .filter(|members| members.len() > 1 || successors(members[0]).any(|target| target == members[0]))
            .flatten()
            .collect::<BTreeSet<_>>();

        let mut choices = BTreeMap::new();

        for block in cycle.keys().copied() {
            if block == start || repeated.contains(&block) || self.premises.facts.entry_count(block) < 2 {
                continue;
            }

            let Some(met) = self.premises.met_edges(block) else {
                continue;
            };

            let sources = met
                .iter()
                .map(|(from, _)| *from)
                .filter(|from| cycle.get(from).is_some_and(|targets| targets.contains(&block)))
                .collect::<Vec<_>>();

            // Two edges from one block can't be told apart.
            if sources.iter().collect::<BTreeSet<_>>().len() == sources.len() {
                choices.insert(block, sources);
            }
        }

        choices
    }

    /// Returns the turns of a cycle by their last edge, all of them or those that take an edge on the way. There are none
    /// when some turn that takes the edge can end without it.
    fn turns(
        &mut self,
        start: MirBlockId,
        cycle: &Cycle,
        choices: &BTreeMap<MirBlockId, Vec<MirBlockId>>,
        through: Option<Edge>,
    ) -> Vec<Turn> {
        let facts = self.premises.facts;

        let Some(met) = self.premises.met_edges(start) else {
            return Vec::new();
        };

        let follows = self.start_conditions(start, cycle);
        let mut turns = Vec::new();

        for (from, values) in &*met {
            if !cycle.get(from).is_some_and(|targets| targets.contains(&start)) {
                continue;
            }

            // Where ways meet that only one is left of, the turn takes that one.
            let mut taken = choices
                .iter()
                .filter(|(block, sources)| sources.len() == 1 && facts.dominates(**block, *from))
                .map(|(block, sources)| (sources[0], *block))
                .collect::<Vec<_>>();

            if let Some(edge) = through {
                if !leads_to(cycle, edge.1, *from, start) {
                    continue;
                }

                if !facts.dominates(edge.1, *from) {
                    return Vec::new();
                }

                taken.push(edge);
            }

            // What a later block meets with can speak of what an earlier one did.
            taken.sort_unstable_by_key(|(_, block)| std::cmp::Reverse(facts.position(*block)));

            let mut turn = self.turn((*from, start), values, &taken, through);

            for (condition, holds) in &follows {
                let condition = at(condition, &turn.next);

                if !condition.contains_unknown() {
                    self.premises.add(&mut turn.facts, &(condition, *holds));
                }
            }

            turns.push(turn);
        }

        turns
    }

    /// Returns what holds in the values at the start of a cycle when control goes on from there within the cycle.
    fn start_conditions(&self, start: MirBlockId, cycle: &Cycle) -> Vec<Fact> {
        let [inside] = cycle[&start][..] else {
            return Vec::new();
        };

        let results = self.results(start, inside);

        self.premises
            .edge_facts(start, inside)
            .into_iter()
            .filter_map(|(condition, holds)| {
                let condition = results.follow_to(condition, &|condition| self.exists_at(condition, start))?;

                Some((condition, holds))
            })
            .collect()
    }

    /// Whether the values that a condition names exist where a cycle starts.
    fn exists_at(&self, condition: &ExecutionCondition, start: MirBlockId) -> bool {
        let met = self.premises.met_edges(start);

        let is_met = |term: &ExecutionCondition| {
            met.iter()
                .flat_map(|edges| edges.iter())
                .any(|(_, values)| values.iter().any(|(name, _)| name == term))
        };

        condition
            .observations()
            .filter(|term| matches!(term.kind(), ExecutionConditionKind::BodyValue(..)))
            .all(|term| is_met(term) || self.premises.exists_before(term, start))
    }

    fn turn(&mut self, last: Edge, values: &MetValues, taken: &[Edge], through: Option<Edge>) -> Turn {
        let premises = self.premises;
        let mut facts = premises.after_edge(self.known, last.0, last.1);
        let mut next = values.to_vec();

        for condition in self.entry {
            premises.held(condition).for_each(|fact| premises.add(&mut facts, &fact));
        }

        for (from, block) in taken {
            let met = self
                .premises
                .met_edges(*block)
                .expect("a block where ways meet knows its edges");

            let (_, values) = met
                .iter()
                .find(|(source, _)| source == from)
                .expect("an edge comes from a source");

            premises.add_after_edge(self.known, *from, *block, &mut facts);

            for (name, value) in values {
                if premises.groups.types().range(name).is_some() && !value.contains_unknown() {
                    let equal = compare(BoundOperator::Equal, name.clone(), value.clone());

                    premises.add(&mut facts, &(equal, true));
                }
            }

            for (_, value) in &mut next {
                *value = at(value, values);
            }
        }

        Turn {
            edges: through.into_iter().chain([last]).collect(),
            facts,
            next,
            results: self.results(last.0, last.1),
        }
    }

    /// Returns what could get smaller in some turns: the elements that cursors have left, what the conditions of the
    /// cycle compare, and the values that the turns change.
    fn measures(&self, start: MirBlockId, cycle: &Cycle, turns: &[Turn]) -> Vec<Measure> {
        let premises = self.premises;
        let mut names = Vec::new();

        for (name, value) in turns.iter().flat_map(|turn| &turn.next) {
            if name != value && !names.contains(&name) {
                names.push(name);
            }
        }

        let exists = |condition: &ExecutionCondition| self.exists_at(condition, start);

        let blocks = cycle.keys().copied().collect::<Vec<_>>();

        let mut measures = premises
            .held_cursors(&blocks)
            .iter()
            .map(|cursor| Measure::Elements(premises.elements_taken(cursor)))
            .collect::<Vec<_>>();

        for (from, targets) in cycle {
            for to in targets {
                let mut compared = Vec::new();

                for fact in premises.edge_facts(*from, *to) {
                    add_comparisons(&fact, &mut compared);
                }

                let mut results = None;

                for (low, high) in compared {
                    if !premises.groups.types().is_integer(&low) || !premises.groups.types().is_integer(&high) {
                        continue;
                    }

                    // The condition can speak of what the turn calculates, such as a length.
                    let results = results.get_or_insert_with(|| self.results(*from, *to));

                    let (Some(from), Some(to)) = (results.follow_to(low, &exists), results.follow_to(high, &exists))
                    else {
                        continue;
                    };

                    if from.observations().chain(to.observations()).any(|term| names.contains(&term)) {
                        measures.push(Measure::Distance { from, to });
                    }
                }
            }
        }

        for name in names {
            let ExecutionConditionKind::BodyValue(_, ty) = name.kind() else {
                continue;
            };

            let types = premises.groups.types();

            if let Some(range) = types.range(name) {
                if range.minimum == Some(BigInt::ZERO) {
                    measures.push(Measure::Amount(name.clone()));
                }

                continue;
            }

            if matches!(premises.constants.type_data(*ty), TypeData::Slice(_)) {
                measures.extend(premises.length(name, *ty).map(Measure::Amount));
            }

            measures.push(Measure::Whole(name.clone()));
        }

        measures
    }

    /// Returns what the names known on an edge were calculated from.
    fn results(&self, from: MirBlockId, to: MirBlockId) -> CalculatedFrom {
        let mut results = CalculatedFrom::default();

        self.premises
            .visit_edge_facts(&self.known.blocks, from, to, &mut |fact: &Fact| results.add(fact));

        results
    }
}

impl Measure {
    /// Returns what shows that a turn doesn't make the measure larger. Each alternative is enough.
    fn keeps(&self, turn: &Turn) -> Vec<Vec<ExecutionCondition>> {
        match self {
            Self::Distance { from, to } => {
                Distances::of(from, to, turn).changes(BoundOperator::LessEqual, &turn.results)
            }
            Self::Amount(value) => vec![vec![compare(
                BoundOperator::LessEqual,
                at(value, &turn.next),
                value.clone(),
            )]],
            Self::Whole(value) => {
                let next = at(value, &turn.next);

                (next == *value || is_part(&next, value)).then(Vec::new).into_iter().collect()
            }
            Self::Elements(_) => vec![Vec::new()],
        }
    }

    /// Returns what shows that a turn makes the measure smaller. Each alternative is enough.
    fn shrinks(&self, turn: &Turn) -> Vec<Vec<ExecutionCondition>> {
        match self {
            Self::Distance { from, to } => {
                let is_left = compare(BoundOperator::LessEqual, from.clone(), to.clone());
                let mut alternatives = Distances::of(from, to, turn).changes(BoundOperator::Less, &turn.results);

                for conditions in &mut alternatives {
                    conditions.push(is_left.clone());
                }

                alternatives
            }
            Self::Amount(value) => vec![vec![compare(
                BoundOperator::Less,
                at(value, &turn.next),
                value.clone(),
            )]],
            Self::Whole(value) => is_part(&at(value, &turn.next), value).then(Vec::new).into_iter().collect(),
            Self::Elements(taken) => taken.iter().map(|taken| vec![taken.clone()]).collect(),
        }
    }
}

/// The two ends of a distance before and after something that may change them.
pub(super) struct Distances {
    pub(super) from: [ExecutionCondition; 2],
    pub(super) to: [ExecutionCondition; 2],
}

impl Distances {
    fn of(from: &ExecutionCondition, to: &ExecutionCondition, turn: &Turn) -> Self {
        Self {
            from: [from.clone(), at(from, &turn.next)],
            to: [to.clone(), at(to, &turn.next)],
        }
    }

    /// Returns what shows that the distance afterwards compares to the one before in this way. Each alternative is
    /// enough.
    fn changes(&self, operator: BoundOperator, results: &CalculatedFrom) -> Vec<Vec<ExecutionCondition>> {
        let mut alternatives = self.towards_each_other(operator);

        alternatives.push(vec![self.by_amounts(operator, results)]);

        alternatives
    }

    /// Returns what shows it when each end moves only towards the other one.
    pub(super) fn towards_each_other(&self, operator: BoundOperator) -> Vec<Vec<ExecutionCondition>> {
        let Self { from: [from, next_from], to: [to, next_to] } = self;

        let grows = |operator| compare(operator, from.clone(), next_from.clone());
        let shrinks = |operator| compare(operator, next_to.clone(), to.clone());

        let mut alternatives = vec![vec![grows(operator), shrinks(BoundOperator::LessEqual)]];

        if operator == BoundOperator::Less {
            alternatives.push(vec![grows(BoundOperator::LessEqual), shrinks(operator)]);
        }

        alternatives
    }

    /// Returns what shows it when both ends move by known amounts, which only show in what the new values were calculated
    /// from.
    pub(super) fn by_amounts(&self, operator: BoundOperator, results: &CalculatedFrom) -> ExecutionCondition {
        let distance = |position: usize| {
            let ends = vec![
                results.follow(&self.to[position]),
                results.follow(&self.from[position]),
            ];

            ExecutionCondition::operation(BoundOperator::Subtract, ends)
        };

        compare(operator, distance(1), distance(0))
    }
}

/// What the names that a body calculates were calculated from.
#[derive(Default)]
pub(super) struct CalculatedFrom(Vec<(ExecutionCondition, ExecutionCondition)>);

impl CalculatedFrom {
    /// Adds what a fact says about it.
    pub(super) fn add(&mut self, (condition, holds): &Fact) {
        let ExecutionConditionKind::ValueAlias(left, right) = condition.kind() else {
            return;
        };

        let is_name = |term: &ExecutionCondition| matches!(term.kind(), ExecutionConditionKind::BodyValue(..));

        match (is_name(left), is_name(right)) {
            (true, false) if *holds => self.0.push((left.as_ref().clone(), right.as_ref().clone())),
            (false, true) if *holds => self.0.push((right.as_ref().clone(), left.as_ref().clone())),
            _ => {}
        }
    }

    /// Returns a term with each calculated value in it replaced by what it was calculated from.
    pub(super) fn follow(&self, term: &ExecutionCondition) -> ExecutionCondition {
        self.follow_until(term.clone(), &|_| false).0
    }

    /// Returns a term over values that exist when a cycle starts, or `None` when it needs others.
    fn follow_to(
        &self,
        term: ExecutionCondition,
        exists: &impl Fn(&ExecutionCondition) -> bool,
    ) -> Option<ExecutionCondition> {
        let (term, is_found) = self.follow_until(term, exists);

        is_found.then_some(term)
    }

    /// Follows a term until `is_enough` accepts it, or until nothing in it was calculated. Every value was calculated from
    /// earlier ones, so there are no more steps than values.
    fn follow_until(
        &self,
        mut term: ExecutionCondition,
        is_enough: &impl Fn(&ExecutionCondition) -> bool,
    ) -> (ExecutionCondition, bool) {
        for _ in 0..=self.0.len() {
            if is_enough(&term) {
                return (term, true);
            }

            let next = replace(&term, &|term| {
                self.0
                    .iter()
                    .find(|(name, _)| name == term && !is_enough(name))
                    .map(|(_, result)| result.clone())
            });

            if next == term {
                break;
            }

            term = next;
        }

        (term, false)
    }
}

/// Returns a term with what the names in it stand for on an edge.
fn at(term: &ExecutionCondition, values: &MetValues) -> ExecutionCondition {
    replace(term, &|term| {
        values.iter().find(|(name, _)| name == term).map(|(_, value)| value.clone())
    })
}

/// Whether a value lies inside another one. What a raw pointer leads to doesn't.
pub(super) fn is_part(mut value: &ExecutionCondition, whole: &ExecutionCondition) -> bool {
    let mut is_smaller = false;

    while value != whole {
        value = match value.kind() {
            ExecutionConditionKind::Projection(projection, _) if projection.is_raw_place() => return false,
            // A present nullable value holds nothing but its contents.
            ExecutionConditionKind::Projection(StorageProjection::NullableValue, inner)
            | ExecutionConditionKind::Present(inner) => inner,
            ExecutionConditionKind::Projection(_, inner) | ExecutionConditionKind::Element(inner, _) => {
                is_smaller = true;

                inner
            }
            _ => return false,
        };
    }

    is_smaller
}

/// Adds the pairs of values that a condition orders, with the lower one first.
fn add_comparisons((condition, holds): &Fact, compared: &mut Vec<(ExecutionCondition, ExecutionCondition)>) {
    let ExecutionConditionKind::Operation(operator, operands) = condition.kind() else {
        return;
    };

    let (low, high) = match (operator, holds) {
        (BoundOperator::LogicalAnd, true) | (BoundOperator::LogicalOr, false) => {
            for operand in operands.iter() {
                add_comparisons(&(operand.clone(), *holds), compared);
            }

            return;
        }
        (BoundOperator::LogicalNot, _) => return add_comparisons(&(operands[0].clone(), !holds), compared),
        (BoundOperator::Less | BoundOperator::LessEqual, true)
        | (BoundOperator::Greater | BoundOperator::GreaterEqual, false) => (0, 1),
        (BoundOperator::Less | BoundOperator::LessEqual, false)
        | (BoundOperator::Greater | BoundOperator::GreaterEqual, true) => (1, 0),
        _ => return,
    };

    compared.push((operands[low].clone(), operands[high].clone()));
}

/// Whether control can get from one block of a cycle to another without passing its start.
fn leads_to(cycle: &Cycle, from: MirBlockId, to: MirBlockId, start: MirBlockId) -> bool {
    let mut seen = BTreeSet::from([from]);
    let mut pending = vec![from];

    while let Some(block) = pending.pop() {
        if block == to {
            return true;
        }

        for target in cycle.get(&block).into_iter().flatten() {
            if *target != start && seen.insert(*target) {
                pending.push(*target);
            }
        }
    }

    false
}
