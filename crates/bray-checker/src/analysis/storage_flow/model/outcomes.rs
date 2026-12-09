use std::borrow::Cow;
use std::sync::Arc;

use crate::analysis::guarantee::ExecutionJoin;
use crate::analysis::id::AnalysisBlockId;
use crate::analysis::model::{AnalysisCallPhase, AnalysisOperation, AnalysisOperationKind};
use crate::analysis::outcomes::{CleanupStates, continue_cleanup};
use crate::analysis::storage_flow::check::StorageFlowCollector;
use crate::{CheckerRequestContext, ExecutionDeferredValue};

use super::StorageFlowState;

type FrameAlternatives = (Arc<ExecutionDeferredValue>, Vec<ExecutionDeferredValue>);

/// One storage state for ordinary flow and one for each saved cleanup position.
#[derive(Clone, Default, Eq, PartialEq)]
pub(in crate::analysis::storage_flow) struct StorageFlowOutcomes(CleanupStates<StorageFlowState>);

impl StorageFlowOutcomes {
    pub(super) fn entry(state: StorageFlowState) -> Self {
        Self(CleanupStates::entry(state))
    }

    pub(in crate::analysis::storage_flow) fn states(&self) -> impl Iterator<Item = &StorageFlowState> {
        self.0.states()
    }

    pub(super) fn into_states(self) -> impl Iterator<Item = StorageFlowState> {
        self.0.into_states()
    }

    pub(in crate::analysis::storage_flow) fn apply_operation<C: CheckerRequestContext + ?Sized>(
        &mut self,
        collector: &mut StorageFlowCollector<'_, C>,
        block: AnalysisBlockId,
        operation: &AnalysisOperation,
    ) {
        let mut outputs = Vec::new();

        for state in self.0.take() {
            Self::apply_state(collector, operation, state, &mut outputs);
        }

        for state in outputs {
            self.merge(Some(block), Cow::Owned(state));
        }

        let captured = std::mem::take(&mut collector.captured_cleanup);

        continue_cleanup(
            operation.id(),
            captured,
            |continued, next| {
                collector.resume_cleanup(continued, operation);
                next.append(&mut collector.cleanup_continuations);

                true
            },
            |current, incoming| current.merge(incoming, None),
            |continued| {
                self.merge(Some(block), Cow::Owned(continued));
            },
        );
    }

    /// Applies one operation to one state. A call keeps one state: its feasible outputs and the
    /// alternatives of a deferred frame or task are joined where the operation completes, and a
    /// single one is selected.
    fn apply_state<C: CheckerRequestContext + ?Sized>(
        collector: &mut StorageFlowCollector<'_, C>,
        operation: &AnalysisOperation,
        mut state: StorageFlowState,
        outputs: &mut Vec<StorageFlowState>,
    ) {
        let rows = collector.prepare_operation_outcomes(&mut state, operation);
        let invocation = operation.kind().occurrence();

        if let [row] = rows[..] {
            state
                .execution
                .as_mut()
                .expect("a bound output has an execution state")
                .select_call_output(invocation, row);
        }

        Self::apply_selected(collector, operation, state, outputs);
    }

