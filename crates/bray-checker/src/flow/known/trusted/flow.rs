use std::collections::BTreeSet;
use std::collections::btree_map::Entry;
use std::rc::Rc;

use bray_ir::{MirBlockId, MirOperation, MirOperationId, MirOperationKind, MirSuccessor, MirTerminatorKind};
use bray_symbols::TypeId;

use super::model::{
    AssumptionId, Assumptions, Carrier, Claim, Evidence, EvidenceId, HeldValue, Standing, TrustedConditions,
};
use crate::execution_guarantees::Dependence;
use crate::execution_guarantees::parts::{follow, overlay};
use crate::flow::dataflow::{BodyLocation, ForwardAnalysis};
use crate::flow::dense::{DenseIndex, DenseSet};
use crate::flow::facts::block_index;
use crate::flow::known::changes::{MemoryChange, MemoryChangeKind};
use crate::flow::known::find::CheckedOutcome;
use crate::flow::known::origins::{Extent, Origin, Origins, is_handed_over, is_known_outside, may_overlap};
use crate::flow::terms::{BodyValueName, NamePoint};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Finds which evidence still stands at each point of a body.
///
/// Evidence ends where an operation can make false what it says about memory, where a call may say the opposite, and
/// where the body no longer has one of its carriers. A point where paths meet keeps evidence that some paths established, if it hasn't ended on any of them.
/// The facts there say on which paths it holds.
pub(super) struct EvidenceFlow<'find, 'body> {
    pub(super) conditions: &'find TrustedConditions<'find, 'body>,
    pub(super) assumptions: &'find Assumptions,
    /// The evidence that the facts at the start of each block speak of.
    pub(super) mentioned: &'find [DenseSet<EvidenceId>],
}

impl EvidenceFlow<'_, '_> {
    fn establish(&self, standing: &mut Standing, id: EvidenceId) {
        let carriers = &self.conditions.evidence[id.index()].carriers;
        let names = carriers.iter().map(|carrier| carrier.value.clone()).collect();

        standing.evidence.insert(id, Some(names));
    }

    /// Ends the evidence that has a carrier which isn't among the values that the body has after an operation.
    pub(super) fn check_carriers(&self, standing: &mut Standing, operation: MirOperationId) {
        let held = self.conditions.held.after.get(&operation).map_or(&[][..], |held| &**held);

        for (id, names) in &mut standing.evidence {
            let evidence = &self.conditions.evidence[id.index()];

            *names = names.as_ref().and_then(|names| {
                evidence
                    .carriers
                    .iter()
                    .zip(&**names)
                    .map(|(carrier, name)| self.current_name(held, evidence, carrier, name))
                    .collect()
            });
        }
    }

    /// Returns what a carrier is called among the values that the body has. `None` when the body doesn't have it.
    ///
    /// A write that the check doesn't follow, or a merge of paths after one, gives a value or a value that holds it a new
    /// name, but the body still has the value. Evidence that speaks only of raw memory follows it to that name where the
    /// parts that it speaks of stay the same, because a change of the memory ends such evidence on its own.
    fn current_name(
        &self,
        held: &[HeldValue],
        evidence: &Evidence,
        carrier: &Carrier,
        name: &ExecutionCondition,
    ) -> Option<ExecutionCondition> {
        if self.conditions.holds(held, &carrier.named(name)) {
            return Some(name.clone());
        }

        let renamed = renamed(held, carrier, name)?;

        self.conditions.speaks_of_memory(&evidence.condition).then_some(renamed)
    }

    /// Applies what a location does to raw memory. A call keeps what the type of an input requires of it, unless it
    /// replaces the input, which the carriers tell.
    fn change(&self, standing: &mut Standing, location: BodyLocation) {
        let changes = self.conditions.steps.get(&location).map_or(&[][..], |step| &step.changes);

        // Evidence that two ranges of values share none tells which claims an access through a pointer leaves.
        let apart = if changes.iter().any(|change| change.reached.is_some()) {
            standing
                .evidence
                .iter()
                .filter(|(id, names)| !standing.waiting.contains_key(id) && self.names_as_established(**id, names))
                .flat_map(|(id, _)| &self.conditions.evidence[id.index()].apart)
                .collect()
        } else {
            Vec::new()
        };

        let is_call = match location {
            BodyLocation::Operation(id) => {
                !matches!(self.conditions.premises.operation(id).kind(), MirOperationKind::Memory(_))
            }
            BodyLocation::Terminator(_) => false,
        };

        let plain = &self.conditions.premises.trusted.plain;

        for change in changes {
            let Standing { evidence, shared, broken, .. } = standing;

            shared.extend(&change.shared);

            let is_kept_by_call = is_call && matches!(change.kind, MemoryChangeKind::OtherCode { .. });

            // Code that can't replace a value keeps what its type requires.
            if !matches!(change.kind, MemoryChangeKind::OtherCode { .. }) {
                let ends = |claims: &[Claim]| claims.iter().any(|claim| claim.ends_at(change, shared, &apart, plain));

                broken.extend(
                    (0..)
                        .map(AssumptionId)
                        .zip(&self.conditions.assumptions)
                        .filter(|(_, assumption)| ends(&assumption.claims))
                        .map(|(id, _)| id),
                );
            }

            for (id, names) in evidence {
                // A claim speaks of what its evidence named only while the evidence still has those names.
                let apart = if self.names_as_established(*id, names) {
                    &apart[..]
                } else {
                    &[]
                };

                let evidence = &self.conditions.evidence[id.index()];

                if is_kept_by_call && evidence.by_type.is_some() {
                    continue;
                }

                if evidence.claims.iter().any(|claim| claim.ends_at(change, shared, apart, plain)) {
                    *names = None;
                }
            }
        }
    }

