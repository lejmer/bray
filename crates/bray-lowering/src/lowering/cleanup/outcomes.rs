use std::collections::HashMap;
use std::sync::Arc;

use bray_bound_tree::StorageScope;
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirBlockKind, MirCleanupEdge, MirCleanupPhase, MirEdge, MirSourceAnchor, MirStorageKind,
    MirTerminatorKind,
};

use super::control::CleanupDestination;
use super::ordinary::OrdinaryExit;
use super::steps::CleanupStep;
use crate::cleanup_outcome::{CleanupFailure, CleanupOutcome};
use crate::lowering::LoweringError;
use crate::lowering::inputs::{InputExit, InputTemporary};
use crate::lowering::lowerer::Lowerer;

pub(in crate::lowering) enum CleanupStart {
    Broadcast,
    Lifecycle,
    /// A failure in the cleanup of an ordinary exit, which has already cleaned the scopes
    /// deeper than `depth`.
    AfterExit {
        depth: usize,
    },
}

/// The cleanup that runs when a failure leaves scopes of a body.
pub(in crate::lowering) struct AbnormalCleanupMachine {
    outcome: CleanupOutcome,
    /// Where the cleanup of a failure ends, by the block of the `catch` that the failure reaches. `None` stands for the
    /// failures that leave the body. A `catch` has an end of its own, because what the body knows there must not mix
    /// with what it knows at failures elsewhere.
    ends: HashMap<Option<MirBlockId>, MirBlockId>,
    suffixes: HashMap<AbnormalCleanupSuffix, MirBlockId>,
    cancellation_continuations: HashMap<MirBlockId, MirBlockId>,
}

#[derive(Debug, Eq, Hash, PartialEq)]
struct AbnormalCleanupSuffix {
    phase: MirCleanupPhase,
    step: CleanupStep,
    continuation: MirBlockId,
}

