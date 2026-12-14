use std::collections::{BTreeMap, HashSet};

use bray_ir::MirBlockId;

use super::model::{Assumptions, Carrier, EvidenceId, FoundEvidence, Goal, Standing, TrustedConditions, TrustedFact};
use super::proof::add_trusted_parts;
use crate::body::dataflow::{BodyLocation, ForwardAnalysis};
use crate::body::dense::DenseIndex;
use crate::body::known::merges::replace;
use crate::body::terms::BodyValueName;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// A condition that evidence has to show on each path into a block where paths meet.
pub(super) type MergeCondition = (MirBlockId, ExecutionCondition);

impl TrustedConditions<'_, '_> {
    /// Finds the evidence again with what the merges of the body keep, to prove goals that `found` doesn't prove.
    ///
    /// A merge keeps a condition that every path to it establishes for the value that the path brings there. For the
    /// start of a loop, those are the entry and every path back. The search assumes such a condition once a path from
    /// before the merge may establish it. It drops those that some path doesn't establish until the rest establish each
    /// other.
    pub(super) fn find_with_merges(
        &mut self,
        mut found: FoundEvidence,
        goals: &[usize],
    ) -> (FoundEvidence, Assumptions) {
        let mut assumptions = Assumptions::default();
        let wanted = self.merge_conditions(goals);

        if wanted.is_empty() {
            return (found, assumptions);
        }

        let mut tried = HashSet::new();

        loop {
            let entered = wanted
                .iter()
                .flat_map(|wanted| {
                    let carriers = self.entry_carriers(&found, &assumptions, wanted);

                    carriers.into_iter().map(move |carriers| (wanted.clone(), carriers))
                })
                .filter(|candidate| tried.insert(candidate.clone()))
                .collect::<Vec<_>>();

            let mut changed = !entered.is_empty();

            for ((block, condition), carriers) in entered {
                let id = self.add_evidence_with(condition, carriers);

                assumptions.kept.entry(block).or_default().extend(id);
            }

            if !changed {
                let kept = assumptions
                    .kept
                    .iter()
                    .map(|(block, candidates)| {
                        let kept = candidates
                            .iter()
                            .filter(|id| self.is_kept(&found, &assumptions, *block, **id))
                            .copied()
                            .collect::<Vec<_>>();

                        changed |= kept.len() < candidates.len();

                        (*block, kept)
                    })
                    .collect::<BTreeMap<_, _>>();

                assumptions.kept = kept;
            }

            if !changed {
                return (found, assumptions);
            }

            found = self.find_evidence(&assumptions);
        }
    }

    /// Returns what merges would have to keep for the goals to hold.
    fn merge_conditions(&self, goals: &[usize]) -> Vec<MergeCondition> {
        let mut wanted = Vec::new();
        let mut seen = HashSet::new();

        // A goal may need what a call promises under a guard.
        let guards = self.guards.iter().map(|guard| &guard.goal);

        for goal in self.numbered(goals).map(|(_, goal)| goal).chain(guards) {
            self.add_goal_conditions(goal, &mut seen, &mut wanted);
        }

        wanted
    }

    /// Adds what a goal requires, as `add_merge_conditions` does.
    pub(super) fn add_goal_conditions(
        &self,
        goal: &Goal,
        seen: &mut HashSet<MergeCondition>,
        wanted: &mut Vec<MergeCondition>,
    ) {
        let block = self.premises.facts.block(goal.location);

        for condition in &goal.required {
            self.add_merge_conditions(condition, block, seen, &mut Vec::new(), wanted);
        }
    }

    /// Goes back from a block to the merges that a condition has to get through. `inside` has the loops that the search is
    /// in already.
    pub(super) fn add_merge_conditions(
        &self,
        condition: &ExecutionCondition,
        mut block: MirBlockId,
        seen: &mut HashSet<MergeCondition>,
        inside: &mut Vec<MirBlockId>,
        wanted: &mut Vec<MergeCondition>,
    ) {
        if condition.contains_unknown() || !seen.insert((block, condition.clone())) {
            return;
        }

        // Nothing before the block can speak of a value that the block makes.
        while !self.is_made_in(condition, block) {
            let Some(edges) = self.edges.get(&block) else {
                if self.premises.facts.entry_count(block) == 1 && block != self.premises.unit.entry() {
                    block = self.premises.dominator(block);

                    continue;
                }

                return;
            };

            let starts_loop = self.premises.starts_loop(block);

            if starts_loop && inside.contains(&block) {
                return;
            }

            wanted.push((block, condition.clone()));

            if starts_loop {
                inside.push(block);
            }

            for (from, values) in edges {
                self.add_merge_conditions(&brought_by(condition, values), *from, seen, inside, wanted);
            }

            if starts_loop {
                inside.pop();
            }

            return;
        }
    }

    /// Whether an operation of a block makes a value that a condition speaks of.
    fn is_made_in(&self, condition: &ExecutionCondition, block: MirBlockId) -> bool {
        let Some(name) = body_name(condition) else {
            return condition.children().any(|part| self.is_made_in(part, block));
        };

        self.premises.terms.definition(name) == Some(block) && !self.is_named_at_start(condition, block)
    }