    fn apply_selected<C: CheckerRequestContext + ?Sized>(
        collector: &mut StorageFlowCollector<'_, C>,
        operation: &AnalysisOperation,
        mut state: StorageFlowState,
        outputs: &mut Vec<StorageFlowState>,
    ) {
        let kind = operation.kind();
        let execution = state.execution.as_ref().expect("reached operation retains execution facts");

        let frames = match collector.execution.deferred_alternatives(execution, kind) {
            Some((frame, alternatives)) if alternatives.len() == 1 => {
                collector.execution.visit_deferred_alternatives(
                    state,
                    kind,
                    (frame, alternatives),
                    operation_execution,
                    |_, branch| Self::apply_selected(collector, operation, branch, outputs),
                );

                return;
            }
            frames => frames,
        };

        if let Some((frame, producer, rows)) = collector.execution.direct_await_outputs(execution, kind) {
            if let [row] = rows[..] {
                state
                    .execution
                    .as_mut()
                    .expect("selected await retains execution facts")
                    .select_frame_output(&frame, &producer, row);
            }

            collector.apply_operation(&mut state, operation, None);
            outputs.push(state);

            return;
        }

        if let Some(alternatives) = collector.execution.split_task_completion(execution, kind) {
            let expression = kind
                .occurrence()
                .expression()
                .expect("a task observation retains its await expression");

            let mut completed = StorageFlowState::default();

            state.execution = None;

            for (selected, execution) in alternatives {
                let mut branch = state.clone();

                branch.execution = Some(execution);

                let mut branch = Self::apply_refined(collector, operation, branch, Some(selected));

                // Each result tag publishes the awaited value on its own path.
                if !completed.reachable {
                    completed = branch;
                } else if branch.reachable {
                    collector.merge_completed(&mut completed, &mut branch, expression);
                }
            }

            outputs.push(completed);

            return;
        }

        let branch = Self::apply_widened(collector, operation, state, frames, None);

        collector.captured_cleanup.append(&mut collector.cleanup_continuations);
        outputs.push(branch);
    }

    fn apply_refined<C: CheckerRequestContext + ?Sized>(
        collector: &mut StorageFlowCollector<'_, C>,
        operation: &AnalysisOperation,
        state: StorageFlowState,
        task: Option<crate::analysis::guarantee::TaskSelection>,
    ) -> StorageFlowState {
        let execution = state.execution.as_ref().expect("refined operation retains execution facts");
        let frames = collector.execution.deferred_alternatives(execution, operation.kind());

        Self::apply_widened(collector, operation, state, frames, task)
    }

    fn apply_widened<C: CheckerRequestContext + ?Sized>(
        collector: &mut StorageFlowCollector<'_, C>,
        operation: &AnalysisOperation,
        mut state: StorageFlowState,
        frames: Option<FrameAlternatives>,
        task: Option<crate::analysis::guarantee::TaskSelection>,
    ) -> StorageFlowState {
        let Some(frames) = frames else {
            // The provisional enclosing Completed branch can now identify its body.
            let task = task.filter(|selection| selection.outcome != bray_bound_tree::StorageTaskOutcome::Widened);

            collector.apply_operation(&mut state, operation, task);

            return state;
        };

        let kind = operation.kind();
        let mut merged = StorageFlowState::default();

        // Keep the nested merge at this producer before returning to the enclosing frame.
        collector
            .execution
            .visit_deferred_alternatives(state, kind, frames, operation_execution, |_, branch| {
                let mut branch = Self::apply_refined(collector, operation, branch, task.clone());

                if !merged.reachable {
                    merged = branch;
                } else if matches!(kind, AnalysisOperationKind::Call { phase: AnalysisCallPhase::Completion, .. }) {
                    let expression = kind
                        .occurrence()
                        .expression()
                        .expect("deferred completion retains its await expression");

                    collector.merge_completed(&mut merged, &mut branch, expression);
                } else {
                    let join = if matches!(
                        kind,
                        AnalysisOperationKind::Call { phase: AnalysisCallPhase::Attempt, .. }
                            | AnalysisOperationKind::Bound(_)
                    ) {
                        ExecutionJoin::Production(
                            kind.occurrence().expression().expect("frame attempt retains its result"),
                        )
                    } else {
                        ExecutionJoin::Boundary
                    };

                    merged.merge(&branch, join);
                }
            });

        merged
    }

    pub(super) fn merge<'join>(
        &mut self,
        join: impl Into<ExecutionJoin<'join>>,
        incoming: Cow<'_, StorageFlowState>,
    ) -> bool {
        if !incoming.reachable {
            return false;
        }

        let join = join.into();

        self.0.merge(incoming, |state, incoming| state.merge(incoming, join))
    }
}

fn operation_execution(branch: &mut StorageFlowState) -> &mut crate::analysis::guarantee::ExecutionState {
    branch.execution.as_mut().expect("selected frame retains execution facts")
}
