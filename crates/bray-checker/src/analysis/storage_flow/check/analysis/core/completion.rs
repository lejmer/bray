use std::collections::BTreeMap;

use bray_bound_tree::{
    AnyBoundNodeId, MemoryOperationStatus, StorageAccessPlan, StorageAccessPurpose, StorageOutcomeRows,
    StorageValueBoundary,
};

use crate::CheckerRequestContext;

use crate::analysis::model::{AnalysisCallPhase, AnalysisOperation, AnalysisOperationKind};
use crate::analysis::storage_flow::memory::Target;
use crate::analysis::storage_flow::model::StorageFlowState;

use super::collector::StorageFlowCollector;
use super::operation::OperationAccesses;

impl<'analysis, C> StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn finish_storage_operation(
        &mut self,
        state: &mut StorageFlowState,
        operation: &AnalysisOperation,
        mut refinements: crate::analysis::refinement::RefinementSet,
        (invalidation, rows): (Option<&bray_bound_tree::StorageInvalidation>, Option<&StorageOutcomeRows>),
        admitted: bool,
        accesses: &mut OperationAccesses,
    ) {
        let kind = operation.kind();
        let occurrence = kind.occurrence();
        let mut produced = BTreeMap::new();

        let memory = self.apply_storage_operation(
            state,
            operation,
            self.refinements.active_refinements(&refinements),
            (invalidation, rows),
            admitted,
            (accesses, &mut produced),
        );

        let transition = (operation.id(), rows);

        self.publish_capture_retirements(state, transition, StorageValueBoundary::Execution);

        let memory_status = memory.as_ref().map(|(status, _)| *status);
        let write_target = memory.as_ref().and_then(|(_, target)| target.as_ref());

        let mut completion = self.complete_operation(state, kind, memory_status, write_target, &produced);

        if let Some(completion) = &mut completion {
            self.publish_captured_outputs(state, occurrence, completion);
            self.publish_frame_captures(state, occurrence);
        }

        if state.reachable
            && memory_status.is_none_or(|status| status == MemoryOperationStatus::Valid)
            && matches!(
                kind,
                AnalysisOperationKind::Bound(AnyBoundNodeId::Expression(_))
                    | AnalysisOperationKind::Result {
                        phase: crate::analysis::model::AnalysisResultPhase::Production,
                        ..
                    }
                    | AnalysisOperationKind::Call { phase: AnalysisCallPhase::Completion, .. }
            )
            && let Some(result) = self.invocation_result(occurrence)
        {
            let ty = self.storage.identity_type(result.root);
            let subjects = self.inferred_value_subjects(occurrence, ty).collect();

            state.memory.bound_value_dependencies(
                result,
                bray_bound_tree::ReportDependencies { subjects, ..Default::default() },
            );
        }

        if kind.value_consumption_phase() == Some(bray_bound_tree::StorageValueConsumptionPhase::Completion)
            && let Some(expression) = occurrence.expression()
        {
            if let Some(plan) = self.storage.assignment_destination(expression)
                && self.input.direct_reference_target(self.storage, plan.access()).is_none()
            {
                let assignment = plan
                    .occurrence()
                    .expression()
                    .expect("destination belongs to an assignment expression");

                let execution = state.execution.as_ref().expect("destination evaluation retains its operands");

                let address = self.evaluated_access(&state.memory, execution, plan.access());

                state.memory.capture_assignment_destination(assignment, address);
            }

            if kind
                .storage_plans(self.storage)
                .any(|plan| plan.purpose() == StorageAccessPurpose::Assignment)
            {
                state.memory.finish_assignment(expression);
            }
        }

        if !admitted && memory_status.is_none_or(|status| status == MemoryOperationStatus::Valid) {
            self.retire_consumed_value_slots(state, kind.occurrence(), kind.value_consumption_phase());
        }

        self.end_operation_uses(state, kind);
        self.publish_capture_retirements(state, transition, StorageValueBoundary::Retirement);

        crate::analysis::refinement::transfer_operation(
            &mut refinements,
            operation,
            self.refinements,
            self.storage,
            invalidation,
            &self.input.footprint.discriminants,
        );

        state.refinements = refinements;

        if self.publish
            && let Some(completion) = completion
        {
            self.normal_completions.record(
                self.block(),
                (operation.id(), rows.cloned().unwrap_or_default()),
                completion,
            );
        }
    }

    fn complete_operation(
        &mut self,
        state: &mut StorageFlowState,
        kind: AnalysisOperationKind,
        memory_status: Option<MemoryOperationStatus>,
        write_target: Option<&Target>,
        produced: &BTreeMap<StorageAccessPlan, Target>,
    ) -> Option<bray_bound_tree::StorageCompletion> {
        if matches!(kind, AnalysisOperationKind::Call { phase: AnalysisCallPhase::Input, .. }) {
            return None;
        }

        let valid = memory_status.is_none_or(|status| status == MemoryOperationStatus::Valid);

        let observations = if valid {
            self.completed_references(state, kind)
        } else {
            None
        };

        let execution = state.execution.as_mut().expect("operation retains execution facts");

        if valid {
            self.execution
                .complete_operation(execution, kind, observations.as_ref(), write_target);

            if matches!(
                kind,
                AnalysisOperationKind::Bound(AnyBoundNodeId::Expression(_))
                    | AnalysisOperationKind::Call { phase: AnalysisCallPhase::Completion, .. }
            ) && let Some(expression) = kind.occurrence().expression()
            {
                let transfer = crate::dependency::ResultTransfer::new(
                    self.request,
                    self.execution.semantics.types(),
                    self.execution.semantics.selections(),
                    self.patterns,
                    self.values,
                    self.storage,
                    &mut state.result_dependencies,
                );

                if let Err(error) = self.execution.capture_deferred_outputs(
                    execution,
                    expression,
                    || transfer.deferred_completion_values(expression),
                    |source| self.deferred_report_dependencies(&transfer, expression, source),
                ) {
                    self.fail_query(error);
                }
            }
        }

        if self.publish
            && !matches!(
                kind,
                AnalysisOperationKind::Result { .. }
                    | AnalysisOperationKind::Call { phase: AnalysisCallPhase::Input, .. }
            )
        {
            self.trusted
                .after_operation(self.execution, execution, kind, self.call_admission.as_ref(), &|plan| {
                    produced.get(&plan)?.value_observation_path()
                });
        }

        observations
    }
}
