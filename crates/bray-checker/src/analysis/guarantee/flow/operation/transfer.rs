use super::super::model::ExecutionFlowDomain;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundExpressionId, StorageOutcomeRows, StorageStateTarget, StorageValueBoundary,
};

use crate::CheckerRequestContext;
use crate::analysis::model::{AnalysisCallPhase, AnalysisOperation, AnalysisOperationKind};
use crate::execution_guarantees::ExecutionCondition;

use super::super::super::state::ExecutionState;

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis::guarantee::flow) fn replay_operation(
        &self,
        state: &mut ExecutionState,
        point: &AnalysisOperation,
        observe: Option<&mut super::super::super::cleanup::Observer<'_>>,
        task: Option<super::super::TaskSelection>,
    ) -> bool {
        let operation = point.kind();
        let body = self.checked_body.expect("execution replay retains its checked body");
        let flow = body.storage_flow();

        if let AnalysisOperationKind::ScopedResult(transfer) = operation {
            self.transfer_scoped_result(state, transfer);

            state.retire_captured_storage(&flow.operation_retirements(
                point.id(),
                StorageValueBoundary::Execution,
                None,
            ));

            return true;
        }

        if !matches!(
            operation,
            super::super::super::super::model::AnalysisOperationKind::Result {
                phase: super::super::super::super::model::AnalysisResultPhase::Begin,
                ..
            }
        ) && let bray_bound_tree::BoundExecutionSite::Node(node) = operation.occurrence()
            && !self.assume_patterns(state, body.refinements().refinements_before(node).iter())
        {
            return false;
        }

        if !self.transition_cleanup(state, point, observe) {
            return false;
        }

        let expression = operation.occurrence().expression();

        let captures = flow.input_captures(point.id(), None).unwrap_or_default();

        if let Some(expression) = self.single_phase_invocation(operation) {
            self.admit_inline_invocation(state, expression, captures);

            if let Some(values) = flow.attempt_values(point.id(), None) {
                self.prepare_captured_values(state, expression.into(), values);
            }
        }

        self.prepare_replay_outputs(state, point);

        if let AnalysisOperationKind::Call { invocation, phase: AnalysisCallPhase::Attempt } = operation {
            self.prepare_failure_rows(state, invocation);
        }

        let task = task.or_else(|| self.task_observation_outcome(state, operation));
        let selection = self.operation_outcome_rows(state, operation, task.as_ref());
        let rows = selection.as_ref();
        let invalidation = flow.selected_operation_invalidation(point.id(), selection.as_ref());
        let target = |kind| flow.operation_target(point.id(), kind, rows);

        let assignment = expression
            .filter(|_| {
                matches!(
                    operation,
                    AnalysisOperationKind::Bound(_) | AnalysisOperationKind::AssignmentInstall(_)
                )
            })
            .and_then(|expression| target(StorageStateTarget::Assignment(expression)))
            .filter(|target| target.is_exact())
            .and_then(|target| {
                let plan = operation
                    .storage_plans(self.storage)
                    .find(|plan| plan.purpose() == bray_bound_tree::StorageAccessPurpose::Assignment)?;

                let ty = self
                    .storage
                    .access(plan.access())
                    .expect("an assignment target has its checked access")
                    .reached_type();

                Some((target, ty))
            });

        if task.is_some() && invalidation.is_none() && flow.operation_invalidation(point.id()).is_some() {
            return false;
        }

        let invalidation = invalidation.as_deref();

        if let Some(expression) = operation.explicit_attempt_expression()
            && let Some(target) = target(StorageStateTarget::MemoryRead(expression))
        {
            self.observe_memory_read(state, expression, Some(target));
        }

        let captures_failure_entry = matches!(
            operation,
            crate::analysis::model::AnalysisOperationKind::Call {
                phase: crate::analysis::model::AnalysisCallPhase::Attempt,
                ..
            }
        ) && operation
            .explicit_attempt_expression()
            .and_then(|expression| self.memory.operation(expression))
            .is_none_or(|operation| crate::memory::execution::commits_buffer_cleanup(operation.kind()));

        if let Some(expression) = operation.awaited_expression() {
            self.admit_await_inputs(state, expression);
        } else {
            self.prepare_frame_execution(state, point, None, |_, _, _| {});
        }

        if captures_failure_entry {
            let invocation = operation.occurrence();
            let inputs = self.admit_call_inputs(state, invocation);

            self.replay_storage_moves(state, point, rows);
            self.replay_admission(state, point, selection.as_ref());
            self.produce_call_attempt(state, invocation, inputs, invalidation, assignment);
        } else {
            if operation.awaited_expression().is_some() {
                self.replay_admission(state, point, selection.as_ref());
            }

            let ordinary = task.is_none().then_some(invalidation).flatten();

            self.transfer_operation(state, operation, ordinary, assignment, captures);

            if let AnalysisOperationKind::Call { invocation, phase: AnalysisCallPhase::Input } = operation {
                let _ = self.capture_entry_check(state, invocation);

                self.assume_value_requirements(state, invocation);
            }

            self.replay_storage_moves(state, point, rows);
        }

        if let (Some(task), Some(invalidation)) = (task, invalidation) {
            let mutation = bray_bound_tree::StorageMutation::TaskObservation {
                occurrence: operation.occurrence(),
                operation: point.id(),
                outcome: task.outcome,
            };

            self.invalidate_observations(state, mutation, invalidation);
        }

        let retirements = flow.operation_retirements(point.id(), StorageValueBoundary::Execution, selection.as_ref());

        state.retire_captured_storage(&retirements);

        let completion = flow.operation_completion(point.id(), selection.as_ref());
        let write_target = expression.and_then(|expression| target(StorageStateTarget::MemoryWrite(expression)));

        self.complete_operation(state, operation, completion.as_deref(), write_target);

        let retirements = flow.operation_retirements(point.id(), StorageValueBoundary::Retirement, selection.as_ref());

        state.retire_captured_storage(&retirements);

        true
    }

    fn replay_storage_moves(
        &self,
        state: &mut ExecutionState,
        operation: &AnalysisOperation,
        rows: Option<&StorageOutcomeRows>,
    ) {
        let flow = self
            .checked_body
            .expect("execution replay retains its checked storage transitions")
            .storage_flow();

        for plan in operation.kind().storage_plans(self.storage) {
            if self.storage.effective_purpose(plan) == bray_bound_tree::StorageAccessPurpose::Move
                && let Some(target) = flow.operation_target(operation.id(), StorageStateTarget::Access(plan), rows)
            {
                self.observe_storage_move(state, plan, Some(target));
            }
        }
    }

    pub(in crate::analysis) fn single_phase_invocation(
        &self,
        operation: crate::analysis::model::AnalysisOperationKind,
    ) -> Option<BoundExpressionId> {
        let crate::analysis::model::AnalysisOperationKind::Bound(AnyBoundNodeId::Expression(expression)) = operation
        else {
            return None;
        };

        let site = expression.into();

        (self.dependencies.calls().contains_key(&site)
            || self.memory.operation(expression).is_some()
            || self
                .request
                .trusted_contracts()
                .is_some_and(|contracts| contracts.calls.contains_key(&site)))
        .then_some(expression)
    }

    pub(in crate::analysis) fn transfer_operation(
        &self,
        state: &mut ExecutionState,
        operation: super::super::super::super::model::AnalysisOperationKind,
        invalidation: Option<&bray_bound_tree::StorageInvalidation>,
        assignment: Option<(&bray_bound_tree::StorageTarget, bray_symbols::TypeId)>,
        captures: &[bray_bound_tree::StorageValueCapture],
    ) {
        if let super::super::super::super::model::AnalysisOperationKind::Result { expression, phase } = operation {
            match phase {
                super::super::super::super::model::AnalysisResultPhase::Begin => {
                    if self.values.can_repeat(expression.into()) {
                        state.retire_evaluation(bray_bound_tree::StorageMutation::Operation(expression.into()));
                    }

                    self.vacate_expression_slot(state, expression);
                    state.expressions.remove(&expression);
                    state.pending_results.remove(&expression);

                    if self
                        .request
                        .view()
                        .expression(expression)
                        .is_some_and(BoundExpression::accumulates_generator_result)
                        && self.semantics.types().expression(expression).is_some_and(|ty| {
                            matches!(
                                self.request.semantic_values().type_data(ty.ty()),
                                bray_symbols::TypeData::Generator(_)
                            )
                        })
                    {
                        self.produce_region_result(state, expression, ExecutionCondition::unknown());
                    }
                }
                super::super::super::super::model::AnalysisResultPhase::Production => {
                    let value = self.produce_value(state, expression);

                    state.pending_results.insert(
                        expression,
                        ExecutionCondition::scalar_observation(
                            ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression)),
                            value.computed_value().clone(),
                        ),
                    );
                }
                super::super::super::super::model::AnalysisResultPhase::Completion => {
                    self.publish_result(state, expression);
                }
            }

            return;
        }

        if let super::super::super::super::model::AnalysisOperationKind::Call { invocation, phase } = operation {
            use super::super::super::super::model::AnalysisCallPhase;
            use bray_bound_tree::BoundExecutionSite as Site;

            match phase {
                AnalysisCallPhase::Input => {
                    if matches!(
                        invocation,
                        Site::Iterate(_) | Site::Next(_) | Site::ScopedEnter(_) | Site::ScopedExit(_)
                    ) && let Some(result) = self.invocation_result_place(invocation)
                    {
                        state.vacate(result);
                    }

                    if let Site::CallInput { .. } = invocation {
                        state.vacate(self.input_place(invocation).expect("staged input retains its actual slot"));
                    }

                    if let Site::Node(AnyBoundNodeId::Expression(expression)) = invocation {
                        self.vacate_expression_slot(state, expression);
                        state.expressions.remove(&expression);
                        state.pending_results.remove(&expression);
                    }

                    if self.values.can_repeat(invocation) {
                        state.retire_evaluation(bray_bound_tree::StorageMutation::Operation(invocation));
                    }

                    if let Some(entry) = self.call_entry(state, invocation, captures) {
                        state.entries.insert(invocation, entry.into());
                    }
                }
                AnalysisCallPhase::Attempt => {
                    let admitted = self.admit_call_inputs(state, invocation);

                    self.produce_call_attempt(state, invocation, admitted, invalidation, assignment);
                }
                AnalysisCallPhase::Completion => {}
            }

            return;
        }

        if let AnalysisOperationKind::AssignmentInstall(expression) = operation {
            let result = self
                .private_operator_result(expression)
                .expect("assignment retains the selected operator's result");

            let value = result.value_in(&state.current).unwrap_or_else(ExecutionCondition::unknown);

            if let Some(invalidation) = invalidation {
                self.invalidate_observations(
                    state,
                    bray_bound_tree::StorageMutation::AssignmentInstall(expression),
                    invalidation,
                );
            }

            if let Some((target, ty)) = assignment {
                let source = self
                    .storage
                    .invocation_result(expression.into())
                    .expect("selected operator has its own storage");

                let source_ty = self
                    .storage
                    .access(source)
                    .expect("assignment source has its checked type")
                    .reached_type();

                self.publish_current_value(
                    state,
                    target,
                    ty,
                    value.coerce(self.request.semantic_values(), source_ty, ty),
                );
            }

            state.vacate(result);

            let unit = self.produce_value(state, expression);

            self.publish_expression(state, expression, unit);

            return;
        }

        if matches!(
            operation,
            super::super::super::super::model::AnalysisOperationKind::ScopeExit { .. }
                | super::super::super::super::model::AnalysisOperationKind::Suspension {
                    kind: super::super::super::super::model::AnalysisSuspensionKind::ScopedCall,
                    ..
                }
        ) {
            return;
        }

        let awaited = operation.awaited_expression();

        match operation.node() {
            AnyBoundNodeId::Expression(expression) => {
                if !matches!(
                    operation,
                    super::super::super::super::model::AnalysisOperationKind::Call {
                        phase: super::super::super::super::model::AnalysisCallPhase::Completion,
                        ..
                    }
                ) {
                    if awaited.is_none() && self.single_phase_invocation(operation).is_none() {
                        self.admit_inline_invocation(state, expression, captures);
                    }

                    if let Some(observed) = self.observed_call_result(state, expression) {
                        state.pending_results.insert(expression, observed);
                    }

                    self.expression(
                        state,
                        expression,
                        invalidation,
                        assignment,
                        matches!(operation, super::super::super::super::model::AnalysisOperationKind::Bound(_)),
                    );
                }

                state.trust_boundaries.remove(&expression);

                if self
                    .request
                    .trusted_contracts()
                    .and_then(|contracts| contracts.calls.get(&expression.into()))
                    .is_some_and(|contract| !contract.completes)
                    && let Some(entry) = state.admitted_call_mut(expression.into())
                {
                    entry.pending_execution = true;
                }
            }
            AnyBoundNodeId::Pattern(pattern) => self.pattern(state, pattern),
            _ => {}
        }

        if let Some(expression) = awaited {
            self.suspend_awaited_execution(state, expression);
        }
    }

    pub(in crate::analysis::guarantee::flow) fn retain_successor_values(
        &self,
        state: &mut ExecutionState,
        edge: &crate::analysis::model::AnalysisEdge,
    ) {
        let retained = self.values.incoming(edge.target());

        state.expressions.retain(|expression, _| retained.contains(expression));

        // Completed call evidence is consumed during block publication. Only an
        // in-flight invocation or deferred execution needs it in the successor.
        for operation in self
            .graph
            .block(edge.source())
            .expect("edge source exists")
            .operations()
            .iter()
            .filter_map(|id| self.graph.operation(*id))
        {
            let kind = operation.kind();

            if !matches!(
                kind,
                crate::analysis::model::AnalysisOperationKind::Call {
                    phase: crate::analysis::model::AnalysisCallPhase::Input
                        | crate::analysis::model::AnalysisCallPhase::Attempt,
                    ..
                } | crate::analysis::model::AnalysisOperationKind::Suspension { .. }
            ) {
                let occurrence = kind.occurrence();

                if state.entries.get(&occurrence).is_some_and(|entry| !entry.pending_execution)
                    && !matches!(edge.refinement(), Some(
                        crate::analysis::model::AnalysisRefinement::InvocationFailure(failed, _)
                    ) if failed == occurrence)
                {
                    state.entries.remove(&occurrence);
                }
            }
        }

        if let Some(crate::analysis::model::AnalysisRefinement::InvocationFailure(invocation, _)) = edge.refinement() {
            let deferred = invocation.expression().and_then(|expression| {
                let bray_bound_tree::BoundExpression::Await(_) = self.request.view().expression(expression)? else {
                    return None;
                };

                state.admitted_receiver(expression.into()).deferred_value().cloned()
            });

            self.retire_failed_call(state, invocation);

            if let Some(frame) = deferred {
                state.replace_deferred_value(&frame, None);
            }

            if let bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(expression)) = invocation {
                state.pending_results.remove(&expression);
            }
        }

        if let Some(
            crate::analysis::model::AnalysisRefinement::InvocationEntry { invocation, admitted: false }
            | crate::analysis::model::AnalysisRefinement::InvocationBackingFailure(invocation)
            | crate::analysis::model::AnalysisRefinement::CleanupAdmissionFailure(invocation),
        ) = edge.refinement()
        {
            state.entries.remove(&invocation);
        }
    }
}
