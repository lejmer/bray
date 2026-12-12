use std::borrow::Borrow;
use std::sync::Arc;

use bray_bound_tree::{AnyBoundNodeId, StorageScope};
use bray_ir::{MirBlockId, MirCleanupPhase, MirEdge, MirOperationKind, MirPlace, MirSourceAnchor, MirTerminatorKind};

use super::ordinary::OrdinaryExit;
use crate::lowering::LoweringError;
use crate::lowering::inputs::InputTemporary;
use crate::lowering::lowerer::Lowerer;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::lowering) enum CleanupStep<Temporary = InputTemporary> {
    ScopedExit(bray_bound_tree::BoundExpressionId),
    Place {
        place: MirPlace,
        source: MirSourceAnchor,
    },
    /// The receiver of the destructor being lowered, which its owner ends.
    Receiver(MirPlace),
    /// Owners whose cleanup the body check decides.
    Candidates(Arc<[MirPlace]>),
    Temporary(Temporary),
}

impl<Temporary> CleanupStep<Temporary> {
    /// Takes a run of owners whose cleanup the body check decides, or returns `None` when the run is empty.
    pub(super) fn candidates(run: &mut Vec<MirPlace>) -> Option<Self> {
        (!run.is_empty()).then(|| Self::Candidates(std::mem::take(run).into()))
    }
}

impl CleanupStep {
    pub(super) fn abandonment(place: &MirPlace, source: &MirSourceAnchor) -> Self {
        Self::Place {
            place: Lowerer::retained_place(place),
            source: Lowerer::retained_source(source),
        }
    }
}

impl CleanupStep<&InputTemporary> {
    pub(super) fn into_owned(self) -> CleanupStep {
        match self {
            CleanupStep::ScopedExit(expression) => CleanupStep::ScopedExit(expression),
            CleanupStep::Place { place, source } => CleanupStep::Place { place, source },
            CleanupStep::Receiver(place) => CleanupStep::Receiver(place),
            CleanupStep::Candidates(owners) => CleanupStep::Candidates(owners),
            CleanupStep::Temporary(temporary) => CleanupStep::Temporary(temporary.clone()),
        }
    }
}

