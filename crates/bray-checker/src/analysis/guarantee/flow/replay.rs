use std::borrow::Cow;

use bray_bound_tree::{StorageOutcomeRows, StorageValueBoundary};

use super::super::super::fixed_point::{FixedPointDomain, FlowDirection};
use super::super::super::id::AnalysisBlockId;
use super::super::super::model::{
    AnalysisBlock, AnalysisCallPhase, AnalysisEdge, AnalysisOperation, AnalysisOperationKind, ControlFlowGraph,
};
use super::super::super::outcomes::{
    FlowOutcomes, OutcomePath, OutcomeStep, apply_call_rows, catch_path, continue_cleanup, edge_path, extend_path,
};
use super::super::state::ExecutionState;
use super::merge::{ExecutionJoin, join_states};
use super::model::{BlockExecutionEvidence, ExecutionFlow, ExecutionFlowDomain, OperationDomainEvidence};
use crate::CheckerRequestContext;

/// Cleanup suffixes captured while one operation replays, with the outcome path of their state.
type CapturedCleanup = Vec<(Option<OutcomePath>, ExecutionState)>;

impl<C: CheckerRequestContext + ?Sized> ExecutionFlow<'_, '_, C> {
    pub(in crate::analysis::guarantee) fn is_block_reachable(&self, block: AnalysisBlockId) -> bool {
        self.reached_acyclic.contains(&block)
            || self
                .states
                .state(block)
                .is_some_and(|outcomes| outcomes.states().next().is_some())
    }

    pub(in crate::analysis::guarantee) fn entry(&self, block: AnalysisBlockId) -> Option<Cow<'_, ExecutionState>> {
        let join = ExecutionJoin::incoming_block(self.domain.graph, block);

