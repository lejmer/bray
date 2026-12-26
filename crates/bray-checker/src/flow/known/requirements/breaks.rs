use std::collections::{BTreeSet, HashSet, VecDeque};

use bray_bound_tree::StorageProjection;
use bray_ir::{MirBlockId, MirTerminatorKind, MirUnit};
use bray_source::StablePosition;
use bray_symbols::{ConstantTermId, SemanticValueStoreError, TypeId};

use super::super::find::BodyPremises;
use super::super::merges::replace;
use super::changed::{ChangedValue, ChangedValues, OtherChanges, Seen, ValueTerms, Where};
use crate::execution_guarantees::decode_condition;
use crate::flow::accesses::{locations, source};
use crate::flow::completion::completion_at;
use crate::flow::dataflow::{BodyLocation, body_block};
use crate::flow::terms::TermsAt;
use crate::flow::unproven::{RequirementPoint, UnprovenValue};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// A condition that the type of a changed value requires, where a body has to prove it and doesn't.
#[derive(Clone, Debug)]
pub(in crate::flow::known) struct UnprovenGoal {
    pub(in crate::flow::known) value: ChangedValue,
    /// The condition over a value of the type. `None` when it has no form that a body can read.
    pub(in crate::flow::known) condition: Option<ConstantTermId>,
    pub(in crate::flow::known) at: BodyLocation,
    /// Whether the location doesn't concern the value, as [`ValuePoint::is_released`] says.
    ///
    /// [`ValuePoint::is_released`]: super::points::ValuePoint::is_released
    pub(in crate::flow::known) is_released: bool,
}

