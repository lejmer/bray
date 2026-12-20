//! Why the cycles of a body end.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use bray_base::strongly_connected_components;
use bray_bound_tree::{BoundOperator, StorageProjection};
use bray_ir::MirBlockId;
use bray_symbols::TypeData;
use num_bigint::BigInt;

use super::find::{BodyPremises, Fact, KnownFacts};
use super::merges::replace;
use super::paths::{MetEdge, MetValues};
use super::promises::compare;
use crate::body::promises::{Cycle, remaining_cycles};
use crate::execution_guarantees::Facts;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// An edge between two blocks.
type Edge = (MirBlockId, MirBlockId);

/// Something that can't get smaller forever. It is stated over the values at the start of a cycle.
enum Measure {
    /// How much `from` can still grow while `from <= to` holds and nothing changes `to`.
    Distance {
        from: ExecutionCondition,
        to: ExecutionCondition,
    },
    /// A whole number that is never negative.
    Amount(ExecutionCondition),
    /// A value that contains the next one.
    Whole(ExecutionCondition),
}

/// A way around a cycle, from its start back to it.
struct Turn {
    /// The last edge, and an edge on the way when the turn takes a certain one.
    edges: Vec<Edge>,
    facts: Facts,
    /// What the names at the start stand for when the next turn starts.
    next: Vec<(ExecutionCondition, ExecutionCondition)>,
}

/// Shows that a cycle ends by finding what gets smaller in it.
///
/// Every endless way through a cycle passes its start again and again, or leaves the start behind and stays in a smaller
/// cycle. A measure that no turn makes larger can only get smaller a limited number of times. The edges where it always
/// does can then be left out, and the cycles that remain need a measure of their own.
pub(super) struct CycleSearch<'a, 'body> {
    premises: &'a BodyPremises<'body>,
    known: &'a KnownFacts,
    /// What holds when the body starts, next to what the body itself requires.
    entry: &'a [ExecutionCondition],
    met: BTreeMap<MirBlockId, Option<Rc<[MetEdge]>>>,
    /// What would have shown that some turn makes a measure smaller.
    pub(super) unproven: Vec<ExecutionCondition>,
}

impl<'a, 'body> CycleSearch<'a, 'body> {
    pub(super) fn new(
        premises: &'a BodyPremises<'body>,
        known: &'a KnownFacts,
        entry: &'a [ExecutionCondition],
    ) -> Self {
        Self {
            premises,
            known,
            entry,
            met: BTreeMap::new(),
            unproven: Vec::new(),
        }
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

            pending.extend(remaining_cycles(self.premises.unit, cycle));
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
                let conditions = measure.keeps(turn);

                self.shows(turn, conditions)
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
            let conditions = measure.shrinks(turn);

            if !self.shows(turn, conditions) {
                turn.edges.iter().for_each(|edge| {
                    edges.remove(edge);
                });
            }
        }

