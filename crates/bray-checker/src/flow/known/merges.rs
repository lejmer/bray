use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use bray_bound_tree::{BoundOperator, StorageProjection};
use bray_ir::MirBlockId;
use bray_symbols::{SemanticValueStoreError, UnionVariantSymbolId};

use super::cycles::CalculatedFrom;
use super::find::{BlockFacts, BodyPremises, Fact, KnownFacts};
use super::paths::{MetValues, equal_names, not};
use super::promises::compare;
use crate::execution_guarantees::Facts;
use crate::flow::facts::block_index;
use crate::flow::terms::{BodyValueName, MetEdge};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What holds at each block where paths meet, because every path establishes it.
pub(super) type KeptFacts = BTreeMap<usize, Vec<Fact>>;

/// A block where paths meet.
struct Merge {
    block: MirBlockId,
    edges: Rc<[MetEdge]>,
    starts_loop: bool,
}

impl BodyPremises<'_> {
    /// Finds the facts of some blocks again with what their merges keep, to prove conditions that `known` doesn't prove.
    /// `blocks` has every block that leads to one of them, in order. Nothing else matters to what is known there.
    ///
    /// A merge keeps a condition that every path to it establishes, whatever each path knows about it. For the start of
    /// a loop, those are the entry and, where the condition held at the start, every path back. The search assumes every
    /// candidate at first. It drops those that some path doesn't establish until the rest establish each other.
    ///
    /// What a merge needs of a path is a goal for the merges before it, so a value that comes out of nested branches
    /// keeps what each of them establishes. The merges after the loop starts go from the last to the first.
    ///
    /// `open` returns the goals that some facts leave unproven. Only for those does the search try how the integers that
    /// change in a loop compare to what they were before it.
    pub(in crate::flow) fn find_with_merges(
        &self,
        blocks: &[MirBlockId],
        known: KnownFacts,
        goals: &[ExecutionCondition],
        mut open: impl FnMut(&KnownFacts) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError>,
    ) -> Result<KnownFacts, SemanticValueStoreError> {
        let merges = blocks
            .iter()
            .filter(|block| self.facts.entry_count(**block) > 1)
            .filter_map(|block| {
                Some(Merge {
                    block: *block,
                    edges: self.met_edges(*block)?,
                    starts_loop: self.starts_loop(*block),
                })
            })
            .collect::<Vec<_>>();

        let found = self.find_keeping_goals(blocks, &merges, known.clone(), goals.to_vec(), HashMap::new())?;
        let bounds = self.integer_bounds(&known, &merges, &open(&found)?);

        if bounds.is_empty() {
            return Ok(found);
        }

        self.find_keeping_goals(blocks, &merges, known, goals.to_vec(), bounds)
    }

    /// Finds the facts of some blocks again with what their merges keep of some goals and of the bounds of some loops.
    fn find_keeping_goals(
        &self,
        blocks: &[MirBlockId],
        merges: &[Merge],
        known: KnownFacts,
        mut goals: Vec<ExecutionCondition>,
        mut bounds: HashMap<MirBlockId, Vec<ExecutionCondition>>,
    ) -> Result<KnownFacts, SemanticValueStoreError> {
        // The results of expressions that paths meet with, which a value on a path to a later merge can be. A variable
        // keeps its own name at each merge, and what a merge keeps for it comes from the goals already.
        let met = merges
            .iter()
            .flat_map(|merge| merge.edges.iter().flat_map(|(_, values)| values.iter().map(|(name, _)| name)))
            .filter(|name| matches!(name.kind(), ExecutionConditionKind::BodyValue(BodyValueName::Value(_), _)))
            .cloned()
            .collect::<HashSet<_>>();

        let mut kept = KeptFacts::new();
        let mut tried = HashMap::new();

        // What holds where a loop starts is also what the merges inside the loop have to keep.
        let (loops, others) = merges.iter().partition::<Vec<_>, _>(|merge| merge.starts_loop);

        // A merge that drops a candidate comes before those that needed it, except around a loop.
        let in_order = others.iter().chain(loops.iter().rev()).copied().collect::<Vec<_>>();

        for merge in loops.into_iter().chain(others.into_iter().rev()) {
            let mut candidates = Candidates::default();

            for goal in &goals {
                self.add_goal(merge, goal, &mut candidates);
            }

            goals.extend(on_edges(merge, &candidates.facts, &met));

            if merge.starts_loop {
                self.add_entry_facts(&known, merge, &mut candidates);

                for bound in bounds.remove(&merge.block).into_iter().flatten() {
                    self.add_candidate(merge, bound, true, &mut candidates);
                }

                for (fact, _) in candidates.facts.iter().filter(|(_, holds)| *holds) {
                    goals.push(fact.clone());

                    // What the loop says about each element, the merges inside of it establish for the one of the round.
                    goals.extend(
                        merge
                            .edges
                            .iter()
                            .filter_map(|(_, values)| on_edge(fact, values.iter()).of_round(fact)),
                    );
                }
            }

            if !candidates.facts.is_empty() {
                kept.insert(block_index(merge.block), candidates.facts);
                tried.insert(merge.block, candidates.seen);
            }
        }

        let mut known = known;

        while !kept.is_empty() {
            known = self.find_keeping(blocks, &kept, None)?;

            let mut dropped = false;

            for merge in &in_order {
                let Some(candidates) = kept.get_mut(&block_index(merge.block)) else {
                    continue;
                };

                let mut established = vec![true; candidates.len()];

                // One edge after the other, because the solver has to learn the facts of an edge anew each time that a
                // question about another edge comes in between.
                for (from, values) in merge.edges.iter() {
                    let mut facts = self.after_edge(&known, *from, merge.block);

                    for (established, candidate) in established.iter_mut().zip(&*candidates) {
                        *established = *established && self.holds_on_edge(&mut facts, merge, values, candidate);
                    }
                }

                let mut established = established.into_iter();

                let failing = candidates
                    .extract_if(.., |_| established.next() == Some(false))
                    .collect::<Vec<_>>();

                // What needed one of these fails in this round already.
                known.blocks[block_index(merge.block)]
                    .start
                    .retain(|fact| !failing.contains(fact));

                dropped |= !failing.is_empty();

                let tried = tried.get_mut(&merge.block).expect("a merge with candidates has tried them");

                candidates.extend(still_equal(&failing, tried));
            }

            if !dropped {
                break;
            }

            kept.retain(|_, candidates| !candidates.is_empty());

            if kept.is_empty() {
                known = self.find_keeping(blocks, &kept, None)?;
            }
        }

        Ok(known)
    }

    /// Whether an edge into a merge establishes a condition over the names that paths meet with there. What a loop says
    /// about each element that it visited needs what the end of a round establishes for the element of that round.
    fn holds_on_edge(&self, facts: &mut Facts, merge: &Merge, values: &MetValues, (at_start, holds): &Fact) -> bool {
        let condition = on_edge(at_start, values.iter());

        if condition.contains_unknown() {
            return false;
        }

        if self.decide(facts, &condition) == Some(*holds) || facts.contradict(&self.groups) {
            return true;
        }

        let of_round = (merge.starts_loop && *holds).then(|| condition.of_round(at_start)).flatten();

        of_round.is_some_and(|of_round| {
            self.prove(facts, &of_round) && facts.add(&(of_round, true)) && self.prove(facts, &condition)
        })
    }

    /// Adds what the body has to prove, as it is and for the values that changed variables have at a merge. A goal about
    /// the payload of a union value also holds where the value has another variant, as long as it holds where the value
    /// has that variant.
    fn add_goal(&self, merge: &Merge, goal: &ExecutionCondition, candidates: &mut Candidates) {
        let goals = std::iter::once(goal.clone()).chain(merge.edges.iter().map(|(_, values)| at_merge(goal, values)));

        for goal in goals.collect::<Vec<_>>() {
            for (variant, owner) in payload_owners(&goal) {
                let other = not(owner.matches_variant(variant));

                self.add_candidate(
                    merge,
                    ExecutionCondition::operation(BoundOperator::LogicalOr, vec![other, goal.clone()]),
                    true,
                    candidates,
                );
            }

            self.add_candidate(merge, goal, true, candidates);
        }
    }

    /// Adds what holds on the entry into a loop, for the values that changed variables have at its start.
    fn add_entry_facts(&self, known: &KnownFacts, merge: &Merge, candidates: &mut Candidates) {
        let position = self.facts.position(merge.block);

        let entries = merge
            .edges
            .iter()
            .filter(|(from, _)| self.facts.position(*from) < position)
            .map(|(_, values)| &**values);

        for (condition, holds) in equal_names(entries.clone()) {
            self.add_candidate(merge, condition, holds, candidates);
        }

        for values in entries {
            self.visit_start_facts(&known.blocks, merge.block, &mut |(condition, holds)| {
                self.add_candidate(merge, at_merge(condition, values), *holds, candidates);

                for value in values {
                    let condition = at_merge(condition, std::slice::from_ref(value));

                    self.add_candidate(merge, condition, *holds, candidates);
                }
            });
        }
    }

    /// Returns how the integers that change in each loop compare to what they are on the entry into it, and to each other
    /// given their distance there. A loop that only counts up, for example, keeps that the count is at least what it
    /// started with. It also keeps what it established for each element that it visited.
    ///
    /// Only the integers that a goal speaks of matter, and those that the conditions of the loop test.
    fn integer_bounds(
        &self,
        known: &KnownFacts,
        merges: &[Merge],
        goals: &[ExecutionCondition],
    ) -> HashMap<MirBlockId, Vec<ExecutionCondition>> {
        let mut bounds = HashMap::<_, Vec<_>>::new();

        if goals.is_empty() {
            return bounds;
        }

        let mut results = CalculatedFrom::default();

        known
            .blocks
            .iter()
            .flat_map(BlockFacts::facts)
            .for_each(|fact| results.add(fact));

        let facts = known.blocks.iter().flat_map(BlockFacts::facts).map(|(condition, _)| condition);

        let met = merges
            .iter()
            .flat_map(|merge| merge.edges.iter().flat_map(|(_, values)| values.iter()));

        let indices = used_as_index(facts.chain(met.map(|(_, value)| value)).chain(goals));

        // What a loop has to establish in each round, a loop inside it can establish.
        let mut goals = Cow::Borrowed(goals);

        for merge in merges.iter().filter(|merge| merge.starts_loop) {
            let position = self.facts.position(merge.block);
            let conditions = self.loop_conditions(merge);

            for (_, values) in merge.edges.iter().filter(|(from, _)| self.facts.position(*from) < position) {
                let wanted = self.changing_integers(values, &goals, &results);
                let tested = self.changing_integers(values, &conditions, &results);

                let mut counters = self.changing_integers(values, &indices, &results);

                counters.retain(|counter, _| tested.contains_key(counter));

                let indices = element_indices(merges, &counters);
                let rounds = self.round_goals(values, &goals, indices.keys());

                bounds.entry(merge.block).or_default().extend(self.visited_elements(
                    values,
                    &goals,
                    conditions.iter().chain(&rounds),
                    &counters,
                    &indices,
                ));

                goals.to_mut().extend(rounds);

                for (name, value) in wanted.iter().chain(&tested) {
                    let operators = [BoundOperator::LessEqual, BoundOperator::GreaterEqual];
                    let of_entry = operators.map(|operator| compare(operator, name.clone(), value.clone()));

                    let of_others = tested
                        .iter()
                        // Both bounds of a pair come from its smaller name, unless only one of the two was tested.
                        .filter(|(other, _)| *other != name && (name < *other || !tested.contains_key(name)))
                        .flat_map(|(other, held)| self.distance_bounds((name, value), (other, held)));

                    bounds
                        .entry(merge.block)
                        .or_default()
                        .extend(of_entry.into_iter().chain(of_others));
                }
            }
        }

        bounds
    }

    /// Returns what one round of a loop has to establish about its element for the goals to hold, where the element can
    /// have any of these indices.
    fn round_goals<'index>(
        &self,
        values: &MetValues,
        goals: &[ExecutionCondition],
        indices: impl Iterator<Item = &'index ExecutionCondition>,
    ) -> Vec<ExecutionCondition> {
        let goals = goals.iter().map(|goal| at_merge(goal, values)).collect::<BTreeSet<_>>();

        indices
            .flat_map(|index| {
                goals.iter().flat_map(|goal| {
                    let ranges = goal.ranges().into_iter().filter_map(|range| range.for_integer(index));

                    ranges.chain(goal.with_index(index))
                })
            })
            .filter(|goal| !goal.contains_unknown())
            .collect()
    }

    /// Returns what the goals and the tests of a loop say about each element that the loop has visited, for the integers
    /// that the loop counts.
    fn visited_elements<'test>(
        &self,
        values: &MetValues,
        goals: &[ExecutionCondition],
        tests: impl Iterator<Item = &'test ExecutionCondition> + Clone,
        counters: &BTreeMap<ExecutionCondition, ExecutionCondition>,
        indices: &BTreeMap<ExecutionCondition, ExecutionCondition>,
    ) -> Vec<ExecutionCondition> {
        let ranges = goals
            .iter()
            .flat_map(ExecutionCondition::ranges)
            .map(|range| at_merge(range, values))
            .collect::<BTreeSet<_>>();

        let mut visited = indices
            .iter()
            .flat_map(|(index, first)| ranges.iter().flat_map(|range| range.visited(index, first)))
            .collect::<Vec<_>>();

        for (counter, first) in counters {
            let Some(ty) = self.groups.types().type_of(counter) else {
                continue;
            };

            visited.extend(
                tests
                    .clone()
                    .flat_map(|test| [test.clone(), not(test.clone())])
                    .filter_map(|test| test.for_visited(counter, first, ty)),
            );
        }

        visited.retain(|condition| !condition.contains_unknown());

        // A loop can also remember in a flag whether each element passed its test.
        let flags = values
            .iter()
            .filter(|(name, _)| self.groups.types().is_boolean(name))
            .flat_map(|(name, first)| match first.kind() {
                ExecutionConditionKind::Boolean(true) => vec![not(name.clone())],
                ExecutionConditionKind::Boolean(false) => vec![name.clone()],
                _ => vec![not(name.clone()), name.clone()],
            });

        let flagged = flags
            .flat_map(|flag| {
                visited.iter().map(move |condition| {
                    ExecutionCondition::operation(BoundOperator::LogicalOr, vec![flag.clone(), condition.clone()])
                })
            })
            .collect::<Vec<_>>();

        visited.extend(flagged);

        visited
    }

    /// Returns the integers that some conditions speak of among the values that an edge brings into a loop and their
    /// fields, with what they are on that edge.
    fn changing_integers(
        &self,
        values: &MetValues,
        conditions: &[ExecutionCondition],
        results: &CalculatedFrom,
    ) -> BTreeMap<ExecutionCondition, ExecutionCondition> {
        let mut integers = BTreeMap::new();

        for condition in conditions {
            for term in at_merge(&results.follow(condition), values).observations() {
                if integers.contains_key(term) || !self.groups.types().is_integer(term) {
                    continue;
                }

                if let Some(value) = value_on_edge(term, values).filter(|value| !value.contains_unknown()) {
                    integers.insert(term.clone(), value);
                }
            }
        }

        integers
    }

    /// Returns that the distance between two integers stays at most, or at least, what it is for these values. Integers
    /// that count together start equal, or at least one of them starts with a constant.
    fn distance_bounds(
        &self,
        (left, left_value): (&ExecutionCondition, &ExecutionCondition),
        (right, right_value): (&ExecutionCondition, &ExecutionCondition),
    ) -> Vec<ExecutionCondition> {
        let type_of = |name| self.groups.types().type_of(name);

        let is_constant = |value: &ExecutionCondition| matches!(value.kind(), ExecutionConditionKind::Literal(_));

        if type_of(left).is_none()
            || type_of(left) != type_of(right)
            || left_value != right_value && !is_constant(left_value) && !is_constant(right_value)
        {
            return Vec::new();
        }

        // An unsigned type has no negative values, so each side adds what the other one starts with.
        let sum = |now: &ExecutionCondition, start: &ExecutionCondition| {
            ExecutionCondition::operation(BoundOperator::Add, vec![now.clone(), start.clone()])
        };

        [BoundOperator::LessEqual, BoundOperator::GreaterEqual]
            .into_iter()
            .map(|operator| compare(operator, sum(left, right_value), sum(right, left_value)))
            .collect()
    }

    /// Returns what the branches in a loop test.
    fn loop_conditions(&self, merge: &Merge) -> Vec<ExecutionCondition> {
        let position = self.facts.position(merge.block);

        let mut pending = merge
            .edges
            .iter()
            .map(|(from, _)| *from)
            .filter(|from| self.facts.position(*from) >= position)
            .collect::<Vec<_>>();

        let mut blocks = BTreeSet::from([merge.block]);
        let mut conditions = Vec::new();

        while let Some(block) = pending.pop() {
            if blocks.insert(block) {
                pending.extend(self.facts.predecessors(block));
            }
        }

        for block in blocks {
            self.block(block).terminator().kind().for_each_successor(|target| {
                conditions.extend(self.edge_facts(block, target).into_iter().map(|(condition, _)| condition));
            });
        }

        conditions
    }

    fn add_candidate(&self, merge: &Merge, condition: ExecutionCondition, holds: bool, candidates: &mut Candidates) {
        if self.describes_merge(&condition, merge) && candidates.seen.insert((condition.clone(), holds)) {
            candidates.facts.push((condition, holds));
        }
    }

    /// Whether a condition says something about a value that paths meet with at a merge, and nothing about values that
    /// don't exist there yet.
    fn describes_merge(&self, condition: &ExecutionCondition, merge: &Merge) -> bool {
        fn visit(condition: &ExecutionCondition, name: &mut impl FnMut(&ExecutionCondition) -> bool) -> bool {
            match condition.kind() {
                ExecutionConditionKind::BodyValue(..) => name(condition),
                ExecutionConditionKind::JoinPath(_) | ExecutionConditionKind::Unknown => false,
                _ => condition.children().all(|child| visit(child, name)),
            }
        }

        let mut met = false;

        let exists = visit(condition, &mut |term| {
            if merge
                .edges
                .iter()
                .any(|(_, values)| values.iter().any(|(name, _)| name == term))
            {
                met = true;

                return true;
            }

            self.exists_before(term, merge.block)
        });

        exists && met
    }

    /// Whether a name of the body stands for the same value whenever a block starts.
    pub(super) fn exists_before(&self, term: &ExecutionCondition, block: MirBlockId) -> bool {
        match term.kind() {
            ExecutionConditionKind::BodyValue(BodyValueName::Inside { .. }, _) => false,
            ExecutionConditionKind::BodyValue(name, _) => self
                .terms
                .definition(*name)
                .is_none_or(|definition| definition != block && self.facts.dominates(definition, block)),
            kind => panic!("only the names of a body's values exist in a block, not {kind:?}"),
        }
    }
}

