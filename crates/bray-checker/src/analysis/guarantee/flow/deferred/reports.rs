use std::sync::Arc;

use bray_bound_tree::BoundExpressionId;

use super::super::ExecutionFlowDomain;
use crate::CheckerRequestContext;
use crate::analysis::guarantee::{deferred, state::ExecutionState};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis) fn awaited_report_dependencies(
        &self,
        state: &ExecutionState,
        expression: BoundExpressionId,
        output: bray_bound_tree::CallReportOutput,
        row: Option<usize>,
    ) -> Option<Arc<bray_bound_tree::ReportDependencies>> {
        let Some(bray_bound_tree::BoundExpression::Await(_)) = self.request.view().expression(expression) else {
            return None;
        };

        let value = state.admitted_receiver(expression.into());
        let deferred = value.deferred_value()?;

        let output = match output {
            bray_bound_tree::CallReportOutput::Abnormal(kind) => {
                bray_bound_tree::CallReportOutput::DeferredAbnormal(kind)
            }
            _ => bray_bound_tree::CallReportOutput::DeferredCompleted,
        };

        self.captured_frame_reports(state, deferred, output, row)
    }

    pub(in crate::analysis) fn observed_task_reports(
        &self,
        state: &ExecutionState,
        expression: BoundExpressionId,
        outcome: bray_bound_tree::StorageTaskOutcome,
    ) -> Option<Arc<bray_bound_tree::ReportDependencies>> {
        use bray_bound_tree::{CallReportOutput, StorageTaskOutcome};

        let (frame, output, row) = match outcome {
            StorageTaskOutcome::Completed { .. } => {
                let (_, _, frame) = self.deferred_body(state, state.admitted_receiver(expression.into()))?;

                (frame, CallReportOutput::DeferredCompleted, None)
            }
            StorageTaskOutcome::Abnormal { depth, kind, row } => (
                self.observed_task_at(state, expression, depth)?,
                CallReportOutput::DeferredAbnormal(Some(kind)),
                row,
            ),
            StorageTaskOutcome::Widened => return None,
        };

        self.captured_frame_reports(state, &frame, output, row)
    }

    pub(in crate::analysis) fn captured_frame_reports(
        &self,
        state: &ExecutionState,
        deferred: &crate::ExecutionDeferredValue,
        output: bray_bound_tree::CallReportOutput,
        selected: Option<usize>,
    ) -> Option<Arc<bray_bound_tree::ReportDependencies>> {
        let mut reports = None;
        let proof = &state.ordinary_proof();

        let matching = |key: &crate::execution_guarantees::FrameReportOwner| {
            matches!(key, crate::execution_guarantees::FrameReportOwner::Boundary(key)
                if *key == output || output.opaque() == Some(*key))
        };

        let formed = deferred
            .producers
            .values()
            .filter(|candidate| deferred::possible(&candidate.selection, proof))
            .flat_map(|candidate| {
                candidate
                    .reports
                    .iter()
                    .filter(move |(key, _)| matching(key))
                    .filter_map(move |(_, reports)| {
                        reports.admitted(|row| {
                            if output.is_abnormal() {
                                selected.is_none_or(|selected| selected == row)
                                    && candidate.entry.admits_failure(row)
                                    && candidate
                                        .entry
                                        .failure_guard(row)
                                        .is_none_or(|guard| proof.can_assume(guard, true))
                            } else {
                                candidate.entry.outputs.is_admitted(row)
                            }
                        })
                    })
            });

        let opaque = deferred
            .unknown
            .iter()
            .filter(|candidate| deferred::possible(&candidate.selection, proof))
            .flat_map(|candidate| {
                candidate
                    .reports
                    .iter()
                    .filter(move |(key, _)| matching(key))
                    .filter_map(|(_, reports)| reports.admitted(|_| true))
            });

        for captured in formed.chain(opaque) {
            if let Some(previous) = &mut reports {
                bray_bound_tree::ReportDependencies::merge(previous, &captured);
            } else {
                reports = Some(captured);
            }
        }

        reports
    }
}
