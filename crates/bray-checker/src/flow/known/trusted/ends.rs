use std::collections::{BTreeSet, HashSet};

use bray_bound_tree::BoundOperator;
use bray_ir::MirBlockId;

use super::flow::EvidenceFlow;
use super::kept::{MergeCondition, body_name};
use super::model::{AssumptionId, EvidenceId, FoundEvidence, Goal, Standing, TrustedConditions};
use crate::flow::dataflow::{BodyLocation, ForwardAnalysis};
use crate::flow::dense::DenseIndex;
use crate::flow::known::merges::replace;
use crate::flow::known::requirements::{EarlierValue, PathPoint};
use crate::flow::paths::MovePathId;
use crate::flow::terms::{BodyTerms, BodyValueName};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What a goal requires at each point before its call.
struct EarlierConditions {
    conditions: HashSet<MergeCondition>,
    /// The writes that leave a new value in what the conditions speak of.
    writes: Vec<ConditionWrite>,
}

/// A write that gives a value in a condition its name.
struct ConditionWrite {
    location: BodyLocation,
    /// The condition with the value from before the write.
    before: ExecutionCondition,
    after: ExecutionCondition,
}

/// A trusted condition inside another condition.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct TrustedPart<'a> {
    condition: &'a ExecutionCondition,
    /// Whether the whole condition says that it holds, and not that it doesn't.
    holds: bool,
}

impl EvidenceFlow<'_, '_> {
    /// Returns the operations that ended evidence for a goal before its location, or that broke what it assumes.
    pub(super) fn evidence_ends(
        &self,
        found: &FoundEvidence,
        goal: &Goal,
        owners: &BodyTerms<'_>,
    ) -> BTreeSet<BodyLocation> {
        let TrustedConditions { premises, evidence, assumptions, .. } = self.conditions;

        let held = self.held_in(&found.standing_at(self, goal.location));
        let is_held = |condition: &&ExecutionCondition| holds_in(condition, &held);

        // The end of evidence for what holds again at the goal isn't why the goal fails.
        let mut required = goal.required.iter().filter(|part| !is_held(part)).collect::<Vec<_>>();

        if required.is_empty() {
            required = goal.required.iter().collect();
        }

        // A value has another name before a write to it, and before the paths to the call meet.
        let EarlierConditions { conditions, writes } =
            self.conditions.conditions_before(goal.location, &required, owners);

        let required = required
            .into_iter()
            .chain(conditions.iter().map(|(_, condition)| condition))
            .flat_map(trusted_parts)
            .collect::<HashSet<_>>();

        let shows = |part: &TrustedPart<'_>| {
            required.iter().any(|required| {
                part.holds == required.holds
                    && match (
                        self.conditions.reached(part.condition),
                        self.conditions.reached(required.condition),
                    ) {
                        (Some(known), Some(wanted)) => known.claim == wanted.claim && known.base() == wanted.base(),
                        _ => part == required,
                    }
            })
        };

        // What a declaration requires holds until the body breaks it, whatever becomes of the evidence at its start.
        let is_kept = goal.assumed.is_some() && goal.value.is_none();

        let matching = (0..evidence.len())
            .filter(|_| !is_kept)
            .map(EvidenceId::from_index)
            .flat_map(|id| {
                trusted_parts(&evidence[id.index()].condition)
                    .into_iter()
                    .map(move |part| (id, part))
            })
            .filter(|(_, part)| shows(part))
            .collect::<Vec<_>>();

        // A value that the body changed itself still had what its type requires until something broke that.
        let assumed = (0..assumptions.len())
            .map(AssumptionId)
            .filter(|id| {
                let condition = assumptions[id.0].condition.without_owners();

                goal.assumed == Some(*id)
                    || required
                        .iter()
                        .any(|part| part.holds && part.condition.without_owners() == condition)
            })
            .collect::<Vec<_>>();

        if matching.is_empty() && assumed.is_empty() {
            return BTreeSet::new();
        }