        self.states.state(block)?.joined(|state, next| {
            join_states(state, next, join);
        })
    }

    pub(in crate::analysis::guarantee) fn output_states(
        &self,
        block: AnalysisBlockId,
    ) -> impl Iterator<Item = &ExecutionState> {
        self.states.output(block).into_iter().flat_map(FlowOutcomes::states)
    }

    pub(in crate::analysis::guarantee) fn output(&self, block: AnalysisBlockId) -> Option<Cow<'_, ExecutionState>> {
        self.states.output(block)?.joined(|state, next| {
            join_states(state, next, ExecutionJoin::Block(block));
        })
    }

    /// Returns the state of every outcome that crosses `edge`.
    pub(in crate::analysis::guarantee) fn edge_outputs(&self, edge: &AnalysisEdge) -> Vec<ExecutionState> {
        let mut outputs = Vec::new();

        for state in self.output_states(edge.source()) {
            self.domain.replay_edge(state, edge, |_, reached| outputs.push(reached));
        }

        outputs
    }
}

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(super) fn transfer_owned(
        &self,
        block: &AnalysisBlock,
        mut outcomes: FlowOutcomes<ExecutionState>,
    ) -> FlowOutcomes<ExecutionState> {
        let mut evidence = BlockExecutionEvidence::default();

        for operation in block.operations().iter().filter_map(|id| self.graph.operation(*id)) {
            if outcomes.states().next().is_none() {
                evidence.first_unreached = Some(operation.id());

                break;
            }

            self.replay_outcomes(&mut outcomes, block.id(), operation, &mut evidence);
        }

        let mut records = self.candidate_evidence.lock().expect("candidate evidence lock is not poisoned");

        if evidence.is_empty() {
            records.remove(&block.id());
        } else {
            records.insert(block.id(), evidence);
        }

        outcomes
    }

    fn merge_reached_edge(
        &self,
        target: &mut FlowOutcomes<ExecutionState>,
        (edge, join): (&AnalysisEdge, ExecutionJoin<'_>),
        path: Option<&OutcomePath>,
        row: Option<usize>,
        state: ExecutionState,
    ) -> bool {
        let path = catch_path(edge, path)
            .or_else(|| edge_path(self.graph, edge, path, self.result_edges.contains(&edge.id()), row));

        target.merge(path, Cow::Owned(state), |current, incoming| {
            join_states(current, incoming, join)
        })
    }

    pub(super) fn replay_admission(
        &self,
        state: &mut ExecutionState,
        point: &AnalysisOperation,
        selection: Option<&StorageOutcomeRows>,
    ) {
        let operation = point.kind();
        let invocation = operation.occurrence();

        let flow = self
            .checked_body
            .expect("execution admission retains its checked storage transition")
            .storage_flow();

        let retirements = flow.operation_retirements(point.id(), StorageValueBoundary::Admission, selection);

        state.retire_captured_storage(&retirements);

        // The snapshot itself has no pending outcomes. A looping suspension can
        // replace it at the same stable operation site.
        state.admitted_failure = None;

        if !bray_symbols::DependencyFailureKind::ALL
            .into_iter()
            .any(|kind| flow.invocation_can_fail(invocation, kind))
        {
            return;
        }

        let mut failure = state.clone();

        if let Some(expression) = operation.awaited_expression() {
            self.suspend_awaited_execution(&mut failure, expression);
        }

        state.admitted_failure = Some((invocation, std::sync::Arc::new(failure)));
    }

    pub(super) fn prepare_replay_outputs(&self, state: &mut ExecutionState, operation: &AnalysisOperation) {
        let AnalysisOperationKind::Call { invocation, phase: AnalysisCallPhase::Attempt } = operation.kind() else {
            return;
        };

        if state.admitted_call(invocation).is_none_or(|entry| !entry.outputs.0.is_empty()) {
            return;
        }

        if let Some(values) = self
            .checked_body
            .and_then(|body| body.storage_flow().attempt_values(operation.id(), None))
        {
            self.prepare_captured_values(state, invocation, values);
        }
    }

    fn replay_outcomes(
        &self,
        outcomes: &mut FlowOutcomes<ExecutionState>,
        block: AnalysisBlockId,
        point: &AnalysisOperation,
        evidence: &mut BlockExecutionEvidence,
    ) {
        let operation = point.kind();

        let expression = operation
            .explicit_attempt_expression()
            .filter(|_| self.certify_predicate || self.has_restricted_operations);

        let mut captured = Vec::new();

        for (mut budget, incoming) in outcomes.take() {
            for (path, mut state) in incoming {
                if let Some(expression) = expression
                    && let Some(proof) = self.operation_domain(&state, expression)
                {
                    evidence
                        .operation_domains
                        .entry(expression)
                        .and_modify(|current| current.merge(proof))
                        .or_insert(proof);
                }

                if operation.awaited_expression().is_some() {
                    self.prepare_frame_execution(&mut state, point, None, |_, _, _| {});
                }

                self.replay_outcome(outcomes, block, point, (&mut budget, evidence, &mut captured), path, state);
            }
        }

        let mut observe = |observation: super::super::cleanup::CleanupObservation<'_>| {
            if let Some(observation) = self.reached_cleanup(observation) {
                evidence.cleanup.push((point.id(), observation));
            }
        };

        continue_cleanup(
            point.id(),
            captured,
            |continued, next| self.replay_with_cleanup_continuations(continued, point, next, &mut observe),
            |current, incoming| join_states(current, incoming, ExecutionJoin::Boundary),
            |path, continued| {
                outcomes.merge(path, Cow::Owned(continued), |state, next| {
                    join_states(state, next, ExecutionJoin::Block(block))
                });
            },
        );
    }

    fn operation_domain(
        &self,
        state: &ExecutionState,
        expression: bray_bound_tree::BoundExpressionId,
    ) -> Option<OperationDomainEvidence> {
        if !self.certify_predicate
            && !matches!(self.semantics.selections().expression(expression),
                Some(bray_bound_tree::SemanticSelection::Operation(operation)) if operation.has_restricted_domain())
        {
            return None;
        }

        let mut integer_maximum = None;

        let proven = self.operation_is_valid(state, expression, &mut integer_maximum);

        Some(OperationDomainEvidence { proven, integer_maximum })
    }

    fn replay_outcome(
        &self,
        outcomes: &mut FlowOutcomes<ExecutionState>,
        block: AnalysisBlockId,
        point: &AnalysisOperation,
        (budget, evidence, captured): (&mut usize, &mut BlockExecutionEvidence, &mut CapturedCleanup),
        path: Option<OutcomePath>,
        mut state: ExecutionState,
    ) {
        let operation = point.kind();
        let invocation = operation.occurrence();

        if let Some((frame, alternatives)) = self.deferred_alternatives(&state, operation)
            && alternatives.len() - 1 <= *budget
        {
            *budget -= alternatives.len() - 1;

            self.visit_deferred_alternatives(
                state,
                operation,
                (frame, alternatives),
                |branch| branch,
                |producer, branch| {
                    let path = Some(extend_path(path.as_ref(), OutcomeStep::Frame(invocation, producer)));

                    self.replay_outcome(outcomes, block, point, (budget, evidence, captured), path, branch);
                },
            );

            return;
        }

        if let Some(alternatives) = self.split_task_completion(&state, operation, *budget + 1) {
            *budget -= alternatives.len().saturating_sub(1);

            for (task, mut branch) in alternatives {
                let outcome = task.outcome;

                if self.replay_operation(&mut branch, point, None, Some(task)) {
                    evidence.record_call(&branch, point);

                    let path = Some(extend_path(path.as_ref(), OutcomeStep::TaskCompletion(invocation, outcome)));

                    outcomes.merge(path, Cow::Owned(branch), |state, next| {
                        join_states(state, next, ExecutionJoin::Block(block))
                    });
                }
            }

            return;
        }

        let frame = self.direct_await_outputs(&state, operation);
        let call_rows;

        let attempt = matches!(operation, AnalysisOperationKind::Call { phase: AnalysisCallPhase::Attempt, .. });

        let rows = if attempt {
            self.prepare_replay_outputs(&mut state, point);

            // Certification checks the admitted invocation before a successful
            // result can supply additional knowledge about its inputs.
            evidence.record_call(&state, point);
            call_rows = self.feasible_call_outputs(&state, invocation);

            &call_rows
        } else {
            frame.as_ref().map_or(&[][..], |(_, _, rows)| rows.as_slice())
        };

        apply_call_rows(state, path, invocation, rows, budget, |mut state, path, selected, _| {
            if let Some(row) = selected {
                if let Some((frame, producer, _)) = &frame {
                    state.select_frame_output(frame, producer, row);
                } else {
                    state.select_call_output(invocation, row);
                }
            }

            let mut observe = |observation: super::super::cleanup::CleanupObservation<'_>| {
                if let Some(observation) = self.reached_cleanup(observation) {
                    evidence.cleanup.push((point.id(), observation));
                }
            };

            let mut continuations = Vec::new();
            let completes = self.replay_with_cleanup_continuations(&mut state, point, &mut continuations, &mut observe);

            captured.extend(continuations.into_iter().map(|continued| (path.clone(), continued)));

            if completes {
                if !matches!(operation, AnalysisOperationKind::Call { .. }) {
                    evidence.record_call(&state, point);
                }

                outcomes.merge(path, Cow::Owned(state), |state, next| {
                    join_states(state, next, ExecutionJoin::Block(block))
                });
            }
        });
    }

    fn replay_with_cleanup_continuations(
        &self,
        state: &mut ExecutionState,
        point: &AnalysisOperation,
        continuations: &mut Vec<ExecutionState>,
        observe: &mut super::super::cleanup::Observer<'_>,
    ) -> bool {
        let cleanup = matches!(point.kind(), AnalysisOperationKind::ScopeExit { .. })
            || self
                .checked_body
                .is_some_and(|body| body.storage_flow().cleanup_entry(point.id(), None).is_some());

        let mut emit = |observation: super::super::cleanup::CleanupObservation<'_>| {
            if let super::super::cleanup::CleanupObservation::Continuation(state) = observation {
                continuations.push(*state);
            } else {
                observe(observation);
            }
        };

        self.replay_operation(
            state,
            point,
            cleanup.then_some(&mut emit as &mut super::super::cleanup::Observer<'_>),
            None,
        )
    }
}