impl BodyPremises<'_> {
    /// Says what of a type requirement the body doesn't prove. `ended` are the places where evidence for a trusted one
    /// ended. `is_shown` says whether what an earlier value has to satisfy holds at a point of the body.
    pub(in crate::flow::known) fn unproven_value(
        &self,
        goal: &UnprovenGoal,
        ended: Option<BTreeSet<BodyLocation>>,
        is_shown: impl Fn(PathPoint, &EarlierValue) -> bool,
    ) -> Result<UnprovenValue, SemanticValueStoreError> {
        let trusted = ended.is_some();
        let ended = ended.unwrap_or_default();

        let (repaired, breaks) = self
            .last_changes(goal, &ended, is_shown)?
            .into_iter()
            .filter(|change| change.at != goal.at)
            .partition::<Vec<_>, _>(|change| change.is_repaired);

        let locations = |changes: Vec<LastChange>| changes.into_iter().map(|change| change.at).collect::<Vec<_>>();

        // Another path can repair the value, so what leaves the condition unproven counts first. No path leads from a
        // destructor to where the fields of its value end. Without an earlier change, the value is new where the body has
        // to prove the condition.
        let change = [
            locations(breaks),
            locations(repaired),
            ended.into_iter().collect(),
        ]
        .into_iter()
        .find(|changes| !changes.is_empty())
        .into_iter()
        .flatten()
        .max_by_key(|location| self.source_start(*location))
        .unwrap_or(goal.at);

        // The body can't repair a value any more that it has no reference to, so the value still lacks the condition where
        // the body ends.
        let at = if goal.is_released {
            self.next_end(goal.at)
        } else {
            goal.at
        };

        let required_at = self.requirement_point(change, at);
        let change = source(self.unit, change);

        Ok(UnprovenValue {
            change,
            // The rest of the change itself says nothing new.
            required_at: required_at.filter(|required_at| Some(required_at.source()) != change),
            declaration: self.clauses.types[&goal.value.ty].declaration,
            condition: goal.condition,
            trusted,
            is_only_reached: false,
        })
    }

    /// Returns where a condition has to hold again after a change: at `at`, or at the failure that leads there.
    pub(in crate::flow::known) fn requirement_point(
        &self,
        change: BodyLocation,
        at: BodyLocation,
    ) -> Option<RequirementPoint> {
        let block = self.facts.block(at);

        if follows_failure(self.unit, block) {
            // A cleanup that only runs after a failure can also be what changes the value.
            let failure = failure_between(self.unit, self.facts.block(change), block).unwrap_or(at);

            source(self.unit, failure).map(RequirementPoint::Failure)
        } else if can_fail(self.unit, at) {
            source(self.unit, at).map(RequirementPoint::Failure)
        } else {
            source(self.unit, at).map(RequirementPoint::Use)
        }
    }

    /// Returns the position in the source where a location starts, to tell which of several comes last.
    fn source_start(&self, location: BodyLocation) -> Option<StablePosition> {
        source(self.unit, location).map(|source| source.range().start())
    }

    /// Returns the nearest place after a location where the body completes, or else where it can fail, or else the
    /// location itself.
    fn next_end(&self, location: BodyLocation) -> BodyLocation {
        let ends = |is_end: &dyn Fn(BodyLocation) -> bool| {
            normal_blocks(self.unit, self.facts.block(location))
                .flat_map(|block| locations(self.unit, block))
                .find(|location| is_end(*location))
        };

        ends(&|location| completion_at(self.unit, location).is_some())
            .or_else(|| ends(&|location| can_fail(self.unit, location)))
            .unwrap_or(location)
    }

    /// Returns the last change on each path to a goal that can leave its condition unproven. That is where evidence ended,
    /// or where the value got what the condition reads.
    fn last_changes(
        &self,
        goal: &UnprovenGoal,
        ended: &BTreeSet<BodyLocation>,
        is_shown: impl Fn(PathPoint, &EarlierValue) -> bool,
    ) -> Result<Vec<LastChange>, SemanticValueStoreError> {
        // A condition of a type never names a result, so the name can stand for the value.
        let condition = goal
            .condition
            .map(|condition| decode_condition(self.constants, condition, &[ExecutionCondition::result()]))
            .transpose()?;

        let mut parts = condition.iter().flat_map(ExecutionCondition::conjuncts).collect::<Vec<_>>();
        let mut paths = paths_read(&parts);

        let value = ReadParts::of(&goal.value.term, &paths);

        let missing = parts
            .iter()
            .copied()
            .filter(|part| !is_shown(PathPoint::Before(goal.at), &value.required(&[part])))
            .collect::<Vec<_>>();

        // A change to what only the other parts read breaks nothing.
        if !missing.is_empty() {
            paths = paths_read(&missing);
            parts = missing;
        }

        let mut pending = vec![Step {
            end: goal.at,
            wanted: ReadParts::of(&goal.value.term, &paths),
            is_named: false,
            is_repaired: false,
        }];

        let mut followed = HashSet::new();
        let mut found = Vec::new();

        while let Some(Step { end, wanted, is_named, is_repaired }) = pending.pop() {
            let is_untouched = wanted.is_untouched();

            // A changed value is followed only as long as the body has it. An untouched one can have another name in each
            // round of a loop, as `items[i]` does, so it counts once for each block. That puts an end to this.
            let changed = (!is_untouched).then(|| wanted.clone());

            if !followed.insert((end, changed, is_named, is_repaired)) {
                continue;
            }

            let block = self.facts.block(end);
            let mut last_ended = None;
            let mut last_unnamed = None;
            let mut is_before = true;
            let mut position = 0;

            self.terms.visit_block(block, |location, terms| {
                if is_before {
                    if location != goal.at && ended.contains(&location) {
                        last_ended = Some((position, location));
                    }

                    let is_named = self
                        .values_of(terms, goal.value.ty)
                        .values
                        .iter()
                        .any(|value| ReadParts::of(&value.term, &paths) == wanted);

                    if !is_named {
                        last_unnamed = Some((position, location));
                    }
                }

                is_before &= location != end;
                position += 1;
            });

            // A value counts as changed only from its first change on, which can be a change to what the condition doesn't
            // read. A value that is new in the body counts from the start.
            let is_named = is_named || last_unnamed.is_none_or(|(_, location)| location != end);

            let last_unnamed = last_unnamed.filter(|_| !is_untouched || is_named && wanted.parts.is_empty());

            if let Some((_, at)) = last_ended.max(last_unnamed) {
                found.push(LastChange { at, is_repaired });

                continue;
            }

            for (from, met) in self.terms.met_values(block).iter() {
                let before =
                    wanted.replaced(&|part| met.iter().find(|(name, _)| name == part).map(|(_, held)| held.clone()));

                pending.push(Step {
                    end: BodyLocation::Terminator(*from),
                    is_named: is_named && before == wanted,
                    // What happened before the condition held again didn't break it.
                    is_repaired: is_repaired
                        || !parts.is_empty() && is_shown(PathPoint::Edge(*from, block), &before.required(&parts)),
                    wanted: before,
                });
            }
        }

        Ok(found)
    }

    /// Returns the changed values of a type that the body has at a location, wherever it has them.
    fn values_of(&self, terms: &TermsAt<'_>, ty: TypeId) -> ChangedValues<'_> {
        let terms = ValueTerms { contents: terms, owners: None };
        let mut found = ChangedValues::new(OtherChanges::None);

        for (holder, held) in self.terms.holders() {
            if let Some(term) = terms.contents.held(holder) {
                let seen = terms.readable(&Seen { term, owner: None });

                self.add_changed(&seen, held, Where::Anywhere, &mut found);
            }
        }

        found.values.retain(|value| value.ty == ty);

        found
    }
}

