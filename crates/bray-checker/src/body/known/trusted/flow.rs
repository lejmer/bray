use bray_ir::{MirBlockId, MirOperation, MirOperationId, MirSuccessor, MirTerminatorKind};

use super::model::{Available, Claim, Definition, Evidence, EvidenceFlow};
use crate::body::dataflow::{BodyLocation, ForwardAnalysis};
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::known::find::CheckedOutcome;
use crate::body::known::memory::{
    MemoryChange, MemoryChangeKind, Origins, is_handed_over, is_known_outside, may_overlap,
};
use crate::execution_guarantees::Dependence;

impl EvidenceFlow<'_, '_> {
    /// Ends the evidence about values that get their names at a point of the body.
    fn rename(&self, available: &mut Available, definition: Definition) {
        self.retain(available, |evidence, _| !evidence.renamed.contains(&definition));
    }

    fn retain(&self, available: &mut Available, keep: impl Fn(&Evidence, &Origins) -> bool) {
        let ended = available
            .evidence
            .iter()
            .filter(|id| !keep(&self.evidence[id.index()], &available.shared))
            .collect::<Vec<_>>();

        ended.into_iter().for_each(|id| available.evidence.remove(id));
    }

    /// Applies what a location does before its operation completes.
    pub(super) fn start(&self, available: &mut Available, location: BodyLocation) {
        let step = self.steps.get(&location);

        for id in step.iter().flat_map(|step| &step.started) {
            available.evidence.insert(*id);
        }

        for change in step.iter().flat_map(|step| &step.changes) {
            available.shared.extend(&change.shared);

            self.retain(available, |evidence, shared| {
                !evidence.claims.iter().any(|claim| claim.ends_at(change, shared))
            });
        }

        self.rename(available, Definition::At(location));
    }

    fn complete(&self, available: &mut Available, operation: MirOperationId) {
        let step = self.steps.get(&BodyLocation::Operation(operation));

        for id in step.iter().flat_map(|step| &step.completed) {
            available.evidence.insert(*id);
        }
    }

    /// Returns the check of how the last operation of a block ended, when its terminator makes one.
    fn checked_outcome(&self, block: MirBlockId) -> Option<(MirOperationId, CheckedOutcome<'_>)> {
        let last = *self.premises.block(block).operations().last()?;

        Some((last, self.premises.checked_outcome(block, last)?))
    }
}

impl Claim {
    /// Whether a change of raw memory can make the claim false.
    fn ends_at(&self, change: &MemoryChange, shared: &Origins) -> bool {
        let is_reached = match change.kind {
            MemoryChangeKind::OtherCode { outside } => {
                is_handed_over(&self.memory, &change.changed) || outside && is_known_outside(&self.memory, shared)
            }
            _ => may_overlap(&self.memory, &change.changed, shared),
        };

        let is_affected = match change.kind {
            MemoryChangeKind::OtherCode { .. } | MemoryChangeKind::End => true,
            MemoryChangeKind::MoveOut => self.dependence == Dependence::Contents,
            // A store leaves a value of the same type where there was one.
            MemoryChangeKind::Store(value) => self.dependence == Dependence::Contents && self.value != Some(value),
        };

        is_reached && is_affected
    }
}

impl ForwardAnalysis for EvidenceFlow<'_, '_> {
    type State = Option<Available>;

    fn unreached(&self) -> Self::State {
        None
    }

    fn entry(&self) -> Self::State {
        let mut evidence = DenseSet::empty(self.evidence.len());

        self.entry.iter().for_each(|id| evidence.insert(*id));

        Some(Available { evidence, shared: Origins::new() })
    }

    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, _: &MirOperation) {
        let Some(available) = state else {
            return;
        };

        self.start(available, BodyLocation::Operation(id));

        let block = self.premises.facts.block(BodyLocation::Operation(id));

        // Only the edges of a checked outcome say whether the call completed.
        if self.checked_outcome(block).is_none_or(|(last, _)| last != id) {
            self.complete(available, id);
        }
    }

    fn apply_terminator(&self, state: &mut Self::State, block: MirBlockId, _: &MirTerminatorKind) {
        if let Some(available) = state {
            self.start(available, BodyLocation::Terminator(block));
        }
    }

    fn apply_edge(&self, state: &mut Self::State, block: MirBlockId, successor: &MirSuccessor<'_>) {
        let Some(available) = state else {
            return;
        };

        if let Some((call, outcome)) = self.checked_outcome(block)
            && outcome.completes_into(successor.target())
        {
            self.complete(available, call);
        }

        let merged = self.merged_after(available, block, successor.target());

        self.rename(available, Definition::StartOf(successor.target()));

        merged.into_iter().for_each(|id| available.evidence.insert(id));
    }

    fn join(&self, state: &mut Self::State, _: MirBlockId, incoming: &Self::State) -> bool {
        let Some(incoming) = incoming else {
            return false;
        };

        let Some(available) = state else {
            *state = Some(incoming.clone());

            return true;
        };

        let before = (available.evidence.clone(), available.shared.len());

        available.evidence.intersect_with(&incoming.evidence);
        available.shared.extend(&incoming.shared);

        (&before.0, before.1) != (&available.evidence, available.shared.len())
    }
}