        // Each part of a condition before and after a write to what it speaks of.
        let written = writes
            .iter()
            .flat_map(|write| {
                let parts = trusted_parts(&write.before).into_iter().zip(trusted_parts(&write.after));

                parts.map(|(before, after)| (write.location, before, after))
            })
            .collect::<Vec<_>>();

        let is_renewed = |location: BodyLocation, ended: &TrustedPart<'_>| {
            let promised = self
                .conditions
                .steps
                .get(&location)
                .into_iter()
                .flat_map(|step| &step.completed)
                .flat_map(|id| trusted_parts(&evidence[id.index()].condition))
                .collect::<Vec<_>>();

            promised.contains(ended)
                || written
                    .iter()
                    .any(|(at, before, after)| *at == location && *before == *ended && promised.contains(after))
        };

        // What evidence says of an old value doesn't hold of the value that a write leaves.
        let mut ends = written
            .iter()
            .filter(|(location, before, _)| {
                let standing = found.standing_at(self, *location);

                matching.iter().any(|(id, part)| part == before && stands(&standing, *id))
                    && !is_renewed(*location, before)
            })
            .map(|(location, ..)| *location)
            .collect::<BTreeSet<_>>();

        let call = goal.location;
        let block = premises.facts.block(call);

        for from in premises.facts.order() {
            let leads_back = self.leads_to(*from, block);

            if !leads_back && *from != block {
                continue;
            }

            let mut is_before = true;

            found.standing.replay(self, premises.unit, *from, |location, state| {
                is_before &= *from != block || location != call;

                if !is_before && !leads_back {
                    return;
                }

                let standing = state.as_ref().expect("an ordered block is reachable");
                let mut after = standing.clone();

                // An earlier round of a loop may have broken what the goal assumes at the same place.
                assumed.iter().for_each(|id| {
                    after.broken.remove(id);
                });

                match location {
                    BodyLocation::Operation(id) => {
                        self.run(&mut after, id);

                        // The end of a scope explains itself, so it isn't reported.
                        if !self.conditions.ended_after.contains_key(&id) {
                            self.check_carriers(&mut after, self.conditions.held.after.get(&id));
                        }
                    }
                    BodyLocation::Terminator(block) => {
                        let mut left = Some(after);

                        self.apply_terminator(&mut left, block, premises.block(block).terminator().kind());

                        after = left.expect("the state stays reachable");
                    }
                }

                let breaks_assumed = assumed.iter().any(|id| after.broken.contains(id));

                if breaks_assumed
                    || matching
                        .iter()
                        .any(|(id, part)| stands(standing, *id) && !stands(&after, *id) && !is_renewed(location, part))
                {
                    ends.insert(location);
                }
            });
        }

        ends
    }

    /// Whether the evidence at a point says each trusted part of what an earlier value has to satisfy.
    pub(super) fn shows(&self, found: &FoundEvidence, point: PathPoint, value: &EarlierValue) -> bool {
        let standing = match point {
            PathPoint::Before(location) => found.standing_at(self, location),
            PathPoint::Edge(from, to) => {
                let mut standing = Some(found.standing_at(self, BodyLocation::Terminator(from)));

                self.apply_terminator(&mut standing, from, self.conditions.premises.block(from).terminator().kind());

                let mut standing = standing.expect("the state stays reachable");

                self.cross(&mut standing, from, to);

                standing
            }
        };

        let held = self.held_in(&standing);

        value.conditions.iter().all(|condition| holds_in(condition, &held))
    }

    /// Returns what the evidence says that stands at a point.
    fn held_in(&self, standing: &Standing) -> Vec<ExecutionCondition> {
        let evidence = &self.conditions.evidence;

        (0..evidence.len())
            .map(EvidenceId::from_index)
            .filter(|id| stands(standing, *id) && !standing.waiting.contains_key(id))
            .map(|id| evidence[id.index()].condition.without_owners())
            .collect()
    }

    /// Whether a path leads from the end of a block to the start of another.
    fn leads_to(&self, from: MirBlockId, to: MirBlockId) -> bool {
        let mut pending = vec![to];
        let mut seen = BTreeSet::new();

        while let Some(block) = pending.pop() {
            for before in self.conditions.premises.facts.predecessors(block) {
                if *before == from {
                    return true;
                }

                if seen.insert(*before) {
                    pending.push(*before);
                }
            }
        }

        false
    }
}

