use super::super::model::ExecutionFlowDomain;

use bray_bound_tree::{AnyBoundNodeId, BoundExpressionId};

use crate::CheckerRequestContext;
use crate::analysis::model::AnalysisOperationKind;
use crate::execution_guarantees::ExecutionCondition;

use super::super::super::state::ExecutionState;

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis) fn complete_operation(
        &self,
        state: &mut ExecutionState,
        operation: super::super::super::super::model::AnalysisOperationKind,
        observations: Option<&bray_bound_tree::StorageCompletion>,
        write_target: Option<&bray_bound_tree::StorageTarget>,
    ) {
        if operation.value_consumption_phase() != Some(bray_bound_tree::StorageValueConsumptionPhase::Completion)
            || matches!(operation, AnalysisOperationKind::AssignmentInstall(_))
        {
            return;
        }

        let empty = bray_bound_tree::StorageCompletion::default();

        self.complete_value(state, operation, observations.unwrap_or(&empty), write_target);

        if let Some(completion) = observations {
            self.replay_captured_publications(state, operation.occurrence(), completion);
        }

        // The destination has published the actual object before its evaluated
        // source handle ends. Frozen operand snapshots remain readable as data.
        self.consume_value_slots(
            state,
            operation.occurrence(),
            bray_bound_tree::StorageValueConsumptionPhase::Completion,
        );
    }

    fn complete_value(
        &self,
        state: &mut ExecutionState,
        operation: super::super::super::super::model::AnalysisOperationKind,
        observations: &bray_bound_tree::StorageCompletion,
        write_target: Option<&bray_bound_tree::StorageTarget>,
    ) {
        let input = matches!(operation.occurrence(), bray_bound_tree::BoundExecutionSite::CallInput { .. });

        let materialized_inline = input && self.complete_input(state, operation.occurrence());

        let Some(expression) = operation.occurrence().expression() else {
            return;
        };

        if self
            .checked_body
            .map(bray_bound_tree::CheckedBodySemantics::storage_flow)
            .and_then(|flow| flow.memory_operation_status(expression))
            .is_some_and(|status| status != bray_bound_tree::MemoryOperationStatus::Valid)
        {
            return;
        }

        let completed_expression = match operation {
            super::super::super::super::model::AnalysisOperationKind::Call {
                invocation: bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(expression)),
                phase: super::super::super::super::model::AnalysisCallPhase::Completion,
            } => {
                if let Some(value) = state.pending_results.remove(&expression) {
                    if let Some(private) = self.private_operator_result(expression) {
                        state.assign(private, value);
                    } else {
                        self.publish_expression(state, expression, value);
                    }
                }

                Some(expression)
            }
            super::super::super::super::model::AnalysisOperationKind::Bound(AnyBoundNodeId::Expression(expression))
            | super::super::super::super::model::AnalysisOperationKind::Result {
                expression,
                phase: super::super::super::super::model::AnalysisResultPhase::Completion,
            } => Some(expression),
            _ => None,
        };

        // Mutation refreshes only current contents. The completion retains entry
        // layers and returned origins for consumers that can interpret them.
        self.refresh_storage_observations(state, observations.references());

        if let Some(expression) = completed_expression
            && let Some(identity) = self.storage.temporary(expression)
            && observations.references().keys().any(|path| path.root == identity)
            && let Some(place) = crate::ExecutionPlace::storage_identity(self.storage, identity)
            && state.current.availability(&place) != super::super::super::current::ValueAvailability::Absent
            && let Some(value) = place.value_in(&state.current)
        {
            // Capture this completion's actual reference update once. A moved
            // result keeps its evaluated snapshot after its storage becomes absent.
            state.expressions.insert(expression, value);
        }

        if let Some(expression) = completed_expression {
            self.publish_slice_extent(state, expression);
        }

        if input {
            if materialized_inline {
                return;
            }

            let invocation = operation.occurrence();

            let place = self.input_place(invocation).expect("completed input retains its place");

            let result = self.invocation_value(state, invocation);

            let result = self.complete_trusted_call(
                state,
                (invocation, invocation),
                None,
                self.invocation_result_place(invocation).as_ref(),
                result,
                observations,
            );

            state.assign(place, result);

            return;
        }

        if matches!(
            operation,
            super::super::super::super::model::AnalysisOperationKind::Result { .. }
        ) {
            return;
        }

        if matches!(
            operation.occurrence(),
            bray_bound_tree::BoundExecutionSite::Iterate(_)
                | bray_bound_tree::BoundExecutionSite::Next(_)
                | bray_bound_tree::BoundExecutionSite::ScopedEnter(_)
                | bray_bound_tree::BoundExecutionSite::ScopedExit(_)
        ) {
            self.complete_implicit_invocation(state, operation.occurrence(), observations);

            return;
        }

        if let Some(private) = self.private_operator_result(expression) {
            self.complete_call(state, expression, observations);

            let value = state
                .expressions
                .remove(&expression)
                .unwrap_or_else(ExecutionCondition::unknown);

            state.assign(private, value);

            return;
        }

        if !self.complete_deferred(state, expression, observations) {
            self.complete_call(state, expression, observations);

            let value = self.capture_deferred(state, expression.into(), self.value(state, expression));

            self.publish_expression(state, expression, value);
        }

        self.remember_deferred_value(state, expression);
        self.activate_task(state, expression);

        if let Some(target) = write_target {
            self.complete_memory_write(state, expression, target);
        }

        let value = self.value(state, expression);

        self.publish_expression(state, expression, value);
    }

    /// Current storage and the immutable evaluated snapshot have distinct
    /// lifetimes while sharing the same actually produced symbolic object.
    pub(in crate::analysis::guarantee) fn publish_expression(
        &self,
        state: &mut ExecutionState,
        expression: BoundExpressionId,
        value: ExecutionCondition,
    ) {
        if let Some(identity) = self.storage.value_slot(expression) {
            let place = crate::ExecutionPlace::storage_identity(self.storage, identity)
                .expect("planned expression value slot has an execution place");

            state.assign(place, value.clone());
        }

        self.assume_produced_variant(state, expression, &value);
        state.expressions.insert(expression, value);
    }

    pub(super) fn publish_result(&self, state: &mut ExecutionState, expression: BoundExpressionId) {
        let pending = state.pending_results.remove(&expression);

        let value = self
            .storage
            .value_slot(expression)
            .and_then(|identity| crate::ExecutionPlace::storage_identity(self.storage, identity))
            .and_then(|place| state.current.live_value(&place))
            .or(pending)
            .unwrap_or_else(|| self.value(state, expression));

        self.publish_expression(state, expression, value);
    }
}