impl Lowerer<'_> {
    pub(super) fn cleanup_state_constants(
        &self,
    ) -> Result<(bray_symbols::TypeId, [bray_symbols::ConstantValueId; 4]), LoweringError> {
        let ty = self.representation_type(RepresentationRole::ScalarU32)?;

        CleanupOutcome::state_constants(self.input.semantic_values(), ty).map_err(Into::into)
    }

    pub(in crate::lowering) fn allocate_cleanup_outcome(
        &mut self,
        source: &MirSourceAnchor,
    ) -> Result<CleanupOutcome, LoweringError> {
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;
        let report = self.representation_type(RepresentationRole::PanicReport)?;
        let unit = self.representation_type(RepresentationRole::Unit)?;
        let states = self.cleanup_state_constants()?;

        CleanupOutcome::allocate(
            &mut self.builder,
            source,
            boolean,
            report,
            unit,
            self.input.target().runtime_abi(),
            states,
            MirStorageKind::Temporary,
        )
        .map_err(Into::into)
    }

    pub(in crate::lowering) fn create_cleanup_outcome(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<CleanupOutcome, LoweringError> {
        let outcome = self.allocate_cleanup_outcome(source)?;

        outcome.begin(&mut self.builder, block, source)?;

        Ok(outcome)
    }

    pub(in crate::lowering) fn suspension_cleanup_edge(
        &mut self,
        source: &MirSourceAnchor,
        retention: bray_ir::MirFrameRetention,
    ) -> Result<MirCleanupEdge, LoweringError> {
        let scopes = self.exit_scopes(0..self.active_scopes.len());

        let entry = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::CleanupBroadcast)?;

        let outcome = self
            .create_cleanup_outcome(entry, source)?
            .with_retention(Some(Arc::new(retention)));

        let broadcast = self.seed_pending_failure(
            &outcome,
            entry,
            source,
            CleanupFailure::Cancellation(None),
            CleanupDestination::PropagateCancellation,
        )?;

        self.cleanup_outcome = Some(outcome);

        let temporaries = self.input_cleanup(InputExit::All);

        let lifecycle = self.with_cleanup_exit(bray_ir::MirCleanupExit::Failing, |lowerer| {
            lowerer.resolve_cleanup(broadcast, source, &scopes, &temporaries, None)
        })?;

        let outcome = self
            .cleanup_outcome
            .take()
            .expect("the cleanup of a suspension keeps its collection");

        self.leave_after_cleanup(lifecycle, source, &outcome)?;

        Ok(MirCleanupEdge::new(MirCleanupPhase::TaskCancellation, MirEdge::new(entry, [])))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "abnormal exits retain failure identity, cleanup phase, destination, and abandoned storage"
    )]
    pub(in crate::lowering) fn finish_abnormal_cleanup(
        &mut self,
        start: CleanupStart,
        current: MirBlockId,
        source: &MirSourceAnchor,
        failure: CleanupFailure,
        destination: CleanupDestination,
        scopes: &[StorageScope],
        abandoned: Option<&bray_ir::MirPlace>,
    ) -> Result<(), LoweringError> {
        self.with_cleanup_exit(bray_ir::MirCleanupExit::Failing, |lowerer| {
            lowerer.abnormal_cleanup(start, current, source, failure, destination, scopes, abandoned)
        })
    }

    /// Runs `lower` with `exit` as how control leaves at the cleanup candidates it places.
    pub(super) fn with_cleanup_exit<T>(
        &mut self,
        exit: bray_ir::MirCleanupExit,
        lower: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let enclosing = std::mem::replace(&mut self.cleanup_exit, exit);
        let lowered = lower(self);

        self.cleanup_exit = enclosing;

        lowered
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "abnormal exits retain failure identity, cleanup phase, destination, and abandoned storage"
    )]
    fn abnormal_cleanup(
        &mut self,
        start: CleanupStart,
        current: MirBlockId,
        source: &MirSourceAnchor,
        failure: CleanupFailure,
        destination: CleanupDestination,
        scopes: &[StorageScope],
        abandoned: Option<&bray_ir::MirPlace>,
    ) -> Result<(), LoweringError> {
        let panicking = matches!(failure, CleanupFailure::Panic(_));

        let input_exit = if panicking {
            self.abnormal_input_exit(destination)
        } else {
            InputExit::All
        };

        let mut machine = match self.abnormal_cleanup_machine.take() {
            Some(machine) => machine,
            None => AbnormalCleanupMachine {
                outcome: self.allocate_cleanup_outcome(source)?,
                ends: HashMap::new(),
                suffixes: HashMap::new(),
                cancellation_continuations: HashMap::new(),
            },
        };

        machine.outcome.reset(&mut self.builder, current, source)?;

        let current = self.seed_pending_failure(&machine.outcome, current, source, failure, destination)?;

        // Seeding only moves reports, so the shield can start after the report reaches its slot.
        machine.outcome.enter_shield(&mut self.builder, current, source)?;

        let mut temporaries = self.input_cleanup(input_exit);

        let lifecycle_only = matches!(&start, CleanupStart::Lifecycle);

        let mut lifecycle_steps = match start {
            CleanupStart::AfterExit { depth } => {
                temporaries.retain(|temporary| temporary.scope_depth <= depth);

                // The undelivered transfer precedes the scopes the exit has not cleaned yet.
                let mut steps = Vec::new();

                if let Some(place) = abandoned {
                    steps.push(CleanupStep::abandonment(place, source));
                }

                steps.extend(self.abnormal_cleanup_steps(
                    source,
                    MirCleanupPhase::LifecycleResolution,
                    scopes,
                    &temporaries,
                    None,
                )?);

                steps
            }
            CleanupStart::Broadcast | CleanupStart::Lifecycle => self.abnormal_cleanup_steps(
                source,
                MirCleanupPhase::LifecycleResolution,
                scopes,
                &temporaries,
                abandoned,
            )?,
        };

        let caught = match destination {
            CleanupDestination::Goto(catch) if self.is_caught(destination) => Some(catch),
            _ => None,
        };

        // Nothing can use a borrow after the last cleanup of a failure that leaves the body.
        if caught.is_none() {
            while lifecycle_steps
                .pop_if(|step| matches!(step, CleanupStep::EndScope(_)))
                .is_some()
            {}
        }

        let end = self.abnormal_cleanup_end(&mut machine, source, caught)?;

        let lifecycle = self.shared_abnormal_cleanup_suffix(
            &mut machine,
            source,
            MirCleanupPhase::LifecycleResolution,
            lifecycle_steps,
            end,
        )?;

        if lifecycle_only {
            self.builder.set_terminator(
                current,
                Self::retained_source(source),
                MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                    MirCleanupPhase::LifecycleResolution,
                    MirEdge::new(lifecycle, []),
                )),
            );

            self.abnormal_cleanup_machine = Some(machine);

            return Ok(());
        }

        let cancellation_continuation = self.abnormal_cancellation_continuation(&mut machine, source, lifecycle)?;

        let cancellation_steps =
            self.abnormal_cleanup_steps(source, MirCleanupPhase::TaskCancellation, scopes, &temporaries, abandoned)?;

        let broadcast = self.shared_abnormal_cleanup_suffix(
            &mut machine,
            source,
            MirCleanupPhase::TaskCancellation,
            cancellation_steps,
            cancellation_continuation,
        )?;

        let cleanup = MirCleanupEdge::new(MirCleanupPhase::TaskCancellation, MirEdge::new(broadcast, []));

        let terminator = if panicking {
            MirTerminatorKind::Panic { report: machine.outcome.report(), cleanup }
        } else {
            MirTerminatorKind::CancelCurrentRun { cleanup }
        };

        self.builder.set_terminator(current, Self::retained_source(source), terminator);
        self.abnormal_cleanup_machine = Some(machine);

        Ok(())
    }

    /// Returns the block where the cleanup of a failure ends. Both kinds of failure that leave the body share one, so
    /// their equal cleanup steps do too.
    fn abnormal_cleanup_end(
        &mut self,
        machine: &mut AbnormalCleanupMachine,
        source: &MirSourceAnchor,
        caught: Option<MirBlockId>,
    ) -> Result<MirBlockId, LoweringError> {
        if let Some(end) = machine.ends.get(&caught) {
            return Ok(*end);
        }

        let end = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        let outcome = &machine.outcome;

        if let Some(catch) = caught {
            outcome.end_shield(&mut self.builder, end, source)?;

            self.set_destination(end, source, CleanupDestination::Goto(catch), Some(outcome.report()))?;
        } else {
            self.leave_after_cleanup(end, source, outcome)?;
        }

        machine.ends.insert(caught, end);

        Ok(end)
    }

    fn shared_abnormal_cleanup_suffix(
        &mut self,
        machine: &mut AbnormalCleanupMachine,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        steps: Vec<CleanupStep>,
        mut continuation: MirBlockId,
    ) -> Result<MirBlockId, LoweringError> {
        // Equal steps that continue at the same step end the same values, so exits share them. A frame that suspends in
        // one of them still owns only what the rest of the steps end and what lies outside the exit.
        for step in steps.into_iter().rev() {
            let suffix = AbnormalCleanupSuffix { phase, step: step.clone(), continuation };

            if let Some(entry) = machine.suffixes.get(&suffix).copied() {
                continuation = entry;
                continue;
            }

            let entry = self.builder.push_block(
                Self::retained_source(source),
                match phase {
                    MirCleanupPhase::TaskCancellation => MirBlockKind::CleanupBroadcast,
                    MirCleanupPhase::LifecycleResolution => MirBlockKind::LifecycleResolution,
                },
            )?;

            self.cleanup_outcome = Some(machine.outcome.clone());

            let end = self.push_cleanup_step(entry, source, phase, step, None)?;

            self.cleanup_outcome = None;

            self.builder.set_terminator(
                end,
                Self::retained_source(source),
                MirTerminatorKind::Goto(MirEdge::new(continuation, [])),
            );

            machine.suffixes.insert(suffix, entry);
            continuation = entry;
        }

        Ok(continuation)
    }

    fn abnormal_cancellation_continuation(
        &mut self,
        machine: &mut AbnormalCleanupMachine,
        source: &MirSourceAnchor,
        lifecycle: MirBlockId,
    ) -> Result<MirBlockId, LoweringError> {
        if let Some(block) = machine.cancellation_continuations.get(&lifecycle).copied() {
            return Ok(block);
        }

        let block = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::CleanupBroadcast)?;

        self.builder.set_terminator(
            block,
            Self::retained_source(source),
            MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                MirCleanupPhase::LifecycleResolution,
                MirEdge::new(lifecycle, []),
            )),
        );

        machine.cancellation_continuations.insert(lifecycle, block);

        Ok(block)
    }

    pub(super) fn abnormal_input_exit(&self, destination: CleanupDestination) -> InputExit {
        if let CleanupDestination::Goto(block) = destination
            && let Some(index) = self.catch_targets.iter().position(|target| target.block == block)
        {
            return InputExit::Catch(index + 1);
        }

        InputExit::All
    }

    /// Runs both cleanup phases of an exit with the active collection, and returns the end of lifecycle resolution.
    pub(super) fn resolve_cleanup(
        &mut self,
        broadcast: MirBlockId,
        source: &MirSourceAnchor,
        scopes: &[StorageScope],
        temporaries: &[InputTemporary],
        ordinary: Option<OrdinaryExit<'_>>,
    ) -> Result<MirBlockId, LoweringError> {
        let lifecycle = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        let broadcast = self.push_cleanup_operations(
            broadcast,
            source,
            MirCleanupPhase::TaskCancellation,
            scopes,
            temporaries,
            ordinary,
        )?;

        self.builder.set_terminator(
            broadcast,
            Self::retained_source(source),
            MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                MirCleanupPhase::LifecycleResolution,
                MirEdge::new(lifecycle, []),
            )),
        );

        self.push_cleanup_operations(
            lifecycle,
            source,
            MirCleanupPhase::LifecycleResolution,
            scopes,
            temporaries,
            ordinary,
        )
    }

    /// Leaves the body with the failure that its cleanup collected.
    fn leave_after_cleanup(
        &mut self,
        lifecycle: MirBlockId,
        source: &MirSourceAnchor,
        outcome: &CleanupOutcome,
    ) -> Result<(), LoweringError> {
        let panicked = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        let cancelled = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        let completed = outcome.dispatch(&mut self.builder, lifecycle, source, panicked, cancelled, &mut None)?;

        self.builder.set_terminator(
            completed,
            Self::retained_source(source),
            MirTerminatorKind::Goto(MirEdge::new(cancelled, [])),
        );

        for (block, destination) in [
            (panicked, CleanupDestination::PropagatePanic),
            (cancelled, CleanupDestination::PropagateCancellation),
        ] {
            self.set_destination(block, source, destination, Some(outcome.report()))?;
        }

        Ok(())
    }
}