    /// Whether evidence still has the names that its carriers had where the body established it.
    pub(super) fn names_as_established(&self, id: EvidenceId, names: &Option<Rc<[ExecutionCondition]>>) -> bool {
        let carriers = &self.conditions.evidence[id.index()].carriers;

        names
            .as_ref()
            .is_some_and(|names| carriers.iter().map(|carrier| &carrier.value).eq(names.iter()))
    }

    /// Applies what an operation itself does, before a scope ends after it.
    pub(super) fn run(&self, standing: &mut Standing, id: MirOperationId) {
        self.check_assumptions(standing, BodyLocation::Operation(id));

        for goal in self.conditions.required.get(&id).into_iter().flatten() {
            if self.assumptions.goals.contains(goal) {
                for id in &self.conditions.goals[*goal].evidence {
                    self.establish(standing, *id);
                }
            }
        }

        self.change(standing, BodyLocation::Operation(id));
        self.end_contradicted(standing, id);

        let block = self.conditions.premises.facts.block(BodyLocation::Operation(id));

        // Only the edges of a checked outcome say whether the call completed.
        if self.checked_outcome(block).is_none_or(|(last, _)| last != id) {
            self.complete(standing, id);
        }
    }

    /// Lets the body assume again what a goal at a location checks.
    fn check_assumptions(&self, standing: &mut Standing, location: BodyLocation) {
        for id in self.conditions.checked.get(&location).into_iter().flatten() {
            standing.broken.remove(id);
        }
    }

    /// Lets the body assume what the types of the values that get their name at a point require of them.
    fn start_assumptions(&self, standing: &mut Standing, point: NamePoint) {
        standing
            .broken
            .retain(|id| self.conditions.assumptions[id.0].named_at != Some(point));
    }

    /// Ends what is known about the memory of variables that go out of scope.
    fn end(&self, standing: &mut Standing, variables: &Origins) {
        for (id, names) in &mut standing.evidence {
            let claims = &self.conditions.evidence[id.index()].claims;

            if claims.iter().any(|claim| !claim.memory.is_disjoint(variables)) {
                *names = None;
            }
        }
    }

    fn complete(&self, standing: &mut Standing, operation: MirOperationId) {
        let Some(step) = self.conditions.steps.get(&BodyLocation::Operation(operation)) else {
            return;
        };

        for id in &step.completed {
            self.establish(standing, *id);

            if self.conditions.premises.cleanups.awaits(operation) {
                standing.waiting.insert(*id, operation);

                continue;
            }

            // What a type requires of a value holds again once the body establishes it, such as by putting a value back.
            let Standing { broken, .. } = standing;
            let established = &self.conditions.evidence[id.index()].condition;

            broken.retain(|broken| self.conditions.assumptions[broken.0].condition != *established);
        }
    }

    /// Takes the evidence over an edge between two blocks, with the names that the second block gives its carriers.
    pub(super) fn cross(&self, standing: &mut Standing, from: MirBlockId, to: MirBlockId) {
        if let Some((call, outcome)) = self.checked_outcome(from)
            && outcome.completes_into(to)
        {
            self.complete(standing, call);
        }

        if !standing.waiting.is_empty() {
            let completed = self.conditions.premises.cleanups.completed(from, to);

            standing.waiting.retain(|_, call| !completed.contains(call));
        }

        self.start_assumptions(standing, NamePoint::After(BodyLocation::Terminator(from)));
        self.start_assumptions(standing, NamePoint::Meeting(to));

        let at_end = self.conditions.ended_at_end.get(&from);
        let at_start = self.conditions.ended_at_start.get(&to);

        for ended in at_end.into_iter().chain(at_start) {
            self.end(standing, ended);
        }

        let held = self.conditions.held.at_start.get(&to).map_or(&[][..], |held| &**held);

        for (id, names) in &mut standing.evidence {
            let evidence = &self.conditions.evidence[id.index()];

            *names = names.as_ref().and_then(|names| {
                evidence
                    .carriers
                    .iter()
                    .zip(&**names)
                    .map(|(carrier, name)| {
                        // A name that the second block gives belongs to a value from before the edge.
                        if !self.conditions.is_named_at_start(name, to)
                            && self.conditions.holds(held, &carrier.named(name))
                        {
                            return Some(name.clone());
                        }

                        let met = self.conditions.met_name(&carrier.named(name), from, to)?;

                        self.current_name(held, evidence, carrier, &met)
                    })
                    .collect()
            });
        }
    }

