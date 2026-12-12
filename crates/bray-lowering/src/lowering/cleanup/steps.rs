use std::borrow::Borrow;
use std::sync::Arc;

use bray_bound_tree::{AnyBoundNodeId, BoundExecutionSite, StorageAccessId, StorageScope};
use bray_ir::{MirBlockId, MirCleanupPhase, MirEdge, MirOperationKind, MirPlace, MirSourceAnchor, MirTerminatorKind};

use super::ordinary::OrdinaryExit;
use crate::lowering::LoweringError;
use crate::lowering::inputs::InputTemporary;
use crate::lowering::lowerer::Lowerer;

/// The scopes an exit leaves, innermost first, and the node it leaves them at.
#[derive(Clone, Debug)]
pub(in crate::lowering) struct ExitScopes {
    pub(in crate::lowering) exit: AnyBoundNodeId,
    pub(in crate::lowering) scopes: Vec<StorageScope>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::lowering) struct CleanupStep<Temporary = InputTemporary> {
    occurrence: Option<BoundExecutionSite>,
    operation: CleanupOperation<Temporary>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum CleanupOperation<Temporary> {
    ScopedExit(bray_bound_tree::BoundExpressionId),
    Place {
        place: MirPlace,
        source: MirSourceAnchor,
    },
    /// A destructor's receiver, whose remaining parts the destructor's tail ends.
    Receiver {
        access: StorageAccessId,
        place: MirPlace,
    },
    /// Owners whose cleanup the body check decides.
    Candidates(Arc<[MirPlace]>),
    Temporary(Temporary),
}

impl<Temporary> CleanupOperation<Temporary> {
    /// Takes a run of owners whose cleanup the body check decides, or returns `None` when the run is empty.
    fn candidates(run: &mut Vec<MirPlace>) -> Option<Self> {
        (!run.is_empty()).then(|| Self::Candidates(std::mem::take(run).into()))
    }
}

impl<Temporary: Clone> CleanupStep<Temporary> {
    pub(super) fn without_occurrence(&self) -> Self {
        Self {
            occurrence: None,
            operation: self.operation.clone(),
        }
    }
}

impl CleanupStep {
    /// Returns the step that ends owners as the body check decides, or `None` without owners.
    pub(super) fn candidates(mut owners: Vec<MirPlace>) -> Option<Self> {
        CleanupOperation::candidates(&mut owners).map(|operation| Self { occurrence: None, operation })
    }

    pub(super) fn abandonment(
        place: &MirPlace,
        occurrence: Option<BoundExecutionSite>,
        source: &MirSourceAnchor,
    ) -> Self {
        Self {
            occurrence,
            operation: CleanupOperation::Place {
                place: Lowerer::retained_place(place),
                source: Lowerer::retained_source(source),
            },
        }
    }
}

impl CleanupStep<&InputTemporary> {
    pub(super) fn into_owned(self) -> CleanupStep {
        let operation = match self.operation {
            CleanupOperation::ScopedExit(expression) => CleanupOperation::ScopedExit(expression),
            CleanupOperation::Place { place, source } => CleanupOperation::Place { place, source },
            CleanupOperation::Receiver { access, place } => CleanupOperation::Receiver { access, place },
            CleanupOperation::Candidates(owners) => CleanupOperation::Candidates(owners),
            CleanupOperation::Temporary(temporary) => CleanupOperation::Temporary(temporary.clone()),
        };

        CleanupStep { occurrence: self.occurrence, operation }
    }
}

impl Lowerer<'_> {
    /// Returns the scopes at `depths` of the active scopes, innermost first, that an exit at `exit` leaves.
    pub(in crate::lowering) fn exit_scopes(&self, depths: std::ops::Range<usize>, exit: AnyBoundNodeId) -> ExitScopes {
        let scopes = self.active_scopes.get(depths.clone()).unwrap_or_else(|| {
            panic!(
                "lowering cleanup contract violated: scope depths {depths:?} exceed {} active scopes for exit {exit:?}",
                self.active_scopes.len()
            )
        });

        ExitScopes {
            exit,
            scopes: scopes.iter().rev().copied().collect(),
        }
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

    /// Pushes the steps of one cleanup phase. For an ordinary exit, also returns whether a step
    /// can panic or cancel.
    pub(super) fn push_cleanup_operations(
        &mut self,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        scopes: &ExitScopes,
        temporaries: &[InputTemporary],
        ordinary: Option<OrdinaryExit<'_>>,
    ) -> Result<(MirBlockId, bool), LoweringError> {
        let coverage = ordinary.map_or(super::ParameterScopeCleanup::Whole, |ordinary| ordinary.coverage);
        let mut steps = false;

        self.visit_cleanup_steps(phase, scopes, temporaries, coverage, |lowerer, step| {
            steps = true;

            let pending_exit = ordinary.map(|ordinary| (ordinary.exit, ordinary.pending));

            block = lowerer.push_cleanup_step(block, source, phase, step, pending_exit)?;

            Ok(())
        })?;

        Ok((block, steps))
    }

    pub(super) fn abnormal_cleanup_steps(
        &mut self,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        scopes: &ExitScopes,
        temporaries: &[InputTemporary],
        abandoned: Option<&MirPlace>,
    ) -> Result<Vec<CleanupStep>, LoweringError> {
        let mut steps = Vec::new();

        if let Some(place) = abandoned {
            let occurrence = if scopes.scopes.is_empty() {
                self.cleanup_occurrence
            } else {
                Some(BoundExecutionSite::Cleanup(scopes.exit))
            };

            steps.push(CleanupStep::abandonment(place, occurrence, source));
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
        scopes: &ExitScopes,
        pending_inputs: &'input [InputTemporary],
        coverage: super::ParameterScopeCleanup,
        mut visit: impl FnMut(&mut Self, CleanupStep<&'input InputTemporary>) -> Result<(), LoweringError>,
    ) -> Result<(), LoweringError> {
        let mut temporaries = pending_inputs.iter().rev().peekable();
        let mut occurrence = self.cleanup_occurrence;

        // The trailing segment owns inputs outside the selected lexical scopes.
        for scope in scopes.scopes.iter().copied().map(Some).chain(std::iter::once(None)) {
            let depth = if let Some(scope) = scope {
                occurrence = Some(BoundExecutionSite::Cleanup(scopes.exit));

                let depth = self
                    .active_scopes
                    .iter()
                    .position(|active| *active == scope)
                    .unwrap_or_else(|| panic!("lowering contract violation: MissingBoundNode {scope:?}"))
                    + 1;

                if phase == MirCleanupPhase::LifecycleResolution
                    && let Some(expression) = self.scoped_uses.get(&scope).copied()
                {
                    visit(
                        self,
                        CleanupStep {
                            occurrence,
                            operation: CleanupOperation::ScopedExit(expression),
                        },
                    )?;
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

                let candidates = CleanupOperation::candidates(&mut run);

                for operation in candidates.into_iter().chain([CleanupOperation::Temporary(temporary)]) {
                    visit(self, CleanupStep { occurrence, operation })?;
                }
            }

            if let Some(operation) = CleanupOperation::candidates(&mut run) {
                visit(self, CleanupStep { occurrence, operation })?;
            }

            let Some(scope) = scope else {
                break;
            };

            for operation in self.owner_cleanup(scope, phase, coverage, pending_inputs)? {
                visit(self, CleanupStep { occurrence, operation })?;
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
    ) -> Result<Vec<CleanupOperation<&'input InputTemporary>>, LoweringError> {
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
                CleanupOperation::Temporary(temporary)
            } else if self
                .receiver_cleanup
                .as_ref()
                .is_some_and(|receiver| receiver.identity == identity)
            {
                CleanupOperation::Receiver { access, place }
            } else {
                run.push(place);

                continue;
            };

            operations.extend(CleanupOperation::candidates(&mut run));
            operations.push(operation);
        }

        operations.extend(CleanupOperation::candidates(&mut run));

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
        for operation in self.owner_cleanup(scope, phase, super::ParameterScopeCleanup::Whole, &[])? {
            let step = CleanupStep::<&InputTemporary> { occurrence: self.cleanup_occurrence, operation };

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
            MirCleanupPhase::LifecycleResolution => self.cleanup_retention(source)?,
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

        self.set_terminator(
            block,
            Self::retained_source(source),
            MirTerminatorKind::Goto(MirEdge::new(continuation, [])),
        )?;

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
        let previous = std::mem::replace(&mut self.cleanup_occurrence, step.occurrence);

        let result = match step.operation {
            CleanupOperation::ScopedExit(expression) => {
                let (exit, pending) = pending_exit.map_or((None, None), |(exit, pending)| (Some(exit), pending));

                self.push_scope_exit(entry, source, expression, exit, pending)
            }
            CleanupOperation::Place { place, source } => self
                .push_guarded_cleanup(entry, &source, phase, place, None, None, false, None)
                .map(|(block, _)| block),
            CleanupOperation::Receiver { access, place } => self
                .push_cleanup_place(entry, source, phase, access, place, false, None)
                .map(|(block, _)| block),
            CleanupOperation::Candidates(owners) => self.push_cleanup_candidates(entry, source, phase, &owners),
            CleanupOperation::Temporary(temporary) => {
                self.push_input_cleanup_temporary(entry, phase, temporary.borrow())
            }
        };

        self.cleanup_occurrence = previous;

        result
    }
}
