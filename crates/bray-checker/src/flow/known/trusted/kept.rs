use std::collections::{BTreeMap, HashMap, HashSet};

use bray_bound_tree::BoundOperator;
use bray_ir::MirBlockId;
use bray_symbols::PredicateInstanceData;

use super::model::{
    Assumptions, ByType, Carrier, EvidenceId, FoundEvidence, Goal, Standing, TrustedConditions, TrustedFact,
};
use super::proof::add_trusted_parts;
use crate::flow::dataflow::{BodyLocation, ForwardAnalysis};
use crate::flow::dense::DenseIndex;
use crate::flow::known::merges::replace;
use crate::flow::known::paths::not;
use crate::flow::terms::BodyValueName;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// A condition that evidence has to show on each path into a block where paths meet.
pub(super) type MergeCondition = (MirBlockId, ExecutionCondition);

impl TrustedConditions<'_, '_> {
    /// Finds the evidence again with what the merges of the body keep, to prove goals that `found` doesn't prove.
    ///
    /// A merge keeps a condition that every path to it establishes for the value that the path brings there. For the
    /// start of a loop, those are the entry and every path back. The search assumes such a condition once a path from
    /// before the merge may establish it, or once a path back may establish a condition that a goal needs there. The
    /// entry may establish that condition without evidence, as when it holds for an absent nullable. The search drops
    /// the conditions that some path doesn't establish until the rest establish each other.
    pub(super) fn find_with_merges(
        &mut self,
        mut found: FoundEvidence,
        goals: &[usize],
    ) -> (FoundEvidence, Assumptions) {
        let mut assumptions = Assumptions::default();

        if self.edges.is_empty() {
            return (found, assumptions);
        }

        let wanted = self.merge_conditions(goals);
        let predicates = self.goals_of(goals).flat_map(|goal| predicates_of(&goal.required)).collect();
        let mut tried = HashSet::new();

        loop {
            let mut entered = self.entered_conditions(&found, &assumptions, &wanted, &predicates);

            entered.retain(|candidate| tried.insert(candidate.clone()));

            let mut changed = !entered.is_empty();

            for ((block, condition), carriers, by_type) in entered {
                let id = self.add_evidence_with(condition, carriers);

                if let Some(id) = id {
                    self.evidence[id.index()].by_type = by_type;
                }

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

    /// Returns the numbered goals, and those of the promises that wait, since a goal may need one of them.
    fn goals_of<'a>(&'a self, goals: &'a [usize]) -> impl Iterator<Item = &'a Goal> {
        let guards = self.guards.iter().map(|guard| &guard.goal);

        self.numbered(goals).map(|(_, goal)| goal).chain(guards)
    }

    /// Returns what merges would have to keep for the goals to hold.
    fn merge_conditions(&self, goals: &[usize]) -> HashMap<MirBlockId, Vec<ExecutionCondition>> {
        let mut wanted = Vec::new();
        let mut seen = HashSet::new();

        for goal in self.goals_of(goals) {
            self.add_goal_conditions(goal.location, &goal.required, &mut seen, &mut wanted);
        }

        let mut conditions = HashMap::<_, Vec<_>>::new();

        for (block, condition) in wanted {
            conditions.entry(block).or_default().push(condition);
        }

        conditions
    }

    /// Adds what a goal requires, as `add_merge_conditions` does.
    pub(super) fn add_goal_conditions<'a>(
        &self,
        location: BodyLocation,
        required: impl IntoIterator<Item = &'a ExecutionCondition>,
        seen: &mut HashSet<MergeCondition>,
        wanted: &mut Vec<MergeCondition>,
    ) {
        let block = self.premises.facts.block(location);

        for condition in required {
            let (condition, block) = self.before_branches(condition, block);

            self.add_merge_conditions(&condition, block, seen, &mut Vec::new(), wanted);
        }
    }

    /// Goes back from a block to the merge before it. Returns the merge, or the last block on the way, with what has to
    /// hold there for a condition to hold in the block.
    ///
    /// A branch on the way may tell the paths into the merge apart, as the flag of a value does that some of them moved.
    /// Then the condition has to hold only for the outcome of the branch that leads to the block.
    fn before_branches(
        &self,
        condition: &ExecutionCondition,
        mut block: MirBlockId,
    ) -> (ExecutionCondition, MirBlockId) {
        let mut outcomes = Vec::new();

        while !self.edges.contains_key(&block)
            && !self.is_made_in(condition, block)
            && self.premises.facts.entry_count(block) == 1
            && block != self.premises.unit.entry()
        {
            let from = self.premises.dominator(block);

            outcomes.retain(|(outcome, _)| !self.is_made_in(outcome, block));

            outcomes.extend(
                self.premises
                    .edge_facts(from, block)
                    .into_iter()
                    .filter(|(outcome, _)| !outcome.contains_unknown() && self.speaks_of_merge(outcome)),
            );

            block = from;
        }

        outcomes.retain(|(outcome, _)| !self.is_made_in(outcome, block));

        if outcomes.is_empty() {
            return (condition.clone(), block);
        }

        let alternatives = outcomes
            .into_iter()
            .map(|(outcome, holds)| {
                if holds {
                    not(outcome)
                } else {
                    outcome
                }
            })
            .chain([condition.clone()])
            .collect();

        (ExecutionCondition::operation(BoundOperator::LogicalOr, alternatives), block)
    }

    /// Whether a term speaks of a value that gets its name where paths meet.
    fn speaks_of_merge(&self, term: &ExecutionCondition) -> bool {
        match body_name(term) {
            Some(BodyValueName::Joined(..)) => true,
            Some(name) => self
                .premises
                .terms
                .definition(name)
                .is_some_and(|block| self.edges.contains_key(&block) && self.is_named_at_start(term, block)),
            None => term.children().any(|part| self.speaks_of_merge(part)),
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

        let mut condition = condition.clone();

        while let Some(before) = self.before_block(&condition, block) {
            condition = before;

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
                self.add_merge_conditions(&brought_by(&condition, values), *from, seen, inside, wanted);
            }

            if starts_loop {
                inside.pop();
            }

            return;
        }
    }

    /// Returns what has to hold at the start of a block for a condition to hold after it. Nothing before the block can
    /// speak of a value that the block makes, so an ordinary alternative that does has to give way to the others.
    fn before_block(&self, condition: &ExecutionCondition, block: MirBlockId) -> Option<ExecutionCondition> {
        if !self.is_made_in(condition, block) {
            return Some(condition.clone());
        }

        let mut left = condition.disjuncts();

        left.retain(|alternative| alternative.contains_trusted() || !self.is_made_in(alternative, block));

        let is_left = left.iter().all(|alternative| !self.is_made_in(alternative, block));

        left.into_iter()
            .filter(|_| is_left)
            .cloned()
            .reduce(|left, right| ExecutionCondition::operation(BoundOperator::LogicalOr, vec![left, right]))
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

    /// Returns the conditions that evidence from before a merge may show after it, each with the carriers of the evidence
    /// under the names that the merge gives them, and what the type of an input requires when the evidence is that.
    ///
    /// Those are the wanted conditions that speak of the same predicate, and what the evidence itself says of the values
    /// that the merge names. A goal may speak of a value that holds such a value, and then it isn't a wanted condition.
    /// Evidence on a path back to the start of a loop only enters wanted conditions.
    fn entered_conditions(
        &self,
        found: &FoundEvidence,
        assumptions: &Assumptions,
        wanted: &HashMap<MirBlockId, Vec<ExecutionCondition>>,
        predicates: &HashSet<PredicateInstanceData>,
    ) -> Vec<(MergeCondition, Vec<Carrier>, Option<ByType>)> {
        let mut entered = Vec::new();

        for block in self.premises.facts.order() {
            let position = self.premises.facts.position(*block);
            let wanted = wanted.get(block).map_or(&[][..], Vec::as_slice);

            for (from, values) in self.edges.get(block).into_iter().flatten() {
                let is_back = self.premises.facts.position(*from) >= position;

                if is_back && wanted.is_empty() {
                    continue;
                }

                let standing = self.standing_after(found, assumptions, *from, *block);

                self.premises
                    .visit_edge_facts(&found.blocks, *from, *block, &mut |fact: &TrustedFact| {
                        let Some(id) = fact.evidence.filter(|_| standing.supports(fact)) else {
                            return;
                        };

                        let shown = predicates_of([&fact.condition]);

                        let named = (!is_back && !shown.is_disjoint(predicates))
                            .then(|| named_by(&fact.condition, values))
                            .filter(|named| *named != fact.condition);

                        let wanted = wanted
                            .iter()
                            .filter(|wanted| !shown.is_disjoint(&predicates_of([*wanted])))
                            .cloned();

                        for condition in wanted.chain(named) {
                            let by_type = self.evidence[id.index()].by_type;

                            entered.push(((*block, condition), self.named_carriers(&standing, id), by_type));
                        }
                    });
            }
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
        let is_owned = kept.by_type == Some(ByType::Ownership);

        let is_carried = |carrier: &Carrier| {
            kept.carriers
                .iter()
                .any(|kept| kept.value == carrier.value && carrier.parts.iter().all(|part| kept.parts.contains(part)))
        };

        self.edges[&block].iter().all(|(from, values)| {
            let standing = self.standing_after(found, assumptions, *from, block);
            let mut conditions = Vec::new();

            // What the merge keeps ends with the carriers that it names. Only what an input owns keeps what it owns.
            self.premises
                .visit_edge_facts(&found.blocks, *from, block, &mut |fact: &TrustedFact| {
                    if standing.supports(fact)
                        && fact.evidence.is_none_or(|id| {
                            (is_owned || self.evidence[id.index()].by_type != Some(ByType::Ownership))
                                && self.named_carriers(&standing, id).iter().all(is_carried)
                        })
                    {
                        conditions.push(fact.condition.clone());
                    }
                });

            let condition = brought_by(&kept.condition, values);

            conditions.contains(&condition) || {
                let mut facts = self.premises.after_edge(&self.known, *from, block);

                self.add_to(&mut facts, &conditions);

                self.proves(&mut facts, &conditions, &condition)
                    || self
                        .premises
                        .after_edge(&self.known, *from, block)
                        .contradict(&self.premises.groups)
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

/// Returns a condition with the names that a block gives the values that an edge brings into it.
fn named_by(condition: &ExecutionCondition, values: &[(ExecutionCondition, ExecutionCondition)]) -> ExecutionCondition {
    replace(condition, &|term| {
        values.iter().find(|(_, value)| value == term).map(|(name, _)| name.clone())
    })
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

/// Returns the trusted predicates that some conditions speak of.
fn predicates_of<'a>(conditions: impl IntoIterator<Item = &'a ExecutionCondition>) -> HashSet<PredicateInstanceData> {
    let mut parts = Vec::new();

    for condition in conditions {
        add_trusted_parts(condition, &mut parts);
    }

    parts
        .into_iter()
        .flat_map(ExecutionCondition::children)
        .filter_map(|claimed| match claimed.kind() {
            ExecutionConditionKind::Predicate(predicate, _) => Some(*predicate),
            _ => None,
        })
        .collect()
}
