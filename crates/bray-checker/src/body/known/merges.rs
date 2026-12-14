use std::collections::{BTreeMap, HashSet};

use bray_ir::MirBlockId;
use bray_symbols::SemanticValueStoreError;

use super::find::{BodyPremises, Fact, KnownFacts};
use super::paths::{MetEdge, MetValues, equal_names};
use crate::body::facts::block_index;
use crate::body::terms::BodyValueName;
use crate::execution_guarantees::Facts;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What holds at each block where paths meet, because every path establishes it.
pub(super) type KeptFacts = BTreeMap<usize, Vec<Fact>>;

/// A block where paths meet.
struct Merge {
    block: MirBlockId,
    edges: Vec<MetEdge>,
    starts_loop: bool,
}

impl BodyPremises<'_> {
    /// Finds the facts of the body again with what its merges keep, to prove conditions that `known` doesn't prove.
    ///
    /// A merge keeps a condition that every path to it establishes, whatever each path knows about it. For the start of
    /// a loop, those are the entry and, where the condition held at the start, every path back. The search assumes every
    /// candidate at first. It drops those that some path doesn't establish until the rest establish each other.
    pub(in crate::body) fn find_with_merges(
        &self,
        known: KnownFacts,
        mut goals: Vec<ExecutionCondition>,
    ) -> Result<KnownFacts, SemanticValueStoreError> {
        let merges = self
            .facts
            .order()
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

        let mut kept = KeptFacts::new();

        // What holds where a loop starts is also what the merges inside the loop have to keep.
        let (loops, others) = merges.iter().partition::<Vec<_>, _>(|merge| merge.starts_loop);

        for merge in loops.into_iter().chain(others) {
            let mut candidates = Candidates::default();

            for goal in &goals {
                self.add_goal(merge, goal, &mut candidates);
            }

            if merge.starts_loop {
                self.add_entry_facts(&known, merge, &mut candidates);

                goals.extend(
                    candidates
                        .facts
                        .iter()
                        .filter(|(_, holds)| *holds)
                        .map(|(fact, _)| fact.clone()),
                );
            }

            if !candidates.facts.is_empty() {
                kept.insert(block_index(merge.block), candidates.facts);
            }
        }

        let mut known = known;

        while !kept.is_empty() {
            known = self.find_keeping(&kept)?;

            let mut dropped = false;

            for merge in &merges {
                let Some(candidates) = kept.get_mut(&block_index(merge.block)) else {
                    continue;
                };

                let mut edges = merge
                    .edges
                    .iter()
                    .map(|(from, values)| (self.after_edge(&known, *from, merge.block), values))
                    .collect::<Vec<_>>();

                let failing = candidates
                    .extract_if(.., |candidate| {
                        !edges
                            .iter_mut()
                            .all(|(facts, values)| self.holds_on_edge(facts, values, candidate))
                    })
                    .collect::<Vec<_>>();

                dropped |= !failing.is_empty();

                candidates.extend(still_equal(&failing));
            }

            if !dropped {
                break;
            }

            kept.retain(|_, candidates| !candidates.is_empty());

            if kept.is_empty() {
                known = self.find_keeping(&kept)?;
            }
        }

        Ok(known)
    }

    /// Whether an edge into a merge establishes a condition over the names that paths meet with there.
    fn holds_on_edge(&self, facts: &mut Facts, values: &MetValues, (condition, holds): &Fact) -> bool {
        let condition = replace(condition, &|term| {
            values.iter().find(|(name, _)| name == term).map(|(_, value)| value.clone())
        });

        !condition.contains_unknown()
            && (self.decide(facts, &condition) == Some(*holds) || facts.contradict(&self.groups))
    }

    /// Adds what the body has to prove, as it is and for the values that changed variables have at a merge.
    fn add_goal(&self, merge: &Merge, goal: &ExecutionCondition, candidates: &mut Candidates) {
        self.add_candidate(merge, goal.clone(), true, candidates);

        for (_, values) in &merge.edges {
            self.add_candidate(merge, at_merge(goal, values), true, candidates);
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
/// them.
fn still_equal(failing: &[Fact]) -> Vec<Fact> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();

    for (condition, _) in failing {
        if let ExecutionConditionKind::ValueAlias(left, right) = condition.kind() {
            groups.entry(left).or_default().push(right);
            groups.entry(right).or_default().push(left);
        }
    }

    // Only the first value of a group is in more than one of these conditions.
    groups
        .into_values()
        .flat_map(|values| {
            let mut values = values.into_iter();
            let next = values.next();

            values.filter_map(move |value| {
                let next = next?.as_ref().clone();

                Some((ExecutionCondition::value_alias(next, value.as_ref().clone()), true))
            })
        })
        .collect()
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
