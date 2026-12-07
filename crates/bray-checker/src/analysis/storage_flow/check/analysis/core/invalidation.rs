use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{AnyBoundNodeId, StorageOutcomeRows, StoragePath, StorageStateTarget};

use crate::CheckerRequestContext;

use crate::analysis::id::AnalysisOperationId;
use crate::analysis::model::{AnalysisOperation, AnalysisOperationKind};
use crate::analysis::storage_flow::memory::{Effect, Target};
use crate::analysis::storage_flow::model::StorageFlowState;

use super::collector::StorageFlowCollector;

impl<'analysis, C> StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    #[expect(
        clippy::too_many_arguments,
        reason = "observation survival uses the already resolved effects and their actual operands"
    )]
    pub(super) fn prepare_operation_invalidation(
        &mut self,
        state: &StorageFlowState,
        execution: &mut crate::analysis::guarantee::ExecutionState,
        (operation, rows): (&AnalysisOperation, Option<&StorageOutcomeRows>),
        (local, performed, returned_referents): (
            &[Effect],
            Option<&[Effect]>,
            BTreeMap<StoragePath, bray_bound_tree::StorageObservedTarget>,
        ),
        roots: Option<&[Target]>,
        escaped: &BTreeSet<Target>,
        intrinsic: bool,
    ) -> Option<bray_bound_tree::StorageInvalidation> {
        let kind = operation.kind();

        let mut invalidation =
            self.operation_observations(state, kind, returned_referents, local, performed, roots, escaped);

        self.observe_memory_read(state, execution, operation, rows, invalidation.as_mut());

        if let Some(invalidation) = &mut invalidation {
            let effects = match performed {
                Some([]) => Some(Cow::Borrowed(local)),
                Some(effects) if local.is_empty() => Some(Cow::Borrowed(effects)),
                Some(effects) => Some(Cow::Owned(effects.iter().chain(local).cloned().collect())),
                None if roots.is_none() && !intrinsic => Some(Cow::Borrowed(local)),
                None => None,
            };

            self.preserve_operation_values(state, execution, kind, effects.as_deref(), invalidation);
        }

        invalidation
    }

    fn preserve_operation_values(
        &mut self,
        state: &StorageFlowState,
        execution: &crate::analysis::guarantee::ExecutionState,
        kind: AnalysisOperationKind,
        effects: Option<&[crate::analysis::storage_flow::memory::Effect]>,
        invalidation: &mut bray_bound_tree::StorageInvalidation,
    ) {
        let occurrence = kind.occurrence();

        self.preserve_captured_observations(execution, occurrence, invalidation);

        self.preserve_returned_observations(occurrence, execution, &state.memory, effects, invalidation);

        let operation = kind
            .explicit_attempt_expression()
            .and_then(|expression| self.memory.operation(expression));

        if let Some(pointee) = operation.and_then(|operation| match operation.kind() {
            bray_bound_tree::CheckedMemoryOperationKind::Read {
                pointee,
                kind: bray_bound_tree::MemoryReadKind::Move,
            }
            | bray_bound_tree::CheckedMemoryOperationKind::Write { pointee } => Some(*pointee),
            _ => None,
        }) && let bray_bound_tree::StorageInvalidation::Observed { transition, .. } = invalidation
            && *transition == bray_bound_tree::StorageObservationTransition::Contents
        {
            *transition = bray_bound_tree::StorageObservationTransition::CellContents(pointee);
        }

        self.preserve_storage_values(
            (state, &state.definitely_active_borrows),
            (occurrence, operation),
            effects,
            invalidation,
        );

        if let Some(contents) = self.input.tag_preserving_assignments.get(&occurrence) {
            self.preserve_store_values(&state.memory, invalidation, true, *contents);
        }

        self.preserve_consumed_input_observations(occurrence, execution.admitted_call(occurrence), invalidation);
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn record_outcome_mutation(
        &mut self,
        mutation: bray_bound_tree::StorageMutation,
        invalidation: Cow<'_, bray_bound_tree::StorageInvalidation>,
    ) {
        if self.publish {
            self.outcome_mutations.record(self.block(), mutation, invalidation.into_owned());
        }
    }

    pub(super) fn record_operation_observations(
        &mut self,
        operation: &AnalysisOperation,
        guarded: Option<bray_bound_tree::StorageOutcomeRows>,
        assignment: Option<Target>,
        invalidation: Option<bray_bound_tree::StorageInvalidation>,
    ) {
        if !self.publish {
            return;
        }

        let kind = operation.kind();

        if let AnyBoundNodeId::Expression(expression) = kind.node()
            && matches!(
                kind,
                AnalysisOperationKind::Bound(_) | AnalysisOperationKind::AssignmentInstall(_)
            )
            && matches!(
                self.request.view().expression(expression),
                Some(bray_bound_tree::BoundExpression::Assignment(_))
            )
        {
            self.record_state_target(
                (operation.id(), guarded.as_ref()),
                StorageStateTarget::Assignment(expression),
                assignment,
            );
        }

        if let Some(effects) = invalidation {
            self.record_operation_invalidation(operation.id(), guarded.unwrap_or_default(), effects);
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn record_operation_invalidation(
        &mut self,
        operation: AnalysisOperationId,
        guard: StorageOutcomeRows,
        effects: bray_bound_tree::StorageInvalidation,
    ) {
        if self.publish {
            self.operation_invalidations.record(self.block(), (operation, guard), effects);
        }
    }
}
