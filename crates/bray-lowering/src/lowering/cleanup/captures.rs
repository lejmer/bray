use std::sync::Arc;

use bray_bound_tree::StorageAccessId;
use bray_ir::{
    MirBlockId, MirBlockKind, MirCaptureCleanup, MirCleanupPhase, MirFrameRetention, MirFrameState, MirFrameStateId,
    MirOperationKind, MirPlace, MirSourceAnchor,
};

use super::control::CleanupDestination;
use crate::cleanup_outcome::CleanupOutcome;
use crate::lowering::LoweringError;
use crate::lowering::lowerer::Lowerer;

/// How the captures of a frame end when its body never runs.
#[derive(Clone, Copy, Eq, PartialEq)]
enum CaptureExit {
    /// Finishes the captures and keeps their storage. The frame may suspend.
    Quiescence,
    /// Finishes the captures and keeps their storage, for synchronous code.
    SynchronousQuiescence,
    /// Ends the captures, for synchronous code.
    Disposal,
    /// Ends quiescent captures.
    Destruction,
}

impl Lowerer<'_> {
    pub(in crate::lowering) fn initial_frame_retention(&self) -> MirFrameRetention {
        MirFrameRetention::new(
            self.initial_broadcast.expect("protected frame retains its capture broadcast"),
            self.execution_lane_requirements(),
        )
    }

    pub(in crate::lowering) fn frame_capture_cleanup(
        &mut self,
        source: &MirSourceAnchor,
    ) -> Result<Option<MirCaptureCleanup>, LoweringError> {
        let ending = self.entry_owners(MirCleanupPhase::LifecycleResolution);

        if ending.is_empty() {
            return Ok(None);
        }

        let quiescing = self.entry_owners(MirCleanupPhase::TaskCancellation);

        let mut suspends = false;

        for access in &ending {
            let owner = self.place_for_access(*access, false)?.ty();

            suspends |= self.end_may_suspend(owner);
        }

        let retention = Arc::new(self.initial_frame_retention());

        let mut entry =
            |accesses: &[StorageAccessId], exit| self.capture_cleanup_entry(source, accesses, exit, &retention);

        let quiescence = entry(&quiescing, CaptureExit::Quiescence)?;
        let destruction = entry(&ending, CaptureExit::Destruction)?;

        let synchronous = match suspends {
            true => Some((
                entry(&quiescing, CaptureExit::SynchronousQuiescence)?,
                entry(&ending, CaptureExit::Disposal)?,
            )),
            false => None,
        };

        Ok(Some(
            MirCaptureCleanup::new(quiescence, destruction).with_synchronous(synchronous),
        ))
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

    fn capture_cleanup_entry(
        &mut self,
        source: &MirSourceAnchor,
        accesses: &[StorageAccessId],
        exit: CaptureExit,
        retention: &Arc<MirFrameRetention>,
    ) -> Result<MirFrameStateId, LoweringError> {
        let entry = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        let state = self.next_frame_state()?;

        // Every entry retains the same capture identities established before publication.
        self.frame_states
            .push(MirFrameState::new(state, entry, retention.as_ref().clone()));

        let outcome = self
            .create_cleanup_outcome(entry, source)?
            .with_retention((exit == CaptureExit::Quiescence).then(|| Arc::clone(retention)));

        outcome.initialize_cancellation(&mut self.builder, entry, source, None)?;

        let mut block = entry;

        for access in accesses {
            let place = self.place_for_access(*access, false)?;

            let operation = match exit {
                CaptureExit::Quiescence | CaptureExit::SynchronousQuiescence => {
                    MirOperationKind::Quiesce { place, collection: None }
                }
                CaptureExit::Destruction => MirOperationKind::Destroy {
                    place,
                    abandoned: Some(bray_ir::MirOperand::Immediate {
                        ty: self.representation_type(bray_compiler_known::RepresentationRole::ScalarBool)?,
                        value: bray_ir::MirImmediateValue::Boolean(true),
                    }),
                    collection: None,
                },
                CaptureExit::Disposal => {
                    block = self.push_synchronous_end(block, source, place, &outcome)?;

                    continue;
                }
            };

            self.builder
                .push_operation(block, Self::retained_source(source), operation, None)?;

            block = outcome.check(&mut self.builder, block, source)?;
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