/// A part of the way back from a goal: what is wanted at the end of a block.
struct Step {
    end: BodyLocation,
    wanted: ReadParts,
    /// Whether a value of the body has what is wanted later on the path.
    is_named: bool,
    /// Whether the condition holds later on the path.
    is_repaired: bool,
}

/// The last change on a path to a goal.
struct LastChange {
    at: BodyLocation,
    /// Whether the condition held again after the change.
    is_repaired: bool,
}

/// A point on a path through a body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::flow::known) enum PathPoint {
    Before(BodyLocation),
    /// Once the edge from the first block to the second is taken.
    Edge(MirBlockId, MirBlockId),
}

/// A value that a body had before a goal.
pub(in crate::flow::known) struct EarlierValue {
    /// The value before some parts of it changed.
    pub(in crate::flow::known) base: ExecutionCondition,
    /// What the type requires of the value.
    pub(in crate::flow::known) conditions: Vec<ExecutionCondition>,
}

/// What a condition reads of a value. Two values with the same parts satisfy the condition alike.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ReadParts {
    /// The value before some parts of it changed. A value stays the same one when a part of it changes.
    base: ExecutionCondition,
    parts: Vec<(Vec<StorageProjection>, ExecutionCondition)>,
}

impl ReadParts {
    fn of(value: &ExecutionCondition, paths: &BTreeSet<Vec<StorageProjection>>) -> Self {
        Self {
            base: unchanged(value).clone(),
            parts: paths.iter().map(|path| (path.clone(), part_at(value, path))).collect(),
        }
    }

    /// Whether nothing changed what the condition reads since the value got its name.
    fn is_untouched(&self) -> bool {
        self.parts.iter().all(|(path, part)| *part == part_at(&self.base, path))
    }

    fn replaced(&self, replacement: &impl Fn(&ExecutionCondition) -> Option<ExecutionCondition>) -> Self {
        let replaced = |(path, part): &(Vec<StorageProjection>, _)| (path.clone(), replace(part, replacement));

        Self {
            base: unchanged(&replace(&self.base, replacement)).clone(),
            parts: self.parts.iter().map(replaced).collect(),
        }
    }

    /// Returns this value with what conditions about a result require of it.
    fn required(&self, conditions: &[&ExecutionCondition]) -> EarlierValue {
        let read = |term: &ExecutionCondition| {
            let read = path_from_result(term)?;

            self.parts.iter().find(|(path, _)| *path == read).map(|(_, part)| part.clone())
        };

        EarlierValue {
            base: self.base.clone(),
            conditions: conditions.iter().map(|condition| replace(condition, &read)).collect(),
        }
    }
}

fn part_at(value: &ExecutionCondition, path: &[StorageProjection]) -> ExecutionCondition {
    path.iter().fold(value.clone(), |value, component| value.project(*component))
}

