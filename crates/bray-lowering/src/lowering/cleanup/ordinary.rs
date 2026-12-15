use bray_bound_tree::AnyBoundNodeId;
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirCleanupExit, MirEdge, MirOperand, MirOperationKind, MirPlace, MirSourceAnchor, MirStorageKind,
    MirStoreKind, MirTerminatorKind,
};
use bray_symbols::TypeId;

use super::control::{CleanupDestination, ParameterScopeCleanup, TerminalState};
use crate::cleanup_outcome::CleanupFailure;
use crate::lowering::LoweringError;
use crate::lowering::inputs::InputExit;
use crate::lowering::lowerer::Lowerer;

/// An ordinary exit, whose cleanup ends at the exit node with a pending value.
#[derive(Clone, Copy)]
pub(super) struct OrdinaryExit<'a> {
    pub(super) exit: AnyBoundNodeId,
    pub(super) coverage: ParameterScopeCleanup,
    pub(super) pending: Option<&'a MirPlace>,
    /// Whether the exit completes the callable with the pending value.
    pub(super) returning: bool,
}

impl Lowerer<'_> {
    #[expect(
        clippy::too_many_arguments,
        reason = "ordinary exits join their destination, depth, exit node, coverage, retained value, and completion"
    )]
    pub(super) fn finish_ordinary_cleanup(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        destination: CleanupDestination,
        value: Option<(MirOperand, TypeId)>,
        exit: AnyBoundNodeId,
        scope_depth: usize,
        coverage: ParameterScopeCleanup,
        returning: bool,
    ) -> Result<(), LoweringError> {
        let pending = match value {
            Some((value, ty)) => {
                let kind = if matches!(destination, CleanupDestination::Return) {
                    MirStorageKind::Return
                } else {
                    MirStorageKind::Temporary
                };

                let place = self.cleanup_transfer_place(source, kind, ty)?;

                self.builder.push_operation(
                    current,
                    Self::retained_source(source),
                    MirOperationKind::Store {
                        kind: MirStoreKind::Initialize,
                        destination: Self::retained_place(&place),
                        value,
                    },
                    None,
                )?;

                Some(place)
            }
            None => None,
        };

        let ordinary = OrdinaryExit {
            exit,
            coverage,
            pending: pending.as_ref(),
            returning,
        };

        // A panic in the cleanup of scopes inside a catch reaches that catch, so each crossed
        // catch ends a segment of the exit and dispatches the segment's collection.
        let mut current = current;
        let mut upper = self.active_scopes.len();

        loop {
            let lower = self
                .catch_targets
                .iter()
                .rev()
                .find(|catch| catch.scope_depth < upper)
                .map_or(scope_depth, |catch| catch.scope_depth.max(scope_depth));

            current = self.finish_exit_segment(current, source, lower..upper, ordinary)?;

            if lower == scope_depth {
                break;
            }

            upper = lower;
        }

        self.set_ordinary_destination(
            current,
            source,
            destination,
            pending.as_ref().map(|place| MirOperand::Move(Self::retained_place(place))),
            scope_depth,
            exit,
        )
    }

    /// Cleans the scopes in `depths` with one collection, then continues where the collection
    /// stayed normal and routes a panic or cancellation from the segment's outer depth.
    fn finish_exit_segment(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        depths: std::ops::Range<usize>,
        ordinary: OrdinaryExit<'_>,
    ) -> Result<MirBlockId, LoweringError> {
        let scopes = self.exit_scopes(depths.clone());

        let mut temporaries = self.input_cleanup(InputExit::Scope(depths.start));

        temporaries.retain(|temporary| temporary.scope_depth <= depths.end);

        if temporaries.is_empty() && scopes.iter().all(|scope| !self.scope_has_cleanup(*scope)) {
            self.end_scopes(current, &scopes);

            return Ok(current);
        }

        let continued = self.builder.block_kind(current);
        let outcome = self.create_cleanup_outcome(current, source)?;
        let broadcast = self.begin_cleanup_broadcast(current, source)?;
        let previous = self.cleanup_outcome.replace(outcome);

        let exit = match ordinary.pending {
            Some(pending) if ordinary.returning => MirCleanupExit::Returning(pending.storage()),
            _ => MirCleanupExit::Successful,
        };

        let resolved = self.with_cleanup_exit(exit, |lowerer| {
            lowerer.resolve_cleanup(broadcast, source, &scopes, &temporaries, Some(ordinary))
        });

        let outcome = std::mem::replace(&mut self.cleanup_outcome, previous)
            .expect("an ordinary exit segment keeps its collection");

        let lifecycle = resolved?;
        let kind = self.builder.block_kind(lifecycle);
        let panicked = self.builder.push_block(Self::retained_source(source), kind)?;
        let cancelled = self.builder.push_block(Self::retained_source(source), kind)?;

        let completed = outcome.dispatch(&mut self.builder, lifecycle, source, panicked, cancelled, &mut None)?;
        let completed = self.forward_cleanup_incidents(completed, source, &outcome, &mut None)?;

        let panic = self
            .catch_targets
            .iter()
            .rev()
            .find(|catch| catch.scope_depth <= depths.start)
            .map(|catch| (CleanupDestination::Goto(catch.block), catch.scope_depth));

        let (panic, panic_depth) = match panic {
            Some(panic) => panic,
            None if self.input.unit_kind().protected_frame().is_some() => (
                CleanupDestination::Goto(self.terminal_state_block(
                    source,
                    TerminalState::Panicked(self.representation_type(RepresentationRole::PanicReport)?),
                )?),
                0,
            ),
            None => (CleanupDestination::PropagatePanic, 0),
        };

        let cancellation = if self.input.unit_kind().protected_frame().is_some() {
            CleanupDestination::Goto(self.terminal_state_block(source, TerminalState::Cancelled)?)
        } else {
            CleanupDestination::PropagateCancellation
        };

        // The ends that the body check leaves decide later which of the routes can run.
        for (block, failure, destination, depth) in [
            (panicked, CleanupFailure::Panic(outcome.report()), panic, panic_depth),
            (cancelled, CleanupFailure::Cancellation(Some(outcome.report())), cancellation, 0),
        ] {
            // A cleanup of the body's locals leaves the parameters to a later cleanup, so a
            // failure that leaves the callable exits the parameters as well, broadcast included.
            let parameters = depth == 0 && ordinary.coverage == ParameterScopeCleanup::Locals;

            let exited = if depth < depths.start {
                self.exit_scopes(depth..depths.start)
            } else if parameters {
                self.exit_scopes(0..1)
            } else {
                Vec::new()
            };

            let finish = |lowerer: &mut Self| {
                lowerer.finish_abnormal_cleanup(
                    super::CleanupStart::AfterExit { depth: depths.start },
                    block,
                    source,
                    failure,
                    destination,
                    &exited,
                    ordinary.pending,
                )
            };

            if parameters {
                self.after_body_locals(finish)?;
            } else {
                finish(self)?;
            }
        }

        // The exit's cleanup is over, so what follows runs like the code before it.
        let next = self.builder.push_block(Self::retained_source(source), continued)?;

        self.builder.set_terminator(
            completed,
            Self::retained_source(source),
            MirTerminatorKind::Goto(MirEdge::new(next, [])),
        );

        Ok(next)
    }

    fn cleanup_transfer_place(
        &mut self,
        source: &MirSourceAnchor,
        kind: MirStorageKind,
        ty: TypeId,
    ) -> Result<MirPlace, LoweringError> {
        let key = (kind.clone(), ty);

        if let Some(place) = self.cleanup_transfer_places.get(&key) {
            return Ok(Self::retained_place(place));
        }

        let storage = self.builder.push_storage(Self::retained_source(source), kind, ty)?;

        let place = MirPlace::new(storage, [], ty);

        self.cleanup_transfer_places.insert(key, Self::retained_place(&place));

        Ok(place)
    }
}
