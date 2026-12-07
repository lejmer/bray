use super::super::model::ExecutionFlowDomain;

use bray_bound_tree::{BoundAssignmentOperator, BoundControlTransferKind, BoundExpression, BoundExpressionId};

use crate::CheckerRequestContext;
use crate::execution_guarantees::ExecutionCondition;

use super::super::super::state::ExecutionState;

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(super) fn expression(
        &self,
        state: &mut ExecutionState,
        expression: BoundExpressionId,
        invalidation: Option<&bray_bound_tree::StorageInvalidation>,
        assignment_target: Option<(&bray_bound_tree::StorageTarget, bray_symbols::TypeId)>,
        completes: bool,
    ) {
        state.expressions.remove(&expression);

        let machine_value = self.machine_operation_value(state, expression);

        let assignment = matches!(self.request.view().expression(expression), Some(BoundExpression::Assignment(_)));

        let value = state
            .pending_results
            .remove(&expression)
            .or_else(|| (!assignment || !completes).then(|| machine_value.clone()).flatten())
            .unwrap_or_else(|| {
                if assignment && !completes {
                    ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression))
                } else {
                    self.produce_value(state, expression)
                }
            });

        let value = self
            .storage
            .node_plans(expression.into())
            .filter(|plan| {
                self.storage.access_plan_role(*plan) == bray_bound_tree::StorageAccessPlanRole::SourceMaterialization
            })
            .filter(|plan| plan.expression() == expression)
            .filter(|plan| self.storage.effective_purpose(*plan) == bray_bound_tree::StorageAccessPurpose::Copy)
            .fold(value, |value, plan| {
                self.copied_access_value(
                    ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression)),
                    value,
                    plan,
                )
            });

        let frame = self
            .started_future(state, expression)
            .and_then(|source| source.deferred_value().cloned());

        let value = match frame {
            Some(frame) => value.with_deferred_value(frame),
            None => value,
        };

        state.expressions.insert(expression, value);

        let node = self.request.view().expression(expression);

        let assignment_value = if let Some(BoundExpression::Assignment(assignment)) = node
            && let [_, source] = assignment.operands()
            && let Some((destination, destination_ty)) = assignment_target
        {
            let value = if assignment.operator() == BoundAssignmentOperator::Assign {
                let types = self.semantics.types();

                self.operand_value(state, *source).coerce(
                    self.request.semantic_values(),
                    types
                        .expression(*source)
                        .expect("assignment source retains its checked type")
                        .ty(),
                    destination_ty,
                )
            } else {
                // A compound assignment only gets here when its operands have no matching operator.
                ExecutionCondition::unknown()
            };

            Some((destination, destination_ty, value))
        } else {
            None
        };

        self.invalidate(state, expression.into(), invalidation);

        if let Some((target, ty, value)) = assignment_value {
            self.publish_current_value(state, target, ty, value);
        }

        match node {
            Some(BoundExpression::ControlTransfer(transfer)) if transfer.kind() == BoundControlTransferKind::Return => {
                let value = transfer
                    .operand()
                    .map(|operand| {
                        self.operand_value(state, operand).coerce(
                            self.request.semantic_values(),
                            self.semantics
                                .types()
                                .expression(operand)
                                .expect("return operand retains its checked type")
                                .ty(),
                            self.semantics
                                .types()
                                .callable_result_type()
                                .expect("return retains its callable result type"),
                        )
                    })
                    .unwrap_or_else(ExecutionCondition::unknown);

                self.publish_return(state, value);
            }
            Some(BoundExpression::ControlTransfer(transfer))
                if matches!(
                    transfer.kind(),
                    BoundControlTransferKind::Yield | BoundControlTransferKind::Break
                ) =>
            {
                if let Some(generator) = self.graph.generator_yield(expression) {
                    if let Some(owner) = self.storage.value_slot(generator)
                        && let Some(place) = crate::ExecutionPlace::storage_identity(self.storage, owner)
                        && state.current.availability(&place) == super::super::super::current::ValueAvailability::Absent
                    {
                        // An initialized prefix owns cleanup before the whole array exists.
                        state.current.write(
                            place,
                            super::super::super::current::CurrentValue {
                                value: ExecutionCondition::unknown(),
                                availability: super::super::super::current::ValueAvailability::Unknown,
                            },
                        );
                    }
                } else if let Some(target) = self.yield_targets.get(&expression) {
                    let destination = self.storage.scoped_result_payload(expression);

                    let destination_type = destination.and_then(|access| self.storage.access(access)).map_or_else(
                        || {
                            self.semantics
                                .types()
                                .expression(*target)
                                .expect("transfer target retains its checked type")
                                .ty()
                        },
                        bray_bound_tree::StorageAccess::reached_type,
                    );

                    let value = transfer
                        .operand()
                        .map(|operand| {
                            self.operand_value(state, operand).coerce(
                                self.request.semantic_values(),
                                self.semantics
                                    .types()
                                    .expression(operand)
                                    .expect("transfer operand retains its checked type")
                                    .ty(),
                                destination_type,
                            )
                        })
                        .unwrap_or_else(ExecutionCondition::unknown);

                    let value = if let Some(
                        [projection @ bray_bound_tree::StorageProjection::ActiveUnionPayloadField { .. }],
                    ) = destination.and_then(|access| self.storage.resolved_projections(access))
                    {
                        Self::tagged_region_payload(
                            ExecutionCondition::new(crate::ExecutionConditionKind::Expression(*target)),
                            *projection,
                            value,
                        )
                    } else {
                        value
                    };

                    self.produce_region_result(state, *target, value);
                }
            }
            _ => {}
        }

        if completes {
            let value = self.value(state, expression);

            self.publish_expression(state, expression, value);
        }
    }

    pub(super) fn pattern(&self, state: &mut ExecutionState, pattern: bray_bound_tree::BoundPatternId) {
        for (binding, expression, access) in
            crate::storage::pattern_binding_sources(self.request.view(), self.storage, pattern)
        {
            let mut value = self.storage_value(state, expression, access);

            let place = crate::ExecutionPlace::binding(self.storage, binding)
                .expect("checked pattern binding has an execution place");

            for plan in self.storage.node_plans(pattern.into()).filter(|plan| plan.access() == access) {
                value = self.copied_access_value(
                    ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place))),
                    value,
                    plan,
                );
            }

            if let Some(bray_bound_tree::StorageBinding::Identity(identity)) = self.storage.binding(binding) {
                value = value.coerce(
                    self.request.semantic_values(),
                    self.storage
                        .access(access)
                        .expect("pattern retains its source storage")
                        .reached_type(),
                    self.storage.identity_type(identity).expect("binding retains its checked type"),
                );
            }

            // Named and discarded owners retain the same committed value and cleanup evidence.

            state.assign(place, value);
        }
    }
}
