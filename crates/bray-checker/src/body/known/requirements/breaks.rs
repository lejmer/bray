use std::collections::{BTreeSet, HashSet, VecDeque};

use bray_bound_tree::StorageProjection;
use bray_ir::{MirBlockId, MirTerminatorKind, MirUnit};
use bray_symbols::{ConstantTermId, SemanticValueStoreError, TypeId};

use super::super::find::BodyPremises;
use super::super::merges::replace;
use super::changed::{ChangedValue, ChangedValues, Seen, ValueTerms, Where};
use crate::body::accesses::{locations, source};
use crate::body::completion::completion_at;
use crate::body::dataflow::{BodyLocation, body_block};
use crate::body::obligations::{TypeRequirementPoint, UnprovenValue};
use crate::body::terms::TermsAt;
use crate::execution_guarantees::decode_condition;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// A condition that the type of a changed value requires, where a body has to prove it and doesn't.
#[derive(Clone, Debug)]
pub(in crate::body::known) struct UnprovenGoal {
    pub(in crate::body::known) value: ChangedValue,
    /// The condition over a value of the type. `None` when it has no form that a body can read.
    pub(in crate::body::known) condition: Option<ConstantTermId>,
    pub(in crate::body::known) at: BodyLocation,
    /// Whether the location doesn't concern the value, as [`ValuePoint::is_released`] says.
    ///
    /// [`ValuePoint::is_released`]: super::points::ValuePoint::is_released
    pub(in crate::body::known) is_released: bool,
}

impl BodyPremises<'_> {
    /// Says what of a type requirement the body doesn't prove. `ended` are the places where evidence for it ended.
    pub(in crate::body::known) fn unproven_value(
        &self,
        goal: &UnprovenGoal,
        trusted: bool,
        ended: impl IntoIterator<Item = BodyLocation>,
    ) -> Result<UnprovenValue, SemanticValueStoreError> {
        // Without an earlier change, the value is new where the body has to prove the condition.
        let change = self
            .last_changes(goal)?
            .into_iter()
            .filter(|change| *change != goal.at)
            .chain(ended)
            .max_by_key(|location| self.source_start(*location))
            .unwrap_or(goal.at);

        // The body can't repair a value any more that it has no reference to, so the value still lacks the condition where
        // the body ends.
        let at = if goal.is_released {
            self.next_end(goal.at)
        } else {
            goal.at
        };

        let block = self.facts.block(at);

        let required_at = if follows_failure(self.unit, block) {
            // A cleanup that only runs after a failure can also be what changes the value.
            let failure = failure_between(self.unit, self.facts.block(change), block).unwrap_or(at);

            source(self.unit, failure).map(TypeRequirementPoint::Failure)
        } else if can_fail(self.unit, at) {
            source(self.unit, at).map(TypeRequirementPoint::Failure)
        } else {
            source(self.unit, at).map(TypeRequirementPoint::Use)
        };

        let change = source(self.unit, change);

        Ok(UnprovenValue {
            change,
            // The rest of the change itself says nothing new.
            required_at: required_at.filter(|required_at| Some(required_at.source()) != change),
            declaration: self.clauses.types[&goal.value.ty].declaration,
            condition: goal.condition,
            trusted,
        })
    }

    /// Returns the position in the source where a location starts, to tell which of several comes last.
    fn source_start(&self, location: BodyLocation) -> Option<u32> {
        source(self.unit, location).map(|source| source.syntax().range().start().bytes())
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

    /// Returns the last change on each path to a goal that the condition depends on. Before that change, no value of the
    /// body had what the condition reads.
    fn last_changes(&self, goal: &UnprovenGoal) -> Result<Vec<BodyLocation>, SemanticValueStoreError> {
        let UnprovenGoal { value, condition, at, .. } = goal;
        let parts = self.parts_read(*condition)?;

        // A value stays the same one when a part of it changes, so its name counts besides the parts.
        let read = |value: &ExecutionCondition| {
            let part = |path: &Vec<StorageProjection>| {
                path.iter().fold(value.clone(), |value, component| value.project(*component))
            };

            std::iter::once(unchanged(value).clone())
                .chain(parts.iter().map(part))
                .collect::<Vec<_>>()
        };

        let mut pending = vec![(*at, value.term.clone())];
        let mut followed = HashSet::new();
        let mut found = Vec::new();

        while let Some((end, term)) = pending.pop() {
            let block = self.facts.block(end);

            if !followed.insert((end, term.clone())) {
                continue;
            }

            let wanted = read(&term);
            let mut last = None;
            let mut is_before = true;

            self.terms.visit_block(block, |location, terms| {
                if is_before
                    && !self
                        .values_of(terms, value.ty)
                        .values
                        .iter()
                        .any(|value| read(&value.term) == wanted)
                {
                    last = Some(location);
                }

                is_before &= location != end;
            });

            if let Some(last) = last {
                found.push(last);

                continue;
            }

            for (from, met) in self.terms.met_values(block).iter() {
                let before = replace(&term, &|part| {
                    met.iter().find(|(name, _)| name == part).map(|(_, held)| held.clone())
                });

                pending.push((BodyLocation::Terminator(*from), before));
            }
        }

        Ok(found)
    }

    /// Returns the paths from a value of a type to what a condition reads of it.
    fn parts_read(
        &self,
        condition: Option<ConstantTermId>,
    ) -> Result<BTreeSet<Vec<StorageProjection>>, SemanticValueStoreError> {
        let mut parts = BTreeSet::new();

        // A condition of a type never names a result, so the name can stand for the value.
        if let Some(condition) = condition {
            let condition = decode_condition(self.constants, condition, &[ExecutionCondition::result()])?;

            add_parts_read(&condition, &mut parts);
        }

        Ok(parts)
    }

    /// Returns the changed values of a type that the body has at a location, wherever it has them.
    fn values_of(&self, terms: &TermsAt<'_>, ty: TypeId) -> ChangedValues<'_> {
        let terms = ValueTerms { contents: terms, owners: None };
        let mut found = ChangedValues::new(None);

        terms.contents.visit_held(|_, held, term| {
            let seen = terms.readable(&Seen { term: term.clone(), owner: None });

            self.add_changed(&seen, held, Where::Anywhere, &mut found);
        });

        found.values.retain(|value| value.ty == ty);

        found
    }
}

/// Returns the value that a value was before some parts of it changed.
fn unchanged(value: &ExecutionCondition) -> &ExecutionCondition {
    match value.kind() {
        ExecutionConditionKind::Constructed(base, _) => unchanged(base),
        _ => value,
    }
}

fn add_parts_read(condition: &ExecutionCondition, parts: &mut BTreeSet<Vec<StorageProjection>>) {
    if let Some(path) = path_from_result(condition) {
        parts.insert(path);

        return;
    }

    for part in condition.children() {
        add_parts_read(part, parts);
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