impl Lowerer<'_> {
    /// Returns the scopes at `depths` of the active scopes, innermost first.
    pub(in crate::lowering) fn exit_scopes(&self, depths: std::ops::Range<usize>) -> Vec<StorageScope> {
        let scopes = self.active_scopes.get(depths.clone()).unwrap_or_else(|| {
            panic!(
                "lowering cleanup contract violated: scope depths {depths:?} exceed {} active scopes",
                self.active_scopes.len()
            )
        });

        scopes.iter().rev().copied().collect()
    }

    /// Whether leaving a scope may end an owner or run a with exit.
    pub(in crate::lowering) fn scope_has_cleanup(&self, scope: StorageScope) -> bool {
        self.scoped_uses.contains_key(&scope) || !self.scope_owner_list(scope).is_empty()
    }

    /// Returns the owners a scope ends, in declaration order. A transfer that a failure abandons ends with the scope
    /// that the failure leaves.
    fn scope_owner_list(
        &self,
        scope: StorageScope,
    ) -> Vec<(bray_bound_tree::StorageIdentityId, bray_bound_tree::AsyncCleanupPhases)> {
        match scope {
            StorageScope::AbandonedTransfer { value, .. } => self
                .input
                .owner_cleanup_phases(value)
                .map(|phases| vec![(value, phases)])
                .unwrap_or_default(),
            _ => self.scope_owners.get(&scope).cloned().unwrap_or_default(),
        }
    }

    /// Pushes the steps of one cleanup phase.
    pub(super) fn push_cleanup_operations(
        &mut self,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        scopes: &[StorageScope],
        temporaries: &[InputTemporary],
        ordinary: Option<OrdinaryExit<'_>>,
    ) -> Result<MirBlockId, LoweringError> {
        let coverage = ordinary.map_or(super::ParameterScopeCleanup::Whole, |ordinary| ordinary.coverage);

        self.visit_cleanup_steps(phase, scopes, temporaries, coverage, |lowerer, step| {
            let pending_exit = ordinary.map(|ordinary| (ordinary.exit, ordinary.pending));

            block = lowerer.push_cleanup_step(block, source, phase, step, pending_exit)?;

            Ok(())
        })?;

        Ok(block)
    }

    pub(super) fn abnormal_cleanup_steps(
        &mut self,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        scopes: &[StorageScope],
        temporaries: &[InputTemporary],
        abandoned: Option<&MirPlace>,
    ) -> Result<Vec<CleanupStep>, LoweringError> {
        let mut steps = Vec::new();

        if let Some(place) = abandoned {
            steps.push(CleanupStep::abandonment(place, source));
        }

        self.visit_cleanup_steps(phase, scopes, temporaries, super::ParameterScopeCleanup::Whole, |_, step| {
            steps.push(step.into_owned());

            Ok(())
        })?;

        Ok(steps)
    }

    fn visit_cleanup_steps<'input>(
        &mut self,
        phase: MirCleanupPhase,
        scopes: &[StorageScope],
        pending_inputs: &'input [InputTemporary],
        coverage: super::ParameterScopeCleanup,
        mut visit: impl FnMut(&mut Self, CleanupStep<&'input InputTemporary>) -> Result<(), LoweringError>,
    ) -> Result<(), LoweringError> {
        let mut temporaries = pending_inputs.iter().rev().peekable();

        // The trailing segment owns inputs outside the selected lexical scopes.
        for scope in scopes.iter().copied().map(Some).chain(std::iter::once(None)) {
            let depth = if let Some(scope) = scope {
                let depth = self
                    .active_scopes
                    .iter()
                    .position(|active| *active == scope)
                    .unwrap_or_else(|| panic!("lowering contract violation: MissingBoundNode {scope:?}"))
                    + 1;

                if phase == MirCleanupPhase::LifecycleResolution
                    && let Some(expression) = self.scoped_uses.get(&scope).copied()
                {
                    visit(self, CleanupStep::ScopedExit(expression))?;
                }

                depth
            } else {
                0
            };

            // Consecutive values become one run of candidates, as a scope's owners do.
            let mut run = Vec::new();

            while let Some(temporary) = temporaries.next_if(|temporary| temporary.scope_depth >= depth) {
                if temporary.planned_access.is_some() || !temporary.requires_cleanup(phase) {
                    continue;
                }

                if temporary.is_value() {
                    run.push(Self::retained_place(&temporary.place));

                    continue;
                }

                let candidates = CleanupStep::candidates(&mut run);

                for step in candidates.into_iter().chain([CleanupStep::Temporary(temporary)]) {
                    visit(self, step)?;
                }
            }

            if let Some(step) = CleanupStep::candidates(&mut run) {
                visit(self, step)?;
            }

            let Some(scope) = scope else {
                break;
            };

            for step in self.owner_cleanup(scope, phase, coverage, pending_inputs)? {
                visit(self, step)?;
            }
        }

        Ok(())
    }

    /// Returns the cleanup of the owners a scope ends for one phase, the last declared first. Consecutive owners
    /// become one run of candidates.
    fn owner_cleanup<'input>(
        &mut self,
        scope: StorageScope,
        phase: MirCleanupPhase,
        coverage: super::ParameterScopeCleanup,
        pending_inputs: &'input [InputTemporary],
    ) -> Result<Vec<CleanupStep<&'input InputTemporary>>, LoweringError> {
        let mut operations = Vec::new();
        let mut run = Vec::new();

        for (identity, phases) in self.scope_owner_list(scope).into_iter().rev() {
            let needed = match phase {
                MirCleanupPhase::TaskCancellation => phases.includes_cancellation(),
                MirCleanupPhase::LifecycleResolution => phases.includes_lifecycle(),
            };

            let Some(access) = self.input.storage_plan().root_access(identity).filter(|_| needed) else {
                continue;
            };

            // An owner holds no value before lowering first reaches its storage, unless it holds one from entry.
            let initialized_at_entry = self
                .input
                .storage_plan()
                .identity(identity)
                .is_some_and(|record| record.is_initialized_at_entry());

            if (!initialized_at_entry && !self.storages.contains_key(&identity))
                || !self.covers_cleanup(access, coverage)
                || self.input.elides_generator_storage(access)
                || self.input_cleanup_owns(access, phase, pending_inputs)
            {
                continue;
            }

            let ty = self.storage_identity_type(identity);

            let place = match self.storages.get(&identity) {
                Some(storage) => MirPlace::new(*storage, [], ty),
                None => self.place_for_access(access, false)?,
            };

            let operation = if let Some(temporary) = pending_inputs
                .iter()
                .find(|temporary| temporary.planned_access == Some(access) && !temporary.is_value())
            {
                CleanupStep::Temporary(temporary)
            } else if phase == MirCleanupPhase::LifecycleResolution
                && self
                    .receiver_cleanup
                    .as_ref()
                    .is_some_and(|receiver| receiver.identity() == identity)
            {
                CleanupStep::Receiver(place)
            } else {
                run.push(place);

                continue;
            };

            operations.extend(CleanupStep::candidates(&mut run));
            operations.push(operation);
        }

        operations.extend(CleanupStep::candidates(&mut run));

        Ok(operations)
    }

    /// Pushes the cleanup of the owners a scope ends for one phase, inside the current collection.
    pub(in crate::lowering) fn push_exit_owners(
        &mut self,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        scope: StorageScope,
    ) -> Result<MirBlockId, LoweringError> {
        for step in self.owner_cleanup(scope, phase, super::ParameterScopeCleanup::Whole, &[])? {
            block = self.push_cleanup_step(block, source, phase, step, None)?;
        }

        Ok(block)
    }

    /// Whether a cleanup covers an access, given which part of the parameter scope it cleans.
    /// Once the body's locals are cleaned up, only the parameters remain.
    fn covers_cleanup(&self, access: bray_bound_tree::StorageAccessId, coverage: super::ParameterScopeCleanup) -> bool {
        let parameter = || {
            self.input
                .storage_plan()
                .root_identity(access)
                .is_some_and(|identity| self.parameter_positions.contains_key(&identity))
        };

        let coverage = if self.body_locals_finished {
            super::ParameterScopeCleanup::Parameters
        } else {
            coverage
        };

        match coverage {
            super::ParameterScopeCleanup::Whole => true,
            super::ParameterScopeCleanup::Locals => !parameter(),
            super::ParameterScopeCleanup::Parameters => parameter(),
        }
    }

    /// Places one cleanup candidate for each owner, all in the exit's collection, and continues in a new block.
    pub(in crate::lowering) fn push_cleanup_candidates(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        owners: &[MirPlace],
    ) -> Result<MirBlockId, LoweringError> {
        let outcome = self
            .cleanup_outcome
            .clone()
            .expect("cleanup candidates run inside their exit's collection");

        let retention = match phase {
            MirCleanupPhase::TaskCancellation => None,
            MirCleanupPhase::LifecycleResolution => {
                let suspends = owners.iter().any(|owner| self.end_may_suspend(owner.ty()));

                self.cleanup_retention(source, suspends)?
            }
        };

        let collection = outcome.with_retention(retention).collection();

        for owner in owners {
            self.builder.push_operation(
                block,
                Self::retained_source(source),
                MirOperationKind::Cleanup {
                    phase,
                    place: Self::retained_place(owner),
                    collection: Some(Box::new(collection.clone())),
                },
                None,
            )?;

            self.builder.mark_cleanup_candidate(block);
        }

        let continuation = self
            .builder
            .push_block(Self::retained_source(source), self.builder.block_kind(block))?;

        self.builder.set_terminator(
            block,
            Self::retained_source(source),
            MirTerminatorKind::Goto(MirEdge::new(continuation, [])),
        );

        Ok(continuation)
    }

    pub(super) fn push_cleanup_step(
        &mut self,
        entry: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        step: CleanupStep<impl Borrow<InputTemporary>>,
        pending_exit: Option<(AnyBoundNodeId, Option<&MirPlace>)>,
    ) -> Result<MirBlockId, LoweringError> {
        match step {
            CleanupStep::ScopedExit(expression) => {
                let (exit, pending) = pending_exit.map_or((None, None), |(exit, pending)| (Some(exit), pending));

                self.push_scope_exit(entry, source, expression, exit, pending)
            }
            CleanupStep::Place { place, source } => self.push_cleanup_action(entry, &source, phase, place),
            CleanupStep::Receiver(place) => self
                .hand_off_receiver(entry, source)
                .and_then(|tail| self.push_cleanup_candidates(tail, source, phase, &[place])),
            CleanupStep::Candidates(owners) => self.push_cleanup_candidates(entry, source, phase, &owners),
            CleanupStep::Temporary(temporary) => self.push_input_cleanup_temporary(entry, phase, temporary.borrow()),
        }
    }
}