/// The conditions that a merge may keep, in the order in which they were added.
#[derive(Default)]
struct Candidates {
    facts: Vec<Fact>,
    seen: HashSet<Fact>,
}

/// Values that don't equal the first one of their group can still equal each other. Returns a candidate for each of
/// them that the merge hasn't tried yet. What failed once also fails with fewer candidates, and values that all equal
/// each other at first would otherwise bring back the same candidates forever.
fn still_equal(failing: &[Fact], tried: &mut HashSet<Fact>) -> Vec<Fact> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();

    for (condition, _) in failing {
        if let ExecutionConditionKind::ValueAlias(left, right) = condition.kind() {
            groups.entry(left).or_default().push(right);
            groups.entry(right).or_default().push(left);
        }
    }

    let mut equal = Vec::new();

    for values in groups.into_values() {
        let (first, others) = values.split_first().expect("a group has a value");

        for value in others {
            let candidate = (
                ExecutionCondition::value_alias(first.as_ref().clone(), value.as_ref().clone()),
                true,
            );

            if tried.insert(candidate.clone()) {
                equal.push(candidate);
            }
        }
    }

    equal
}

/// Returns the union values whose payload a condition reads, with the variant that it reads.
fn payload_owners(condition: &ExecutionCondition) -> BTreeSet<(UnionVariantSymbolId, ExecutionCondition)> {
    let mut owners = BTreeSet::new();
    let mut pending = vec![condition];

    while let Some(condition) = pending.pop() {
        if let ExecutionConditionKind::Projection(StorageProjection::ActiveUnionPayloadField { variant, .. }, owner) =
            condition.kind()
        {
            owners.insert((*variant, owner.as_ref().clone()));
        }

        pending.extend(condition.children());
    }

    owners
}