    /// Whether a term speaks of a value that gets its name at the start of a block.
    pub(super) fn is_named_at_start(&self, term: &ExecutionCondition, block: MirBlockId) -> bool {
        match body_name(term) {
            Some(BodyValueName::Joined(joined, _)) => joined == block,
            Some(BodyValueName::Value(value)) => self.premises.block(block).parameters().contains(&value),
            Some(_) => false,
            None => term.children().any(|part| self.is_named_at_start(part, block)),
        }
    }

    /// Returns the carriers of each evidence from before a merge that may show a condition after it, with the names that
    /// the merge gives them.
    fn entry_carriers(
        &self,
        found: &FoundEvidence,
        assumptions: &Assumptions,
        (block, condition): &MergeCondition,
    ) -> Vec<Vec<Carrier>> {
        let position = self.premises.facts.position(*block);
        let mut entered = Vec::new();

        for (from, _) in &self.edges[block] {
            if self.premises.facts.position(*from) >= position {
                continue;
            }

            let standing = self.standing_after(found, assumptions, *from, *block);

            self.premises
                .visit_edge_facts(&found.blocks, *from, *block, &mut |fact: &TrustedFact| {
                    if standing.supports(fact)
                        && let Some(id) = fact.evidence
                        && shares_predicate(&fact.condition, condition)
                    {
                        entered.push(self.named_carriers(&standing, id));
                    }
                });
        }

        entered
    }

    /// Returns the carriers of evidence under the names that they have at a point where the evidence stands.
    fn named_carriers(&self, standing: &Standing, id: EvidenceId) -> Vec<Carrier> {
        let names = standing.evidence[&id].as_ref().expect("the evidence stands");
        let carriers = &self.evidence[id.index()].carriers;

        carriers
            .iter()
            .zip(&**names)
            .map(|(carrier, name)| carrier.named(name))
            .collect()
    }

    /// Whether every path into a merge establishes what it keeps.
    fn is_kept(&self, found: &FoundEvidence, assumptions: &Assumptions, block: MirBlockId, id: EvidenceId) -> bool {
        let kept = &self.evidence[id.index()];

        let is_carried = |carrier: &Carrier| {
            kept.carriers
                .iter()
                .any(|kept| kept.value == carrier.value && carrier.parts.iter().all(|part| kept.parts.contains(part)))
        };

        self.edges[&block].iter().all(|(from, values)| {
            let standing = self.standing_after(found, assumptions, *from, block);
            let mut conditions = Vec::new();

            // What the merge keeps ends with the carriers that it names.
            self.premises
                .visit_edge_facts(&found.blocks, *from, block, &mut |fact: &TrustedFact| {
                    if standing.supports(fact)
                        && fact
                            .evidence
                            .is_none_or(|id| self.named_carriers(&standing, id).iter().all(is_carried))
                    {
                        conditions.push(fact.condition.clone());
                    }
                });

            let condition = brought_by(&kept.condition, values);

            conditions.contains(&condition) || {
                let mut facts = self.premises.after_edge(&self.known, *from, block);

                self.add_to(&mut facts, &conditions);

                self.proves(&mut facts, &conditions, &condition)
            }
        })
    }

    /// Returns what stands after the edges from one block to another.
    fn standing_after(
        &self,
        found: &FoundEvidence,
        assumptions: &Assumptions,
        from: MirBlockId,
        to: MirBlockId,
    ) -> Standing {
        let flow = found.flow(self, assumptions);
        let mut state = Some(found.standing_at(&flow, BodyLocation::Terminator(from)));

        flow.apply_terminator(&mut state, from, self.premises.block(from).terminator().kind());

        let mut standing = state.expect("the state stays reachable");

        flow.cross(&mut standing, from, to);

        standing
    }
}

/// Returns a condition for the values that an edge brings into a block.
fn brought_by(
    condition: &ExecutionCondition,
    values: &[(ExecutionCondition, ExecutionCondition)],
) -> ExecutionCondition {
    replace(condition, &|term| {
        values.iter().find(|(name, _)| name == term).map(|(_, value)| value.clone())
    })
}

pub(super) fn body_name(term: &ExecutionCondition) -> Option<BodyValueName> {
    match term.kind() {
        ExecutionConditionKind::BodyValue(name, _) | ExecutionConditionKind::BodyOwner(name, _) => Some(*name),
        _ => None,
    }
}

/// Whether two conditions speak of the same trusted predicate.
fn shares_predicate(evidence: &ExecutionCondition, condition: &ExecutionCondition) -> bool {
    let predicates = |condition| {
        let mut parts = Vec::new();

        add_trusted_parts(condition, &mut parts);

        parts
            .into_iter()
            .flat_map(ExecutionCondition::children)
            .filter_map(|claimed| match claimed.kind() {
                ExecutionConditionKind::Predicate(predicate, substitution, _) => Some((*predicate, *substitution)),
                _ => None,
            })
            .collect::<HashSet<_>>()
    };

    !predicates(evidence).is_disjoint(&predicates(condition))
}