    /// Returns the check of how the last operation of a block ended, when its terminator makes one.
    fn checked_outcome(&self, block: MirBlockId) -> Option<(MirOperationId, CheckedOutcome<'_>)> {
        let last = *self.conditions.premises.block(block).operations().last()?;

        Some((last, self.conditions.premises.checked_outcome(block, last)?))
    }
}

impl Claim {
    /// Whether a change of raw memory can make the claim false, where evidence says that the ranges in `apart` share no
    /// value.
    pub(super) fn ends_at(
        &self,
        change: &MemoryChange,
        shared: &Origins,
        apart: &[&[Extent; 2]],
        plain: &BTreeSet<TypeId>,
    ) -> bool {
        let speaks_of_values = matches!(self.dependence, Dependence::Contents | Dependence::Cleanup);

        let is_reached = match change.kind {
            MemoryChangeKind::OtherCode { outside } => {
                // Only the owner of memory may end it, but code outside the body may know how to change its contents. What
                // the inputs lead to is lent to the body for the call, so other code changes it only through pointers that
                // the body hands over. What a call gave the body, other code may still know.
                let is_known = is_known_outside(&self.memory, shared)
                    || speaks_of_values && self.memory.iter().any(|origin| matches!(origin, Origin::Given(_)));

                // A pointer that came from code outside the body can lead to all memory that such code got before.
                let is_returned = change.changed.contains(&Origin::Outside) && is_known_outside(&self.memory, shared);

                let is_handed_over = change.changed.iter().any(|origin| is_handed_over(&self.memory, *origin));

                is_handed_over || is_returned || outside && is_known
            }
            _ if self.owner.as_ref().is_some_and(|owner| owner.is_apart(&change.pointed)) => false,
            // An allocation that a value owns is no storage of the body, and nobody else borrows it.
            _ if self.owner.is_some()
                && change.is_lent
                && (change.changed.iter().all(|origin| matches!(origin, Origin::Storage(_)))
                    || !self.memory.contains(&Origin::Anywhere)) =>
            {
                !self.memory.is_disjoint(&change.changed)
            }
            _ => may_overlap(&self.memory, &change.changed, shared) && !self.is_apart(change, apart),
        };

        let is_affected = match change.kind {
            MemoryChangeKind::OtherCode { .. } | MemoryChangeKind::End => true,
            // What moves out of storage for a value, or into it, leaves the storage.
            MemoryChangeKind::MoveOut(Some(moved)) if self.is_storage => {
                self.dependence == Dependence::Contents && self.value == Some(moved)
            }
            MemoryChangeKind::Store(_) if self.is_storage && self.dependence == Dependence::Contents => false,
            MemoryChangeKind::MoveOut(_) => self.dependence == Dependence::Contents,
            // A store leaves a value of the same type where there was one.
            MemoryChangeKind::Store(value) => match self.dependence {
                Dependence::Contents => self.value != Some(value),
                Dependence::Cleanup => !plain.contains(&value),
                Dependence::Nothing | Dependence::Memory => false,
            },
        };

        is_reached && is_affected
    }

    /// Whether the ranges in `apart` show that an access through a pointer reaches none of the values of the claim.
    fn is_apart(&self, change: &MemoryChange, apart: &[&[Extent; 2]]) -> bool {
        let (Some(spoken), Some(reached)) = (&self.extent, &change.reached) else {
            return false;
        };

        apart.iter().any(|[left, right]| {
            left.covers(spoken) && right.covers(reached) || left.covers(reached) && right.covers(spoken)
        })
    }
}

impl ForwardAnalysis for EvidenceFlow<'_, '_> {
    type State = Option<Standing>;

    fn unreached(&self) -> Self::State {
        None
    }