/// Returns what some terms use as the index of an element or as a bound of a range.
fn used_as_index<'term>(terms: impl Iterator<Item = &'term ExecutionCondition>) -> Vec<ExecutionCondition> {
    let mut pending = terms.collect::<Vec<_>>();
    let mut seen = HashSet::new();
    let mut indices = BTreeSet::new();

    while let Some(term) = pending.pop() {
        if !seen.insert(term) {
            continue;
        }

        match term.kind() {
            ExecutionConditionKind::Element(_, index)
            | ExecutionConditionKind::Offset(_, index)
            | ExecutionConditionKind::Updated { index, .. } => indices.extend([index.as_ref()]),
            ExecutionConditionKind::Every { start, end, .. } => indices.extend([start.as_ref(), end.as_ref()]),
            ExecutionConditionKind::Slice { start, end, .. } => {
                indices.extend(start.as_deref().into_iter().chain(end.as_deref()));
            }
            _ => {}
        }

        pending.extend(term.children());
    }

    indices.into_iter().cloned().collect()
}

/// Returns the indices that the element of a round can have, with what they are in the first round. Those are the
/// `counters` of the loop, and what the body calculates from them to change an element.
fn element_indices(
    merges: &[Merge],
    counters: &BTreeMap<ExecutionCondition, ExecutionCondition>,
) -> BTreeMap<ExecutionCondition, ExecutionCondition> {
    let mut indices = counters.clone();

    let mut pending = merges
        .iter()
        .flat_map(|merge| merge.edges.iter().flat_map(|(_, values)| values.iter().map(|(_, value)| value)))
        .collect::<Vec<_>>();

    while let Some(value) = pending.pop() {
        if let ExecutionConditionKind::Updated { index, .. } = value.kind() {
            let first = replace(index, &|part| counters.get(part).cloned());

            if first != **index {
                indices.entry(index.as_ref().clone()).or_insert(first);
            }
        }

        pending.extend(value.children());
    }

    indices
}

