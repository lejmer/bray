use std::borrow::Cow;

use bray_bound_tree::{StorageOutcomeRows, StorageValueBoundary};

use super::super::super::fixed_point::{FixedPointDomain, FlowDirection};
use super::super::super::id::AnalysisBlockId;
use super::super::super::model::{
    AnalysisBlock, AnalysisCallPhase, AnalysisEdge, AnalysisEdgeKind, AnalysisOperation, AnalysisOperationKind,
    AnalysisRefinement, ControlFlowGraph,
};
use super::super::super::outcomes::{CleanupStates, continue_cleanup};
use super::super::state::ExecutionState;
use super::merge::{ExecutionJoin, join_states};
use super::model::{BlockExecutionEvidence, ExecutionFlow, ExecutionFlowDomain, OperationDomainEvidence};
use crate::CheckerRequestContext;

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
        self.states.output(block).into_iter().flat_map(CleanupStates::states)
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
        mut outcomes: CleanupStates<ExecutionState>,
    ) -> CleanupStates<ExecutionState> {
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
        outcomes: &mut CleanupStates<ExecutionState>,
        block: AnalysisBlockId,
        point: &AnalysisOperation,
        evidence: &mut BlockExecutionEvidence,
    ) {
        let operation = point.kind();

        let expression = operation
            .explicit_attempt_expression()
            .filter(|_| self.certify_predicate || self.has_restricted_operations);

        let mut captured = Vec::new();

        for mut state in outcomes.take() {
            // An operation ends the join that built the state. A join can move its path names
            // only while no operation has copied them into other records.
            state.open_join = None;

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

            self.replay_outcome(outcomes, block, point, (evidence, &mut captured), state);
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
            |continued| {
                outcomes.merge(Cow::Owned(continued), |state, next| {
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

    /// Replays one operation on the state. A call keeps one state: its feasible outputs
    /// and the alternatives of a deferred frame or task are joined where the operation
    /// completes, and a single one is selected.
    fn replay_outcome(
        &self,
        outcomes: &mut CleanupStates<ExecutionState>,
        block: AnalysisBlockId,
        point: &AnalysisOperation,
        (evidence, captured): (&mut BlockExecutionEvidence, &mut Vec<ExecutionState>),
        mut state: ExecutionState,
    ) {
        let operation = point.kind();
        let invocation = operation.occurrence();

        if let Some((frame, alternatives)) = self.deferred_alternatives(&state, operation)
            && alternatives.len() == 1
        {
            self.visit_deferred_alternatives(
                state,
                operation,
                (frame, alternatives),
                |branch| branch,
                |_, branch| self.replay_outcome(outcomes, block, point, (evidence, captured), branch),
            );

            return;
        }

        if let Some(alternatives) = self.split_task_completion(&state, operation) {
            let expression = invocation
                .expression()
                .expect("a task observation retains its await expression");

            let mut completed: Option<ExecutionState> = None;

            for (task, mut branch) in alternatives {
                if self.replay_operation(&mut branch, point, None, Some(task)) {
                    evidence.record_call(&branch, point);

                    // Each result tag publishes the awaited value on its own path.
                    match &mut completed {
                        Some(completed) => self.merge_completion(completed, &branch, expression),
                        None => completed = Some(branch),
                    }
                }
            }

            if let Some(completed) = completed {
                outcomes.merge(Cow::Owned(completed), |state, next| {
                    join_states(state, next, ExecutionJoin::Block(block))
                });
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

        if let [row] = rows {
            if let Some((frame, producer, _)) = &frame {
                state.select_frame_output(frame, producer, *row);
            } else {
                state.select_call_output(invocation, *row);
            }
        }

        let mut observe = |observation: super::super::cleanup::CleanupObservation<'_>| {
            if let Some(observation) = self.reached_cleanup(observation) {
                evidence.cleanup.push((point.id(), observation));
            }
        };

        let completes = self.replay_with_cleanup_continuations(&mut state, point, captured, &mut observe);

        if completes {
            if !matches!(operation, AnalysisOperationKind::Call { .. }) {
                evidence.record_call(&state, point);
            }

            outcomes.merge(Cow::Owned(state), |state, next| {
                join_states(state, next, ExecutionJoin::Block(block))
            });
        }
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

    pub(super) fn replay_edge(
        &self,
        state: &ExecutionState,
        edge: &AnalysisEdge,
        mut emit: impl FnMut(Option<usize>, ExecutionState),
    ) {
        if self.excluded_edges.contains(&edge.id()) {
            return;
        }

        let Some(AnalysisRefinement::InvocationFailure(occurrence, kind)) = edge.refinement() else {
            if let Some(next) = self.finish_edge(state.clone(), edge) {
                emit(None, next);
            }

            return;
        };

        let source = state
            .admitted_failure
            .as_ref()
            .filter(|(site, _)| *site == occurrence)
            .map_or(state, |(_, state)| state.as_ref());

        if self.invocation_failure_rows(source, occurrence, kind).next().is_none() {
            return;
        }

        let flow = self
            .checked_body
            .expect("failure replay retains the checked transition")
            .storage_flow();

        for (row, invalidation) in flow.invocation_failure_mutations(occurrence, kind, edge.id()) {
            let mutation =
                bray_bound_tree::StorageMutation::InvocationFailure { occurrence, kind, edge: edge.id(), row };

            let mut failure = source.clone();

            if !self.assume_failure_row(&mut failure, occurrence, row) {
                continue;
            }

            let completion = flow.completion(mutation);

            let mut writes = completion
                .and_then(|completion| self.replay_failure_writes(&failure, mutation, completion.failure_writes()));

            if !invalidation.is_unchanged() {
                self.invalidate_observations(&mut failure, mutation, invalidation);
            }

            let retirements = flow.capture_retirements(mutation, bray_bound_tree::StorageValueBoundary::Execution);

            failure.retire_captured_storage(retirements);

            if let Some((writes, completion)) = writes.as_mut().zip(completion) {
                writes.retire_storage(retirements);
                self.complete_failed_writes(&mut failure, mutation, writes, completion);
            }

            failure.retire_captured_storage(
                flow.capture_retirements(mutation, bray_bound_tree::StorageValueBoundary::Retirement),
            );

            if let Some(next) = self.finish_edge(failure, edge) {
                emit(row, next);
            }
        }
    }

    pub(super) fn finish_edge(&self, mut next: ExecutionState, edge: &AnalysisEdge) -> Option<ExecutionState> {
        next.cleanup = super::super::super::outcomes::cleanup_successor(next.cleanup.as_ref(), edge)?;

        if edge.kind() != AnalysisEdgeKind::Suspension {
            next.admitted_failure = None;
        }

        self.refine_edge(&mut next, edge).then_some(next)
    }

    pub(in crate::analysis) fn invocation_failure_rows<'a>(
        &'a self,
        state: &'a ExecutionState,
        occurrence: bray_bound_tree::BoundExecutionSite,
        kind: bray_symbols::DependencyFailureKind,
    ) -> impl Iterator<Item = Option<usize>> + 'a {
        let reachable = self.invocation_failures.contains(&(occurrence, kind));

        let deferred = (reachable && kind == bray_symbols::DependencyFailureKind::Panic)
            .then(|| self.direct_await_body(state, occurrence))
            .flatten()
            .and_then(|(_, _, frame)| frame.entry.failure_rows.as_deref());

        let rows = if deferred.is_some() || !reachable {
            Some(&[][..])
        } else {
            self.dependencies
                .calls()
                .get(&occurrence)
                .and_then(|call| call.reports().failures())
        };

        let entry = state.admitted_call(occurrence);

        let calls = rows.into_iter().flatten().enumerate().filter_map(move |(index, row)| {
            (row.covers(kind) && entry.is_none_or(|entry| entry.admits_failure(index))).then_some(Some(index))
        });

        let frames = deferred.into_iter().flatten().filter_map(move |row| {
            (row.covers(kind)
                && row
                    .guard
                    .as_ref()
                    .is_none_or(|guard| state.ordinary_proof().can_assume(guard, true)))
            .then_some(Some(row.index))
        });

        // A call without recorded failure rows fails opaquely.
        calls.chain(frames).chain(rows.is_none().then_some(None))
    }

    /// Where a callee item under a path condition holds on a row that the admitted call can take: `None` where the
    /// condition cannot hold, otherwise the caller's guard for it. The call names the callee's paths, so a guard on
    /// path names alone keeps them. The guard of the row holds too, from `normal` for a normal row. An item stored in
    /// the result at `destination` holds only where the result has every variant whose payload holds it.
    pub(in crate::analysis) fn call_guard<'a>(
        &'a self,
        entry: Option<&'a crate::ExecutionCallEvidence>,
        normal: &'a [bray_symbols::CapturedValueOutcome],
    ) -> impl FnMut(
        bray_bound_tree::StorageEffectRow,
        Option<&bray_symbols::DependencySubject>,
        bray_symbols::ConstantTermId,
    ) -> Option<Option<bray_bound_tree::PathGuard>>
    + 'a {
        use bray_bound_tree::StorageEffectRow;

        let values = self.request.semantic_values();
        let mut rows = std::collections::BTreeMap::new();

        move |row, destination, guard| {
            let Some(entry) = entry else {
                return Some(None);
            };

            let result = stored_result(values, destination);

            let assumptions = rows.entry((row, result.clone())).or_insert_with(|| {
                let mut assumptions = entry.assumptions.clone();

                let guard = match row {
                    StorageEffectRow::Normal(index) | StorageEffectRow::NormalCells(index) => normal
                        .get(index)
                        .and_then(|row| row.guard)
                        .map(|guard| entry.bind_term(values, guard, &result)),
                    StorageEffectRow::Abnormal(_, index) | StorageEffectRow::AbnormalCells(_, index) => {
                        entry.failure_guard(index).cloned()
                    }
                };

                if let Some(guard) = guard {
                    guard.assume(true, &mut assumptions);
                }

                assumptions
            });

            let guard = entry.bind_term(values, guard, &result);
            let proof = self.proofs.ordinary_proof(assumptions);

            // A guard that the call's facts imply leaves the item on every path.
            proof
                .can_assume(&guard, true)
                .then(|| guard.path_guard().filter(|_| proof.can_assume(&guard, false)))
        }
    }

    pub(in crate::analysis) fn assume_failure_row(
        &self,
        state: &mut ExecutionState,
        occurrence: bray_bound_tree::BoundExecutionSite,
        row: Option<usize>,
    ) -> bool {
        let Some(row) = row else {
            return true;
        };

        let Some(entry) = self
            .direct_await_body(state, occurrence)
            .map(|(_, _, frame)| frame.entry.as_ref())
            .or_else(|| state.admitted_call(occurrence))
        else {
            return true;
        };

        if !entry.admits_failure(row) {
            return false;
        }

        let Some(guard) = entry.failure_guard(row).cloned() else {
            return true;
        };

        if !state.ordinary_proof().can_assume(&guard, true) {
            return false;
        }

        guard.assume(true, &mut state.assumptions);
        self.refine_witnesses(state);

        true
    }
}

impl<C: CheckerRequestContext + ?Sized> FixedPointDomain for ExecutionFlowDomain<'_, '_, C> {
    type State = CleanupStates<ExecutionState>;

    fn direction(&self) -> FlowDirection {
        FlowDirection::Forward
    }

    fn bottom(&self) -> Self::State {
        CleanupStates::default()
    }

    fn boundary(&self) -> Self::State {
        let body = self
            .checked_body
            .expect("execution certification reuses the checked storage flow");

        self.entry_state(body.storage_flow().entry_observations())
            .map_or_else(CleanupStates::default, CleanupStates::entry)
    }

    fn merge(&self, block: Option<AnalysisBlockId>, target: &mut Self::State, boundary: &Self::State) -> bool {
        let mut changed = false;

        let join = block.map_or(ExecutionJoin::Boundary, |block| {
            ExecutionJoin::incoming_block(self.graph, block)
        });

        for state in boundary.states() {
            changed |= target.merge(Cow::Borrowed(state), |state, next| join_states(state, next, join));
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

        for state in source.states() {
            self.replay_edge(state, edge, |_, incoming| {
                changed |= target.merge(Cow::Owned(incoming), |state, next| join_states(state, next, join));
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

        for state in source.into_states() {
            if !state.completion_dependencies.is_empty() {
                self.consumed_completion_dependencies
                    .lock()
                    .expect("completion dependency lock is not poisoned")
                    .extend(state.completion_dependencies.iter().copied());
            }

            if let Some(incoming) = self.finish_edge(state, edge) {
                changed |= target.merge(Cow::Owned(incoming), |state, next| join_states(state, next, join));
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

/// The result of a call as far as an item stored at `destination` knows it. A value stored in a union variant's payload
/// field exists only where the union has that variant, so each payload field on the path fixes the tag of its union.
fn stored_result(
    values: &bray_symbols::SemanticValueStore,
    destination: Option<&bray_symbols::DependencySubject>,
) -> crate::ExecutionCondition {
    use crate::{ExecutionCondition, ExecutionConditionKind};
    use bray_symbols::{DependencyProjection, DependencySubjectRoot};

    let mut result = ExecutionCondition::unknown();

    let Some(destination) =
        destination.filter(|destination| destination.subject_root() == DependencySubjectRoot::Result)
    else {
        return result;
    };

    for projection in destination.projections().iter().rev() {
        let variant = match projection {
            DependencyProjection::UnionPayloadField { variant, .. } => Some(*variant),
            _ => None,
        };

        if variant.is_none() && result.is_unknown() {
            continue;
        }

        let Some(projection) = crate::storage::storage_projection(values, *projection) else {
            result = ExecutionCondition::unknown();
            continue;
        };

        if !result.is_unknown() {
            result = ExecutionCondition::constructed(ExecutionCondition::unknown(), [(projection, result)].into());
        }

        if let Some(variant) = variant {
            result = ExecutionCondition::new(ExecutionConditionKind::Tagged(variant, result.into()));
        }
    }

    result
}
