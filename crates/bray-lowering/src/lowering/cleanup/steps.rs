use std::borrow::Borrow;
use std::sync::Arc;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExecutionSite, StorageAccessId, StorageCleanupProjectionKind, StorageExitDecision,
    StorageExitPoint, StorageProjection, StorageScope,
};
use bray_compiler_known::RepresentationRole;
use bray_ir::{MirBlockId, MirCleanupPhase, MirEdge, MirOperationKind, MirPlace, MirSourceAnchor, MirTerminatorKind};
use bray_symbols::{DependencyFailureKind, TypeId};

use super::ordinary::OrdinaryExit;
use crate::lowering::LoweringError;
use crate::lowering::inputs::InputTemporary;
use crate::lowering::lowerer::Lowerer;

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
    /// An owner that lowering cleans itself.
    Access {
        access: StorageAccessId,
        place: MirPlace,
        completed: bool,
    },
    /// Whole owners whose cleanup the body check decides. `accesses` are the cleanups the old exit plan lists for
    /// them, which still say whether the cleanup can fail.
    Candidates {
        owners: Arc<[MirPlace]>,
        accesses: Arc<[StorageAccessId]>,
    },
    Temporary(Temporary),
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
            CleanupOperation::Access { access, place, completed } => {
                CleanupOperation::Access { access, place, completed }
            }
            CleanupOperation::Candidates { owners, accesses } => CleanupOperation::Candidates { owners, accesses },
            CleanupOperation::Temporary(temporary) => CleanupOperation::Temporary(temporary.clone()),
        };

        CleanupStep { occurrence: self.occurrence, operation }
    }
}

impl CleanupStep<&InputTemporary> {
    fn can_fail(&self, lowerer: &Lowerer<'_>, point: StorageExitPoint, kind: DependencyFailureKind) -> bool {
        match &self.operation {
            CleanupOperation::Access { access, .. } => {
                lowerer.input.storage_flow().cleanup_owner_can_fail(point, *access, kind)
            }
            CleanupOperation::Candidates { accesses, .. } => accesses
                .iter()
                .any(|access| lowerer.input.storage_flow().cleanup_owner_can_fail(point, *access, kind)),
            CleanupOperation::ScopedExit(expression) => {
                lowerer.input.cleanup_may_fail(point.scope(), point.exit(), kind)
                    || lowerer.input.cleanup_may_fail(
                        StorageScope::ScopedResultReplacement(*expression),
                        point.exit(),
                        kind,
                    )
            }
            CleanupOperation::Temporary(temporary) => temporary.planned_access.map_or_else(
                || lowerer.input.cleanup_may_fail(point.scope(), point.exit(), kind),
                |access| lowerer.input.storage_flow().cleanup_owner_can_fail(point, access, kind),
            ),
            _ => lowerer.input.cleanup_may_fail(point.scope(), point.exit(), kind),
        }
    }
}