    fn entry(&self) -> Self::State {
        let mut standing = Standing::default();

        for id in &self.conditions.entry {
            self.establish(&mut standing, *id);
        }

        Some(standing)
    }

    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, _: &MirOperation) {
        let Some(standing) = state else {
            return;
        };

        self.run(standing, id);
        self.start_assumptions(standing, NamePoint::After(BodyLocation::Operation(id)));

        if let Some(ended) = self.conditions.ended_after.get(&id) {
            self.end(standing, ended);
        }

        self.check_carriers(standing, id);
    }

    fn apply_terminator(&self, state: &mut Self::State, block: MirBlockId, _: &MirTerminatorKind) {
        if let Some(standing) = state {
            self.check_assumptions(standing, BodyLocation::Terminator(block));
            self.change(standing, BodyLocation::Terminator(block));
        }
    }

    fn apply_edge(&self, state: &mut Self::State, block: MirBlockId, successor: &MirSuccessor<'_>) {
        let Some(standing) = state else {
            return;
        };

        let target = successor.target();

        self.cross(standing, block, target);

        // Nothing is broken where no execution gets.
        if self.conditions.untaken.contains(&(block, target)) {
            standing.broken.clear();
        }

        // What an earlier round of a loop established says nothing about the values of the next one.
        let mentioned = &self.mentioned[block_index(target)];

        standing.evidence.retain(|id, _| mentioned.contains(*id));
        standing.waiting.retain(|id, _| mentioned.contains(*id));

        for id in self.assumptions.kept.get(&target).into_iter().flatten() {
            self.establish(standing, *id);
        }
    }

    fn join(&self, state: &mut Self::State, _: MirBlockId, incoming: &Self::State) -> bool {
        let Some(incoming) = incoming else {
            return false;
        };

        let Some(standing) = state else {
            *state = Some(incoming.clone());

            return true;
        };

        let shared = standing.shared.len();

        standing.shared.extend(&incoming.shared);

        let broken = standing.broken.len();

        standing.broken.extend(&incoming.broken);

        let mut changed = standing.shared.len() > shared || standing.broken.len() > broken;

        let Standing { evidence, waiting, .. } = incoming;

        for (id, incoming) in evidence {
            let incoming_call = waiting.get(id);

            match standing.evidence.entry(*id) {
                Entry::Vacant(entry) => {
                    entry.insert(incoming.clone());
                    standing.waiting.extend(incoming_call.map(|call| (*id, *call)));

                    changed = true;
                }
                Entry::Occupied(mut entry) => {
                    // A carrier has one name after the paths have met, and evidence waits for one call.
                    let is_same = entry.get() == incoming && standing.waiting.get(id) == incoming_call;

                    if entry.get().is_some() && !is_same {
                        entry.insert(None);

                        changed = true;
                    }
                }
            }
        }

        changed
    }
}

/// Returns the new name of the value that a carrier names, when the parts that the carrier speaks of stay the same. The
/// body gave the value or a value that holds it a new name, or moved it into a value that it has.
fn renamed(held: &[HeldValue], carrier: &Carrier, name: &ExecutionCondition) -> Option<ExecutionCondition> {
    let mut root = name;
    let mut path = Vec::new();

    loop {
        match root.kind() {
            ExecutionConditionKind::Projection(part, whole) => {
                path.push(*part);
                root = whole;
            }
            // A value with some parts replaced is where the value that it was is.
            ExecutionConditionKind::Constructed(base, _) => root = base,
            _ => break,
        }
    }

    path.reverse();

    let keeps_parts =
        |current: &ExecutionCondition| carrier.parts.iter().all(|part| follow(current, part) == follow(name, part));

    held.iter().find_map(|value| {
        let is_root = overlay(&value.value).0 == overlay(root).0 || is_renamed(&value.value, root);
        let current = follow(&value.value, &path);

        // A merge names a value by itself, and the value that the body has there says what its parts are.
        if is_root && (overlay(&current).0 == overlay(name).0 || keeps_parts(&current)) {
            return Some(current);
        }

        // A value that the body moved keeps its parts where it is now.
        (1..=path.len())
            .map(|start| follow(&value.value, &path[start..]))
            .find(|current| keeps_parts(current))
    })
}

/// Whether a value is what the storage that a name stands for holds now, after a write that the check doesn't follow, or
/// a merge of paths, gave the storage or a part of it a new name.
fn is_renamed(value: &ExecutionCondition, name: &ExecutionCondition) -> bool {
    let path = |term: &ExecutionCondition| match overlay(term).0.kind() {
        ExecutionConditionKind::BodyValue(name, _) | ExecutionConditionKind::BodyOwner(name, _) => match name {
            BodyValueName::Entry(path) | BodyValueName::Written(_, path) | BodyValueName::Joined(_, path) => {
                Some(*path)
            }
            _ => None,
        },
        _ => None,
    };

    path(value).is_some_and(|stored| path(name) == Some(stored))
}
