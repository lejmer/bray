use bray_bound_tree::StorageAccessId;
use bray_ir::{
    MirBlockId, MirBlockKind, MirCleanupPhase, MirFrameRetention, MirFrameState, MirFrameStateId, MirPlace,
    MirSourceAnchor,
};

use super::control::CleanupDestination;
use crate::cleanup_outcome::CleanupOutcome;
use crate::lowering::LoweringError;
use crate::lowering::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(in crate::lowering) fn initial_frame_retention(&self) -> MirFrameRetention {
        MirFrameRetention::new(
            self.initial_broadcast.expect("protected frame retains its capture broadcast"),
            self.execution_lane_requirements(),
        )
    }

    /// Pushes the entry that ends the captures of a frame whose body never runs, for synchronous code.
    ///
    /// Returns `None` if the end of no capture can wait, because cancelling the frame doesn't suspend then either.
    pub(in crate::lowering) fn synchronous_disposal(
        &mut self,
        source: &MirSourceAnchor,
    ) -> Result<Option<MirFrameStateId>, LoweringError> {
        let captures = self.entry_owners(MirCleanupPhase::LifecycleResolution);

        let mut suspends = false;

        for access in &captures {
            let owner = self.place_for_access(*access, false)?.ty();

            suspends |= self.end_may_suspend(owner);
        }

        if !suspends {
            return Ok(None);
        }

        self.synchronous_disposal_entry(source, &captures).map(Some)
    }

    /// Returns the root accesses of the owners that hold a value when the frame starts and need a cleanup phase, the
    /// last declared first.
    pub(in crate::lowering) fn entry_owners(&self, phase: MirCleanupPhase) -> Vec<StorageAccessId> {
        let storage = self.input.storage_plan();

        self.active_scopes
            .iter()
            .rev()
            .flat_map(|scope| self.scope_owners.get(scope).into_iter().flatten().rev())
            .filter(|(identity, phases)| {
                let needed = match phase {
                    MirCleanupPhase::TaskCancellation => phases.includes_cancellation(),
                    MirCleanupPhase::LifecycleResolution => phases.includes_lifecycle(),
                };

                needed
                    && storage
                        .identity(*identity)
                        .is_some_and(|record| record.is_initialized_at_entry())
            })
            .filter_map(|(identity, _)| storage.root_access(*identity))
            .collect()
    }

    fn synchronous_disposal_entry(
        &mut self,
        source: &MirSourceAnchor,
        captures: &[StorageAccessId],
    ) -> Result<MirFrameStateId, LoweringError> {
        let entry = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        let state = self.next_frame_state()?;

        self.frame_states
            .push(MirFrameState::new(state, entry, self.initial_frame_retention()));

        let outcome = self.create_cleanup_outcome(entry, source)?;

        outcome.initialize_cancellation(&mut self.builder, entry, source, None)?;

        let mut block = entry;

        for access in captures {
            let place = self.place_for_access(*access, false)?;

            block = self.push_synchronous_end(block, source, place, &outcome)?;
        }

        let panicked = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        let cancelled = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        let completed = outcome.dispatch(&mut self.builder, block, source, panicked, cancelled, &mut None)?;

        self.set_destination(completed, source, CleanupDestination::Goto(cancelled), None)?;

        self.set_destination(panicked, source, CleanupDestination::PropagatePanic, Some(outcome.report()))?;

        self.set_destination(
            cancelled,
            source,
            CleanupDestination::PropagateCancellation,
            Some(outcome.report()),
        )?;

        Ok(state)
    }

    /// Ends the value in `place` as a body that isn't a frame does.
    fn push_synchronous_end(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        place: MirPlace,
        outcome: &CleanupOutcome,
    ) -> Result<MirBlockId, LoweringError> {
        // The nested cleanup reports into the same immutable storage paths.
        let enclosing = self.cleanup_outcome.replace(outcome.clone());

        self.synchronous_cleanup = true;

        let ended = self.push_cleanup_action(block, source, MirCleanupPhase::LifecycleResolution, place);

        self.synchronous_cleanup = false;
        self.cleanup_outcome = enclosing;

        ended
    }
}