impl<C: CheckerRequestContext + ?Sized> FixedPointDomain for ExecutionFlowDomain<'_, '_, C> {
    type State = FlowOutcomes<ExecutionState>;

    fn direction(&self) -> FlowDirection {
        FlowDirection::Forward
    }

    fn bottom(&self) -> Self::State {
        FlowOutcomes::default()
    }

    fn boundary(&self) -> Self::State {
        let body = self
            .checked_body
            .expect("execution certification reuses the checked storage flow");

        self.entry_state(body.storage_flow().entry_observations())
            .map_or_else(FlowOutcomes::default, FlowOutcomes::entry)
    }

    fn merge(&self, block: Option<AnalysisBlockId>, target: &mut Self::State, boundary: &Self::State) -> bool {
        let mut changed = false;

        let join = block.map_or(ExecutionJoin::Boundary, |block| {
            ExecutionJoin::incoming_block(self.graph, block)
        });

        for (path, state) in boundary.iter() {
            changed |= target.merge(path.cloned(), Cow::Borrowed(state), |state, next| {
                join_states(state, next, join)
            });
        }

        changed
    }

    fn transfer(&self, block: &AnalysisBlock, source: &Self::State) -> Self::State {
        // Cyclic inputs remain available for convergence and rank checks.
        self.transfer_owned(block, source.clone())
    }

    fn propagate(&self, source: &Self::State, edge: &AnalysisEdge, target: &mut Self::State) -> bool {
        let mut changed = false;
        let join = ExecutionJoin::incoming_block(self.graph, edge.target());

        for (path, state) in source.iter() {
            self.replay_edge(state, edge, |row, incoming| {
                changed |= self.merge_reached_edge(target, (edge, join), path, row, incoming);
            });
        }

        changed
    }

    fn propagate_settled_output(
        &self,
        source: &mut Option<Self::State>,
        edge: &AnalysisEdge,
        target: &mut Self::State,
    ) -> bool {
        if self.excluded_edges.contains(&edge.id()) {
            return false;
        }

        if self.completion_blocks.contains(&edge.source()) {
            return self.propagate(source.as_ref().expect("completion retains its output"), edge, target);
        }

        let source = source.take().expect("a settled sequential predecessor has an output");
        let join = ExecutionJoin::incoming_block(self.graph, edge.target());
        let mut changed = false;

        for (path, state) in source.into_states() {
            if !state.completion_dependencies.is_empty() {
                self.consumed_completion_dependencies
                    .lock()
                    .expect("completion dependency lock is not poisoned")
                    .extend(state.completion_dependencies.iter().copied());
            }

            if let Some(incoming) = self.finish_edge(state, edge) {
                changed |= self.merge_reached_edge(target, (edge, join), path.as_ref(), None, incoming);
            }
        }

        changed
    }

    fn convergence_bound(&self, graph: &ControlFlowGraph) -> usize {
        graph
            .blocks()
            .len()
            .saturating_mul(graph.operations().len().saturating_add(graph.edges().len()).saturating_add(1))
            .saturating_mul(16)
    }
}