        edges
    }

    /// Whether what holds in a turn shows some conditions. A turn that can't happen shows everything.
    fn shows(&mut self, turn: &mut Turn, conditions: Option<Vec<ExecutionCondition>>) -> bool {
        let premises = self.premises;

        if turn.facts.contradict(&premises.groups) {
            return true;
        }

        let Some(conditions) = conditions else {
            return false;
        };

        let unproven = conditions
            .into_iter()
            .filter(|condition| !premises.prove(&mut turn.facts, condition))
            .collect::<Vec<_>>();

        let is_shown = unproven.is_empty();

        self.unproven.extend(unproven);

        is_shown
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

            let Some(met) = self.met(block) else {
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

        let Some(met) = self.met(start) else {
            return Vec::new();
        };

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

            turns.push(self.turn((*from, start), values, &taken, through));
        }

        turns
    }

    fn turn(&mut self, last: Edge, values: &MetValues, taken: &[Edge], through: Option<Edge>) -> Turn {
        let premises = self.premises;
        let mut facts = premises.after_edge(self.known, last.0, last.1);
        let mut next = values.to_vec();

        for condition in self.entry {
            premises.held(condition).for_each(|fact| premises.add(&mut facts, &fact));
        }

        for (from, block) in taken {
            let met = self.met(*block).expect("a block where ways meet knows its edges");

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
        }
    }

    /// Returns what could get smaller in some turns: what the conditions of the cycle compare, and the values that the
    /// turns change.
    fn measures(&self, start: MirBlockId, cycle: &Cycle, turns: &[Turn]) -> Vec<Measure> {
        let premises = self.premises;
        let mut names = Vec::new();

        for (name, value) in turns.iter().flat_map(|turn| &turn.next) {
            if name != value && !names.contains(&name) {
                names.push(name);
            }
        }

        let is_met =
            |term: &ExecutionCondition| turns.iter().any(|turn| turn.next.iter().any(|(name, _)| name == term));

        let exists = |condition: &ExecutionCondition| {
            condition
                .observations()
                .filter(|term| matches!(term.kind(), ExecutionConditionKind::BodyValue(..)))
                .all(|term| is_met(term) || premises.exists_before(term, start))
        };

        let mut measures = Vec::new();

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

                    let (Some(from), Some(to)) = (stated(low, results, &exists), stated(high, results, &exists)) else {
                        continue;
                    };

                    if from.observations().any(|term| names.contains(&term)) {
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
    fn results(&self, from: MirBlockId, to: MirBlockId) -> Vec<(ExecutionCondition, ExecutionCondition)> {
        let mut results = Vec::new();

        self.premises
            .visit_edge_facts(&self.known.blocks, from, to, &mut |(condition, holds): &Fact| {
                let ExecutionConditionKind::ValueAlias(left, right) = condition.kind() else {
                    return;
                };

                let is_name = |term: &ExecutionCondition| matches!(term.kind(), ExecutionConditionKind::BodyValue(..));

                match (is_name(left), is_name(right)) {
                    (true, false) if *holds => results.push((left.as_ref().clone(), right.as_ref().clone())),
                    (false, true) if *holds => results.push((right.as_ref().clone(), left.as_ref().clone())),
                    _ => {}
                }
            });

        results
    }

    fn met(&mut self, block: MirBlockId) -> Option<Rc<[MetEdge]>> {
        let premises = self.premises;

        self.met
            .entry(block)
            .or_insert_with(|| premises.met_edges(block).map(Rc::from))
            .clone()
    }
}

impl Measure {
    /// Returns what shows that a turn doesn't make the measure larger, if anything could.
    fn keeps(&self, turn: &Turn) -> Option<Vec<ExecutionCondition>> {
        match self {
            Self::Distance { from, to } => {
                let mut conditions = unchanged(to, turn);

                conditions.push(compare(BoundOperator::LessEqual, from.clone(), at(from, &turn.next)));

                Some(conditions)
            }
            Self::Amount(value) => Some(vec![compare(
                BoundOperator::LessEqual,
                at(value, &turn.next),
                value.clone(),
            )]),
            Self::Whole(value) => {
                let next = at(value, &turn.next);

                (next == *value || is_part(&next, value)).then(Vec::new)
            }
        }
    }

    /// Returns what shows that a turn makes the measure smaller, if anything could.
    fn shrinks(&self, turn: &Turn) -> Option<Vec<ExecutionCondition>> {
        match self {
            Self::Distance { from, to } => {
                let mut conditions = unchanged(to, turn);

                conditions.push(compare(BoundOperator::LessEqual, from.clone(), to.clone()));
                conditions.push(compare(BoundOperator::Less, from.clone(), at(from, &turn.next)));

                Some(conditions)
            }
            Self::Amount(value) => Some(vec![compare(
                BoundOperator::Less,
                at(value, &turn.next),
                value.clone(),
            )]),
            Self::Whole(value) => is_part(&at(value, &turn.next), value).then(Vec::new),
        }
    }
}

/// Returns a term with what the names in it stand for on an edge.
fn at(term: &ExecutionCondition, values: &MetValues) -> ExecutionCondition {
    replace(term, &|term| {
        values.iter().find(|(name, _)| name == term).map(|(_, value)| value.clone())
    })
}

/// Returns what shows that a turn doesn't change a term.
fn unchanged(term: &ExecutionCondition, turn: &Turn) -> Vec<ExecutionCondition> {
    let next = at(term, &turn.next);

    if next == *term {
        Vec::new()
    } else {
        vec![compare(BoundOperator::Equal, next, term.clone())]
    }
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

/// Returns a condition over values that exist when a cycle starts, or `None` when it needs others. Every result was
/// calculated from earlier ones, so there are no more steps than results.
fn stated(
    mut condition: ExecutionCondition,
    results: &[(ExecutionCondition, ExecutionCondition)],
    exists: &impl Fn(&ExecutionCondition) -> bool,
) -> Option<ExecutionCondition> {
    for _ in 0..=results.len() {
        if exists(&condition) {
            return Some(condition);
        }

        let next = replace(&condition, &|term| {
            results
                .iter()
                .find(|(name, _)| name == term && !exists(name))
                .map(|(_, result)| result.clone())
        });

        if next == condition {
            break;
        }

        condition = next;
    }

    None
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
