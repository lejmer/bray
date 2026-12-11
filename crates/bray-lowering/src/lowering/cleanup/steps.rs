use std::borrow::Borrow;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExecutionSite, StorageAccessId, StorageCleanupSchedule, StorageExitDecision, StorageExitPoint,
    StorageScope,
};
use bray_ir::{MirBlockId, MirCleanupPhase, MirPlace, MirSourceAnchor};
use bray_symbols::DependencyFailureKind;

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
    Access {
        access: StorageAccessId,
        place: MirPlace,
        completed: bool,
    },
    Conditional {
        exit: StorageExitPoint,
        schedule: StorageCleanupSchedule,
        selected: std::sync::Arc<[StorageAccessId]>,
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

impl<Temporary> CleanupStep<Temporary> {}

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
            CleanupOperation::Conditional { exit, schedule, selected } => {
                CleanupOperation::Conditional { exit, schedule, selected }
            }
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
            CleanupOperation::Conditional { selected, .. } => selected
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

            if phase == MirCleanupPhase::LifecycleResolution
                && let schedule @ StorageCleanupSchedule::Conditional { priority, .. } = plan.lifecycle_schedule()
            {
                let selected: std::sync::Arc<[_]> = priority
                    .iter()
                    .copied()
                    .filter(|access| {
                        self.covers_cleanup(*access, coverage)
                            && !self.input.elides_generator_storage(*access)
                            && !self.input_cleanup_owns(*access, phase, pending_inputs)
                    })
                    .collect();

                if !selected.is_empty() {
                    let operation = CleanupOperation::Conditional {
                        exit: plan.point(),
                        schedule: schedule.clone(),
                        selected,
                    };

                    visit(self, scope, depth, CleanupStep { occurrence, operation })?;
                }

                continue;
            }

            let accesses = match phase {
                MirCleanupPhase::TaskCancellation => plan.cancellation_broadcast(),
                MirCleanupPhase::LifecycleResolution => plan.lifecycle_resolution(),
            };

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
                } else {
                    let place = self.place_for_access(access, false)?;
                    let completed = self.input.finalizer_is_complete(plan.exit(), access);

                    CleanupOperation::Access { access, place, completed }
                };

                visit(self, scope, depth, CleanupStep { occurrence, operation })?;
            }
        }

        Ok(())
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
            CleanupOperation::Conditional { exit, schedule, selected } => {
                self.push_conditional_lifecycle(entry, source, exit, &schedule, &selected)
            }
            CleanupOperation::Temporary(temporary) => {
                self.push_input_cleanup_temporary(entry, phase, temporary.borrow())
            }
        };

        self.cleanup_occurrence = previous;

        result
    }
}
