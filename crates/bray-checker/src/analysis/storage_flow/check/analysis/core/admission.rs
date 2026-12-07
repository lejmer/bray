use bray_bound_tree::{StorageOutcomeRows, StorageValueBoundary};

use crate::CheckerRequestContext;

use crate::analysis::id::AnalysisOperationId;
use crate::analysis::model::{AnalysisCallPhase, AnalysisOperation, AnalysisOperationKind};
use crate::analysis::storage_flow::model::StorageFlowState;

use super::collector::StorageFlowCollector;
use super::operation::OperationAccesses;

impl<'analysis, C> StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn admit_call_attempt(
        &mut self,
        state: &mut StorageFlowState,
        operation: &AnalysisOperation,
        transition: (AnalysisOperationId, Option<&StorageOutcomeRows>),
        refinements: &crate::analysis::refinement::RefinementSet,
        can_fail: bool,
        accesses: &mut OperationAccesses,
    ) -> (Option<crate::ExecutionCondition>, bool) {
        let kind = operation.kind();
        let invocation = kind.occurrence();

        let execution = state.execution.as_mut().expect("planned call inputs retain execution facts");

        let inputs = self.execution.admit_call_inputs(execution, invocation);

        // Apply the resolved move to both physical storage and the current owner.
        self.apply_operation_inputs(
            state,
            (operation, transition.1),
            self.refinements.active_refinements(refinements),
            None,
            accesses,
        );

        self.finish_admission(state, kind, transition, refinements, can_fail);

        inputs
    }

    pub(super) fn finish_admission(
        &mut self,
        state: &mut StorageFlowState,
        operation: AnalysisOperationKind,
        transition: (AnalysisOperationId, Option<&StorageOutcomeRows>),
        refinements: &crate::analysis::refinement::RefinementSet,
        can_fail: bool,
    ) {
        let invocation = operation.occurrence();

        state.memory.finish_value_transfers();
        self.retire_consumed_value_slots(state, invocation, operation.value_consumption_phase());
        self.publish_capture_retirements(state, transition, StorageValueBoundary::Admission);

        state.failure_entry = None;

        if !can_fail {
            return;
        }

        // Abnormal successors inherit the admitted state before normal effects.
        let mut failure = state.clone();

        failure.refinements = refinements.clone();

        if let Some(expression) = operation.awaited_expression() {
            let execution = failure.execution.as_mut().expect("admitted failure retains execution facts");

            self.execution.suspend_awaited_execution(execution, expression);
        }

        state.failure_entry = Some(crate::analysis::storage_flow::model::AdmittedFailure {
            occurrence: invocation,
            state: std::sync::Arc::new(failure),
        });
    }

    pub(super) fn capture_operation_inputs(
        &mut self,
        state: &mut StorageFlowState,
        operation: &AnalysisOperation,
        execution: &crate::analysis::guarantee::ExecutionState,
        refinements: &crate::analysis::refinement::RefinementSet,
        accesses: &mut OperationAccesses,
    ) -> Option<std::sync::Arc<[bray_bound_tree::StorageValueCapture]>> {
        let kind = operation.kind();

        let staged = matches!(kind, AnalysisOperationKind::Call { phase: AnalysisCallPhase::Input, .. });

        if staged {
            self.initialize_operation_storage(state, kind);

            for plan in kind.storage_plans(self.storage) {
                let reached = accesses.remove(&plan).unwrap_or_else(|| {
                    let access = self.operation_access(plan, self.storage.effective_purpose(plan));

                    self.evaluated_access(&state.memory, execution, access)
                });

                let _ = self.apply_plan(
                    state,
                    (operation.id(), None),
                    plan,
                    self.refinements.active_refinements(refinements),
                    None,
                    Some(reached),
                );
            }
        }

        let captures = self.resolve_value_captures(state, operation);

        if self.publish && staged {
            self.record_input_targets(&state.memory, operation, captures.as_deref().unwrap_or_default());
        }

        captures
    }
}