/// Returns the value that a value was before some parts of it changed.
fn unchanged(value: &ExecutionCondition) -> &ExecutionCondition {
    match value.kind() {
        ExecutionConditionKind::Constructed(base, _) => unchanged(base),
        _ => value,
    }
}

/// Returns the paths from a result to what conditions read of it.
fn paths_read(conditions: &[&ExecutionCondition]) -> BTreeSet<Vec<StorageProjection>> {
    let mut paths = BTreeSet::new();

    for condition in conditions {
        add_paths_read(condition, &mut paths);
    }

    paths
}

/// Adds the paths from a result to what a condition reads of it.
fn add_paths_read(condition: &ExecutionCondition, paths: &mut BTreeSet<Vec<StorageProjection>>) {
    if let Some(path) = path_from_result(condition) {
        paths.insert(path);

        return;
    }

    for part in condition.children() {
        add_paths_read(part, paths);
    }
}

fn path_from_result(condition: &ExecutionCondition) -> Option<Vec<StorageProjection>> {
    match condition.kind() {
        ExecutionConditionKind::Result => Some(Vec::new()),
        ExecutionConditionKind::Projection(component, value) => {
            let mut path = path_from_result(value)?;

            path.push(*component);

            Some(path)
        }
        _ => None,
    }
}

/// Whether only a panic or a cancellation leads to a block.
fn follows_failure(unit: &MirUnit, block: MirBlockId) -> bool {
    // Nothing in the body leads to the block that ends the fields of a value after its destructor.
    normal_blocks(unit, unit.entry()).all(|normal| normal != block)
        && failure_between(unit, unit.entry(), block).is_some()
}

/// Whether the body leaves a block here when something panics or is cancelled.
fn can_fail(unit: &MirUnit, at: BodyLocation) -> bool {
    let BodyLocation::Terminator(block) = at else {
        return false;
    };

    let mut can_fail = false;

    for_each_successor(unit, block, |_, fails| can_fail |= fails);

    can_fail
}

/// Returns the first place after a change where the body can fail and then get to a block that only failures lead to.
fn failure_between(unit: &MirUnit, change: MirBlockId, block: MirBlockId) -> Option<BodyLocation> {
    normal_blocks(unit, change)
        .find(|from| {
            let mut pending = Vec::new();
            let mut followed = HashSet::new();

            for_each_successor(unit, *from, |target, fails| pending.extend(fails.then_some(target)));

            while let Some(reached) = pending.pop() {
                if reached == block {
                    return true;
                }

                if followed.insert(reached) {
                    for_each_successor(unit, reached, |target, _| pending.push(target));
                }
            }

            false
        })
        .map(BodyLocation::Terminator)
}

/// Returns the blocks that a block leads to without a failure, the nearest first, starting with itself.
fn normal_blocks(unit: &MirUnit, start: MirBlockId) -> impl Iterator<Item = MirBlockId> {
    let mut pending = VecDeque::from([start]);
    let mut followed = HashSet::from([start]);

    std::iter::from_fn(move || {
        let block = pending.pop_front()?;

        for_each_successor(unit, block, |target, fails| {
            if !fails && followed.insert(target) {
                pending.push_back(target);
            }
        });

        Some(block)
    })
}

/// Visits the blocks after a block, each with whether a panic or a cancellation leads there.
fn for_each_successor(unit: &MirUnit, block: MirBlockId, mut visit: impl FnMut(MirBlockId, bool)) {
    let terminator = body_block(unit, block).terminator().kind();

    let completed = match terminator {
        MirTerminatorKind::Panic { .. } | MirTerminatorKind::CancelCurrentRun { .. } => None,
        MirTerminatorKind::Suspend { resume, .. } => Some(resume.target()),
        MirTerminatorKind::ForwardRunResult { edges, .. } => Some(edges.completed().target()),
        MirTerminatorKind::CheckCallOutcome { completed, .. } => Some(completed.target()),
        _ => {
            terminator.for_each_successor(|target| visit(target, false));

            return;
        }
    };

    terminator.for_each_successor(|target| visit(target, completed != Some(target)));
}