/// Returns what the conditions that a merge may keep say on the paths that bring a value that another merge met with.
fn on_edges(merge: &Merge, facts: &[Fact], met: &HashSet<ExecutionCondition>) -> Vec<ExecutionCondition> {
    let edges = merge
        .edges
        .iter()
        .map(|(_, values)| values.iter().filter(|(_, value)| met.contains(value)).collect::<Vec<_>>())
        .filter(|values| !values.is_empty())
        .collect::<Vec<_>>();

    facts
        .iter()
        .flat_map(|(condition, _)| {
            edges.iter().filter_map(move |values| {
                let on_edge = on_edge(condition, values.iter().copied());

                (on_edge != *condition && !on_edge.contains_unknown()).then_some(on_edge)
            })
        })
        .collect()
}

/// Returns a condition with the values that an edge brings for the names that paths meet with.
fn on_edge<'values>(
    condition: &ExecutionCondition,
    values: impl Iterator<Item = &'values (ExecutionCondition, ExecutionCondition)> + Clone,
) -> ExecutionCondition {
    replace(condition, &|term| {
        values.clone().find(|(name, _)| name == term).map(|(_, value)| value.clone())
    })
}

/// Returns what one of the values that paths meet with, or a field of one, is on the edge that brings these values.
fn value_on_edge(term: &ExecutionCondition, values: &MetValues) -> Option<ExecutionCondition> {
    if let ExecutionConditionKind::Projection(field, owner) = term.kind() {
        return Some(value_on_edge(owner, values)?.project(*field));
    }

    values.iter().find(|(name, _)| name == term).map(|(_, value)| value.clone())
}

