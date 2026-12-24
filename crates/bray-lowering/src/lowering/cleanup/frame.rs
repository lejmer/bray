use super::control::CleanupDestination;
use super::steps::CleanupStep;
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirBlockKind, MirCleanupPhase, MirEdge, MirOperand, MirPlace, MirSourceAnchor, MirTerminatorKind,
};

use crate::cleanup_outcome::CleanupOutcome;
use crate::lowering::LoweringError;
use crate::lowering::inputs::InputExit;
use crate::lowering::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(in crate::lowering) fn frame_retention(
        &mut self,
        source: &MirSourceAnchor,
    ) -> Result<bray_ir::MirFrameRetention, LoweringError> {
        let broadcast = self.frame_broadcast(source)?;

        Ok(bray_ir::MirFrameRetention::new(broadcast, self.execution_lane_requirements())
            .with_completion_cleanup(self.completion_cleanup.is_some()))
    }

    /// Whether cleanup here can suspend. Only a frame can, so cleanup elsewhere runs to its end.
    pub(super) fn cleanup_can_suspend(&self) -> bool {
        self.input.unit_kind().protected_frame().is_some() && !self.synchronous_cleanup
    }

    /// Whether ending a value of `ty` here may suspend.
    pub(in crate::lowering) fn end_may_suspend(&self, ty: bray_symbols::TypeId) -> bool {
        self.cleanup_can_suspend()
            && self
                .input
                .cleanup_type(ty)
                .unwrap_or_else(|| panic!("a value of type {ty:?} ends without a checked cleanup shape"))
                .suspends()
    }

    /// Returns what the frame keeps while a cleanup suspends it, or `None` for a cleanup that can't.
    pub(in crate::lowering) fn cleanup_retention(
        &mut self,
        source: &MirSourceAnchor,
        suspends: bool,
    ) -> Result<Option<std::sync::Arc<bray_ir::MirFrameRetention>>, LoweringError> {
        if !suspends {
            return Ok(None);
        }

        self.cleanup_wait_retention(source)
            .map(|retention| Some(std::sync::Arc::new(retention)))
    }

    /// Returns what the frame keeps while cleanup waits for an async finalizer. The task stays on its thread for the
    /// wait, so values that the body keeps across it never change thread.
    pub(in crate::lowering) fn cleanup_wait_retention(
        &mut self,
        source: &MirSourceAnchor,
    ) -> Result<bray_ir::MirFrameRetention, LoweringError> {
        let broadcast = self.frame_broadcast(source)?;

        let lanes = self
            .execution_lane_requirements()
            .into_iter()
            .chain([bray_runtime_interface::ExecutionLaneRequirement::SameThread]);

        Ok(
            bray_ir::MirFrameRetention::new(broadcast, lanes)
                .with_completion_cleanup(self.completion_cleanup.is_some()),
        )
    }

    pub(in crate::lowering) fn lifecycle_retention(
        &mut self,
        source: &MirSourceAnchor,
        invocation: bray_bound_tree::BoundCallResult,
        suspends: bool,
    ) -> Result<Option<std::sync::Arc<bray_ir::MirFrameRetention>>, LoweringError> {
        match invocation {
            bray_bound_tree::BoundCallResult::Immediate(_) => self.cleanup_retention(source, suspends),
            bray_bound_tree::BoundCallResult::LazyFuture(_) => {
                // The just-published awaited state already owns the exact cleanup retention.
                Ok(Some(std::sync::Arc::new(
                    self.frame_states
                        .last()
                        .expect("awaited lifecycle call published its continuation")
                        .retention()
                        .clone(),
                )))
            }
        }
    }

    pub(in crate::lowering) fn frame_completion(
        &mut self,
        source: &MirSourceAnchor,
        result_type: bray_symbols::TypeId,
    ) -> Result<Option<bray_ir::MirFrameStateId>, LoweringError> {
        // A body that returns the present state of a `T?` completes with a value, so the end of the `T` is all it needs.
        let declared_type = self.input.expression_types().callable_result_type().unwrap_or(result_type);

        let Some(_) = self.input_cleanup_phases(declared_type) else {
            return Ok(None);
        };

        assert!(
            self.input_temporaries.is_empty(),
            "completed source frame has no outstanding input temporaries"
        );

        let storage = self.builder.push_storage(
            Self::retained_source(source),
            bray_ir::MirStorageKind::FrameCompletion,
            result_type,
        )?;

        let mut place = bray_ir::MirPlace::new(storage, [], result_type);

        if declared_type != result_type {
            place = place.project(bray_ir::MirProjectionKind::NullableValue, declared_type);
        }

        self.completion_cleanup = Some(Self::retained_place(&place));

        let entry = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::CleanupBroadcast)?;

        let cancelled = self.terminal_state_block(source, super::control::TerminalState::Cancelled)?;

        self.finish_abnormal_cleanup(
            super::CleanupStart::Lifecycle,
            entry,
            source,
            crate::cleanup_outcome::CleanupFailure::Cancellation(None),
            CleanupDestination::Goto(cancelled),
            &[],
            Some(&place),
        )?;

        let broadcast = self.frame_broadcast(source)?;

        let state = self.next_frame_state()?;

        self.frame_states.push(bray_ir::MirFrameState::new(
            state,
            entry,
            bray_ir::MirFrameRetention::new(broadcast, self.execution_lane_requirements())
                .with_completion_cleanup(true),
        ));

        self.completion_cleanup = None;

        Ok(Some(state))
    }

    /// Builds the block that cancels the tasks in a frame's captures before the frame first runs. Every capture holds a
    /// value there, and the body has set no drop flag yet, so the flow checker has nothing to decide.
    pub(in crate::lowering) fn capture_broadcast(
        &mut self,
        source: &MirSourceAnchor,
    ) -> Result<MirBlockId, LoweringError> {
        let places = self
            .entry_owners(MirCleanupPhase::TaskCancellation)
            .into_iter()
            .map(|access| self.place_for_access(access, false))
            .collect::<Result<Vec<_>, _>>()?;

        let steps = places.iter().map(|place| CleanupStep::abandonment(place, source)).collect();

        self.push_broadcast(source, steps)
    }

    /// Builds the block that cancels the tasks a frame owns while it is suspended here. Like an exit, it lists every
    /// owner of the active scopes, and also the values that an exit is carrying out while its cleanup runs. The flow
    /// checker decides which of them hold a value there.
    fn frame_broadcast(&mut self, source: &MirSourceAnchor) -> Result<MirBlockId, LoweringError> {
        let phase = MirCleanupPhase::TaskCancellation;

        let steps = if let Some(place) = self.completion_cleanup.as_ref().map(Self::retained_place) {
            // The body is over, so only its result is left.
            self.input_cleanup_phases(place.ty())
                .filter(|phases| phases.includes_cancellation())
                .map(|_| CleanupStep::abandonment(&place, source))
                .into_iter()
                .collect()
        } else {
            let scopes = self.exit_scopes(0..self.active_scopes.len());
            let temporaries = self.input_cleanup(InputExit::All);

            let mut steps = self.abnormal_cleanup_steps(source, phase, &scopes, &temporaries, None)?;

            steps.extend(CleanupStep::candidates(&mut self.transfers_with_cancellation()));

            steps
        };

        self.push_broadcast(source, steps)
    }

    /// Returns the places that carry values out of scopes, in the order lowering created them, where a value may own
    /// tasks.
    fn transfers_with_cancellation(&self) -> Vec<MirPlace> {
        let mut transfers = self
            .cleanup_transfer_places
            .values()
            .filter(|place| {
                self.input_cleanup_phases(place.ty())
                    .is_some_and(|phases| phases.includes_cancellation())
            })
            .map(Self::retained_place)
            .collect::<Vec<_>>();

        transfers.sort_unstable_by_key(MirPlace::storage);

        transfers
    }

    /// Builds a broadcast block that runs the steps and returns their outcome to the code that requested it.
    fn push_broadcast(
        &mut self,
        source: &MirSourceAnchor,
        steps: Vec<CleanupStep>,
    ) -> Result<MirBlockId, LoweringError> {
        let entry = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::CleanupBroadcast)?;

        if steps.is_empty() {
            self.builder.set_terminator(
                entry,
                Self::retained_source(source),
                MirTerminatorKind::Return { value: None },
            );

            return Ok(entry);
        }

        let (outcome, finish) = self.frame_broadcast_outcome(source)?;

        outcome.begin(&mut self.builder, entry, source)?;

        // This callback has its own incident destinations. A suspended lifecycle
        // operation retains its original pending outcome and continuation.
        let previous = self.cleanup_outcome.replace(outcome);
        let mut block = entry;

        // A broadcast runs only when the frame is cancelled.
        self.with_cleanup_exit(bray_ir::MirCleanupExit::Failing, |lowerer| {
            for step in steps {
                block = lowerer.push_cleanup_step(block, source, MirCleanupPhase::TaskCancellation, step, None)?;
            }

            Ok::<_, LoweringError>(())
        })?;

        self.builder.set_terminator(
            block,
            Self::retained_source(source),
            MirTerminatorKind::Goto(MirEdge::new(finish, [])),
        );

        self.cleanup_outcome = previous;

        Ok(entry)
    }

    fn frame_broadcast_outcome(
        &mut self,
        source: &MirSourceAnchor,
    ) -> Result<(CleanupOutcome, MirBlockId), LoweringError> {
        if let Some((outcome, finish)) = &self.broadcast_outcome {
            // Every state uses the same callback-local storage and completion tail.
            return Ok((outcome.clone(), *finish));
        }

        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;
        let report = self.representation_type(RepresentationRole::PanicReport)?;
        let unit = self.representation_type(RepresentationRole::Unit)?;
        let states = self.cleanup_state_constants()?;

        let outcome = CleanupOutcome::allocate(
            &mut self.builder,
            source,
            boolean,
            report,
            unit,
            self.input.target().runtime_abi(),
            states,
            bray_ir::MirStorageKind::BroadcastLocal,
        )?;

        let finish = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::CleanupBroadcast)?;

        let panicked = self.broadcast_terminal(source, CleanupDestination::PropagatePanic, Some(outcome.report()))?;

        let cancelled =
            self.broadcast_terminal(source, CleanupDestination::PropagateCancellation, Some(outcome.report()))?;

        let completed = outcome.dispatch(&mut self.builder, finish, source, panicked, cancelled, &mut None)?;

        self.builder.set_terminator(
            completed,
            Self::retained_source(source),
            MirTerminatorKind::Return { value: None },
        );

        // The retained descriptor shares immutable paths with subsequent state entries.
        self.broadcast_outcome = Some((outcome.clone(), finish));

        Ok((outcome, finish))
    }

    fn broadcast_terminal(
        &mut self,
        source: &MirSourceAnchor,
        destination: CleanupDestination,
        value: Option<MirOperand>,
    ) -> Result<MirBlockId, LoweringError> {
        let block = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::CleanupBroadcast)?;

        self.set_destination(block, source, destination, value)?;

        Ok(block)
    }
}