impl Lowerer<'_> {
    /// Pushes the steps of one cleanup phase. For an ordinary exit, also returns whether a step
    /// can panic or cancel.
    pub(super) fn push_cleanup_operations(
        &mut self,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        plans: &[&StorageExitDecision],
        temporaries: &[InputTemporary],
        ordinary: Option<OrdinaryExit<'_>>,
    ) -> Result<(MirBlockId, [bool; 2]), LoweringError> {
        let coverage = ordinary.map_or(super::ParameterScopeCleanup::Whole, |ordinary| ordinary.coverage);
        let mut failures = [false; 2];

        self.visit_cleanup_steps(phase, plans, temporaries, coverage, |lowerer, scope, _, step| {
            if let Some(ordinary) = ordinary
                && let Some(scope) = scope
            {
                let point = StorageExitPoint::new(scope, ordinary.exit);

                for (failure, kind) in failures.iter_mut().zip(DependencyFailureKind::ALL) {
                    *failure |= step.can_fail(lowerer, point, kind);
                }
            }

            let pending_exit = ordinary.map(|ordinary| (ordinary.exit, ordinary.pending));

            block = lowerer.push_cleanup_step(block, source, phase, step, pending_exit)?;

            Ok(())
        })?;

        Ok((block, failures))
    }

    pub(super) fn abnormal_cleanup_steps(
        &mut self,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        plans: &[&StorageExitDecision],
        temporaries: &[InputTemporary],
        abandoned: Option<&MirPlace>,
    ) -> Result<Vec<CleanupStep>, LoweringError> {
        let mut steps = Vec::new();

        if let Some(place) = abandoned {
            let occurrence = plans
                .last()
                .map(|plan| BoundExecutionSite::Cleanup(plan.exit()))
                .or(self.cleanup_occurrence);

            steps.push(CleanupStep::abandonment(place, occurrence, source));
        }

        self.visit_cleanup_steps(
            phase,
            plans,
            temporaries,
            super::ParameterScopeCleanup::Whole,
            |_, _, _, step| {
                steps.push(step.into_owned());

                Ok(())
            },
        )?;

        Ok(steps)
    }

    fn visit_cleanup_steps<'input>(
        &mut self,
        phase: MirCleanupPhase,
        plans: &[&StorageExitDecision],
        pending_inputs: &'input [InputTemporary],
        coverage: super::ParameterScopeCleanup,
        mut visit: impl FnMut(
            &mut Self,
            Option<StorageScope>,
            usize,
            CleanupStep<&'input InputTemporary>,
        ) -> Result<(), LoweringError>,
    ) -> Result<(), LoweringError> {
        let mut temporaries = pending_inputs.iter().rev().peekable();
        let mut occurrence = self.cleanup_occurrence;

        // The trailing segment owns inputs outside the selected lexical scopes.
        for plan in plans.iter().map(Some).chain(std::iter::once(None)) {
            let scope = plan.map(|plan| plan.scope());

            let depth = if let Some(plan) = plan {
                occurrence = Some(BoundExecutionSite::Cleanup(plan.exit()));

                let depth = self
                    .active_scopes
                    .iter()
                    .position(|scope| *scope == plan.scope())
                    .unwrap_or_else(|| {
                        panic!("lowering contract violation: MissingBoundNode {value:?}", value = plan.scope())
                    })
                    + 1;

                if phase == MirCleanupPhase::LifecycleResolution
                    && let Some(expression) = plan.scoped_exit()
                {
                    visit(
                        self,
                        scope,
                        depth,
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

            while let Some(temporary) = temporaries.next_if(|temporary| temporary.scope_depth >= depth) {
                if temporary.planned_access.is_none() && temporary.requires_cleanup(phase) {
                    let owned_depth = temporary.scope_depth;

                    let owned_scope = owned_depth
                        .checked_sub(1)
                        .and_then(|index| self.active_scopes.get(index))
                        .copied();

                    visit(
                        self,
                        owned_scope,
                        owned_depth,
                        CleanupStep {
                            occurrence,
                            operation: CleanupOperation::Temporary(temporary),
                        },
                    )?;
                }
            }

            let Some(plan) = plan else {
                break;
            };

            for operation in self.owner_cleanup(plan, phase, coverage, pending_inputs)? {
                visit(self, scope, depth, CleanupStep { occurrence, operation })?;
            }
        }

        Ok(())
    }

    /// Returns the cleanup of the owners an exit plan lists for one phase, in the plan's order. Consecutive owners that
    /// cleanup elaboration ends become one run of candidates.
    fn owner_cleanup<'input>(
        &mut self,
        plan: &StorageExitDecision,
        phase: MirCleanupPhase,
        coverage: super::ParameterScopeCleanup,
        pending_inputs: &'input [InputTemporary],
    ) -> Result<Vec<CleanupOperation<&'input InputTemporary>>, LoweringError> {
        let accesses = match phase {
            MirCleanupPhase::TaskCancellation => plan.cancellation_broadcast(),
            MirCleanupPhase::LifecycleResolution => plan.lifecycle_resolution(),
        };

        let mut operations = Vec::new();
        let mut run = CandidateRun::default();

        for &access in accesses {
            if !self.covers_cleanup(access, coverage)
                || self.input.elides_generator_storage(access)
                || self.input_cleanup_owns(access, phase, pending_inputs)
            {
                continue;
            }

            let operation = if let Some(temporary) =
                pending_inputs.iter().find(|temporary| temporary.planned_access == Some(access))
            {
                CleanupOperation::Temporary(temporary)
            } else if let Some(owner) = self.elaborated_owner(access)? {
                run.add(access, owner);

                continue;
            } else {
                let place = self.place_for_access(access, false)?;
                let completed = self.input.finalizer_is_complete(plan.exit(), access);

                CleanupOperation::Access { access, place, completed }
            };

            operations.extend(run.take());
            operations.push(operation);
        }

        operations.extend(run.take());

        Ok(operations)
    }

    /// Pushes the cleanup of the owners an exit plan lists for one phase, inside the current collection.
    pub(in crate::lowering) fn push_exit_owners(
        &mut self,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        plan: &StorageExitDecision,
    ) -> Result<MirBlockId, LoweringError> {
        for operation in self.owner_cleanup(plan, phase, super::ParameterScopeCleanup::Whole, &[])? {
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

    /// Returns the whole owner of an access when cleanup elaboration ends it, or `None` when lowering cleans it
    /// itself.
    fn elaborated_owner(&mut self, access: StorageAccessId) -> Result<Option<MirPlace>, LoweringError> {
        Ok(self
            .elaborated_root(access)?
            .filter(|owner| self.elaborates_cleanup_of(owner.ty())))
    }

    /// Returns the place a replacement writes when cleanup elaboration ends the value it replaces, or `None` when
    /// lowering cleans that value itself.
    pub(in crate::lowering) fn elaborated_replacement(
        &mut self,
        access: StorageAccessId,
        place: &MirPlace,
    ) -> Result<Option<MirPlace>, LoweringError> {
        Ok(
            (self.elaborated_root(access)?.is_some() && self.elaborates_cleanup_of(place.ty()))
                .then(|| Self::retained_place(place)),
        )
    }

    /// Returns the whole owner of an access when cleanup elaboration tracks its initialization. A destructor defers
    /// its receiver's cleanup, and the guards of array elements, owned targets and union payloads and the storage of
    /// captured owners stay with lowering.
    fn elaborated_root(&mut self, access: StorageAccessId) -> Result<Option<MirPlace>, LoweringError> {
        if self.receiver_cleanup.is_some() {
            return Ok(None);
        }

        let storage = self.input.storage_plan();

        let identity = storage
            .root_identity(access)
            .unwrap_or_else(|| panic!("scheduled cleanup of {access:?} retains its storage root"));

        if self.input.cleanup_parts(identity).is_some_and(|parts| !parts.is_empty()) {
            return Ok(None);
        }

        let root = storage
            .root_access(identity)
            .unwrap_or_else(|| panic!("owner {identity:?} retains its root access"));

        let owner = self.place_for_access(root, false)?;

        Ok(owner.projections().is_empty().then_some(owner))
    }

    /// Whether elaboration's structural cleanup ends a value of a type. Lowering calls a value's own finalizer
    /// directly, futures resolve their frame, and an owned target, array elements or a union payload need lowering's
    /// own traversal.
    fn elaborates_cleanup_of(&self, ty: TypeId) -> bool {
        self.type_representation(ty) != Some(RepresentationRole::Future)
            && self.input.cleanup_type(ty).is_none_or(|shape| {
                shape.finalizer().is_none()
                    && shape.release().is_none()
                    && shape.components().unwrap_or_default().iter().all(|component| {
                        matches!(
                            component.projection(),
                            StorageCleanupProjectionKind::Component(
                                StorageProjection::ProductField(_) | StorageProjection::TupleElement(_)
                            )
                        )
                    })
            })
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

        // Lowering's own guards still say which owners hold a value for the cleanups it does itself. The candidates
        // stay consecutive, so the guards change first.
        if phase == MirCleanupPhase::LifecycleResolution {
            for owner in owners {
                self.set_storage_initialized(block, source, owner, false)?;
            }
        }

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
            CleanupOperation::Access { access, place, completed } => self
                .push_cleanup_place(entry, source, phase, access, place, completed, None)
                .map(|(block, _)| block),
            CleanupOperation::Candidates { owners, .. } => self.push_cleanup_candidates(entry, source, phase, &owners),
            CleanupOperation::Temporary(temporary) => {
                self.push_input_cleanup_temporary(entry, phase, temporary.borrow())
            }
        };

        self.cleanup_occurrence = previous;

        result
    }
}

/// Consecutive owners of one exit that cleanup elaboration ends together.
#[derive(Default)]
struct CandidateRun {
    owners: Vec<MirPlace>,
    accesses: Vec<StorageAccessId>,
}

impl CandidateRun {
    fn add(&mut self, access: StorageAccessId, owner: MirPlace) {
        if !self.owners.contains(&owner) {
            self.owners.push(owner);
        }

        self.accesses.push(access);
    }

    fn take<Temporary>(&mut self) -> Option<CleanupOperation<Temporary>> {
        if self.owners.is_empty() {
            return None;
        }

        Some(CleanupOperation::Candidates {
            owners: std::mem::take(&mut self.owners).into(),
            accesses: std::mem::take(&mut self.accesses).into(),
        })
    }
}
