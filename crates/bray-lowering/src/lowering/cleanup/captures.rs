use std::sync::Arc;

use bray_bound_tree::StorageAccessId;
use bray_ir::{
    MirBlockKind, MirCleanupPhase, MirFrameRetention, MirFrameState, MirFrameStateId, MirOperationKind, MirSourceAnchor,
};

use super::control::CleanupDestination;
use crate::lowering::LoweringError;
use crate::lowering::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(in crate::lowering) fn initial_frame_retention(&self) -> MirFrameRetention {
        let initialized = self.storages.iter().filter_map(|(identity, storage)| {
            self.input
                .storage_plan()
                .identity(*identity)
                .expect("lowered capture retains its checked identity")
                .is_initialized_at_entry()
                .then_some(*storage)
        });

        MirFrameRetention::new(
            self.initial_broadcast.expect("protected frame retains its capture broadcast"),
            self.execution_lane_requirements(),
            initialized,
        )
        .with_affinity(self.frame_affinity())
    }

    pub(in crate::lowering) fn frame_capture_cleanup(
        &mut self,
        source: &MirSourceAnchor,
    ) -> Result<Option<(MirFrameStateId, MirFrameStateId)>, LoweringError> {
        let destruction = self.entry_owners(MirCleanupPhase::LifecycleResolution);

        if destruction.is_empty() {
            return Ok(None);
        }

        let quiescence = self.entry_owners(MirCleanupPhase::TaskCancellation);

        let retention = Arc::new(self.initial_frame_retention());
        let quiescence = self.capture_cleanup_entry(source, &quiescence, false, &retention)?;
        let destruction = self.capture_cleanup_entry(source, &destruction, true, &retention)?;

        Ok(Some((quiescence, destruction)))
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
        destroying: bool,
        retention: &Arc<MirFrameRetention>,
    ) -> Result<MirFrameStateId, LoweringError> {
        let entry = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        let state = self.next_frame_state()?;

        // Both entries retain the same capture identities established before publication.
        self.frame_states
            .push(MirFrameState::new(state, entry, retention.as_ref().clone()));

        let outcome = self.create_cleanup_outcome(entry, source)?;
        let outcome = outcome.with_retention((!destroying).then(|| Arc::clone(retention)));

        outcome.initialize_cancellation(&mut self.builder, entry, source, None)?;

        let mut block = entry;

        for access in accesses {
            let place = self.place_for_access(*access, false)?;

            let operation = if destroying {
                MirOperationKind::Destroy {
                    place,
                    abandoned: Some(bray_ir::MirOperand::Immediate {
                        ty: self.representation_type(bray_compiler_known::RepresentationRole::ScalarBool)?,
                        value: bray_ir::MirImmediateValue::Boolean(true),
                    }),
                    collection: None,
                }
            } else {
                MirOperationKind::Quiesce { place, collection: None }
            };

            self.push_operation(block, Self::retained_source(source), operation, None)?;
            block = outcome.check(&mut self.builder, block, source, false)?;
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
}