impl TrustedConditions<'_, '_> {
    /// Returns what a goal requires at its location and, with the names that values have there, before each write to them.
    fn conditions_before(
        &self,
        location: BodyLocation,
        required: &[&ExecutionCondition],
        owners: &BodyTerms<'_>,
    ) -> EarlierConditions {
        let mut conditions = HashSet::new();

        self.add_goal_conditions(location, required.iter().copied(), &mut conditions, &mut Vec::new());

        let mut pending = conditions.iter().cloned().collect::<Vec<_>>();
        let mut followed = HashSet::new();
        let mut writes = Vec::new();

        while let Some((_, condition)) = pending.pop() {
            let mut written = Vec::new();

            add_written(&condition, &mut written);

            for (name, location, path) in written {
                if !followed.insert(name.clone()) {
                    continue;
                }

                let place = self.premises.facts.move_paths().place(self.premises.unit.unit(), path);

                let held = owners.at(location, |terms| terms.place(&place)).as_owner();
                let earlier = replace(&condition, &|term| (*term == name).then(|| held.clone()));
                let mut before = HashSet::new();

                self.add_merge_conditions(
                    &earlier,
                    self.premises.facts.block(location),
                    &mut before,
                    &mut Vec::new(),
                    &mut Vec::new(),
                );

                pending.extend(before.into_iter().filter(|found| conditions.insert(found.clone())));

                writes.push(ConditionWrite {
                    location,
                    before: earlier,
                    after: condition.clone(),
                });
            }
        }

        EarlierConditions { conditions, writes }
    }
}

/// Adds the values in a condition that got their name from a write that the check doesn't follow.
fn add_written(condition: &ExecutionCondition, into: &mut Vec<(ExecutionCondition, BodyLocation, MovePathId)>) {
    if let Some(BodyValueName::Written(location, path)) = body_name(condition) {
        into.push((condition.clone(), location, path));
    }

    for part in condition.children() {
        add_written(part, into);
    }
}

/// Returns the trusted conditions that a condition is made of. Where it denies one, evidence for that one doesn't show it.
fn trusted_parts(condition: &ExecutionCondition) -> Vec<TrustedPart<'_>> {
    let mut parts = Vec::new();

    add_trusted_parts(condition, true, &mut parts);

    parts
}

fn add_trusted_parts<'a>(condition: &'a ExecutionCondition, holds: bool, into: &mut Vec<TrustedPart<'a>>) {
    match condition.kind() {
        ExecutionConditionKind::Trusted(_) => into.push(TrustedPart { condition, holds }),
        ExecutionConditionKind::Operation(BoundOperator::LogicalNot, parts) => {
            parts.iter().for_each(|part| add_trusted_parts(part, !holds, into));
        }
        ExecutionConditionKind::Operation(BoundOperator::LogicalAnd | BoundOperator::LogicalOr, parts) => {
            parts.iter().for_each(|part| add_trusted_parts(part, holds, into));
        }
        // Another operation, such as a comparison with a result, may say either.
        ExecutionConditionKind::Operation(_, parts) => {
            for part in parts.iter() {
                add_trusted_parts(part, holds, into);
                add_trusted_parts(part, !holds, into);
            }
        }
        _ => {}
    }
}

/// Whether conditions that hold say each trusted part of another condition.
fn holds_in(condition: &ExecutionCondition, held: &[ExecutionCondition]) -> bool {
    let condition = condition.without_owners();

    trusted_parts(&condition)
        .iter()
        .all(|part| held.iter().any(|held| trusted_parts(held).contains(part)))
}

fn stands(standing: &Standing, id: EvidenceId) -> bool {
    standing.evidence.get(&id).is_some_and(Option::is_some)
}