/// Returns a condition with the names that a merge gives the variables that the condition speaks of.
fn at_merge(condition: &ExecutionCondition, values: &MetValues) -> ExecutionCondition {
    let path = |term: &ExecutionCondition| match term.kind() {
        ExecutionConditionKind::BodyValue(
            BodyValueName::Entry(path) | BodyValueName::Written(_, path) | BodyValueName::Joined(_, path),
            _,
        ) => Some(*path),
        _ => None,
    };

    replace(condition, &|term| {
        // Equal literals need not come from the variable.
        if matches!(
            term.kind(),
            ExecutionConditionKind::Literal(_) | ExecutionConditionKind::Boolean(_)
        ) {
            return None;
        }

        values
            .iter()
            .find(|(name, value)| value == term || path(term).is_some_and(|term| path(name) == Some(term)))
            .map(|(name, _)| name.clone())
    })
}

/// Replaces parts of a condition, from the outside in.
pub(super) fn replace(
    condition: &ExecutionCondition,
    replacement: &impl Fn(&ExecutionCondition) -> Option<ExecutionCondition>,
) -> ExecutionCondition {
    replacement(condition).unwrap_or_else(|| condition.map_children(|child| replace(child, replacement)))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{Fact, still_equal, used_as_index};
    use crate::{ExecutionCondition, ExecutionConditionKind};

    fn equal(left: u32, right: u32) -> Fact {
        let [left, right] = [left, right].map(|name| ExecutionCondition::new(ExecutionConditionKind::JoinPath(name)));

        (ExecutionCondition::value_alias(left, right), true)
    }

    #[test]
    fn only_what_selects_an_element_is_used_as_an_index() {
        let [values, order, counter, other] =
            [0, 1, 2, 3].map(|name| ExecutionCondition::new(ExecutionConditionKind::JoinPath(name)));

        let inner = order.element(counter.clone());
        let selected = ExecutionCondition::value_alias(values.element(inner.clone()), other);

        let indices = used_as_index([&selected].into_iter());

        assert_eq!(indices.len(), 2);
        assert!(indices.contains(&inner) && indices.contains(&counter));
    }

    #[test]
    fn values_that_differ_from_the_first_can_still_equal_each_other() {
        let failing = [equal(0, 1), equal(0, 2)];

        assert_eq!(still_equal(&failing, &mut HashSet::from(failing.clone())), [equal(1, 2)]);
    }

    #[test]
    fn equalities_that_failed_are_not_tried_again() {
        let failing = [equal(0, 1), equal(1, 2), equal(0, 2)];

        assert_eq!(still_equal(&failing, &mut HashSet::from(failing.clone())), []);
    }
}
