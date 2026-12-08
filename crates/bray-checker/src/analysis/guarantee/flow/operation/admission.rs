use super::super::model::ExecutionFlowDomain;

use bray_bound_tree::{AnyBoundNodeId, BoundExpressionId};

use crate::CheckerRequestContext;
use crate::execution_guarantees::ExecutionCondition;

use super::super::super::state::ExecutionState;

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis) fn observe_move(
        &self,
        state: &mut ExecutionState,
        path: &bray_bound_tree::StoragePath,
        ty: bray_symbols::TypeId,
        observed: &ExecutionCondition,
    ) {
        if let Some(place) = self.storage_place(path) {
            if !matches!(
                self.request.semantic_values().type_data(ty),
                bray_symbols::TypeData::Borrow { .. }
            ) {
                // The checked transition can follow semantic consumption. Its
                // evaluated source still owns the value that actually moved.
                let value = observed.clone().into_referent();

                let input =
                    ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place)));

                // The successful move owns this transition. A current post-state
                // or another slot's snapshot cannot invent original input ownership.
                if value.without_captured_storage() == input && place.is_callable_input() {
                    state.owned_results.insert(
                        value,
                        bray_symbols::DependencyOwnedResult::Transfer(
                            bray_symbols::DependencyOwnedTransfer::new(input, [])
                                .with_preservation(bray_symbols::DependencyValuePreservation::all()),
                        ),
                    );
                }
            }

            state.vacate(place);
        }
    }

    pub(in crate::analysis) fn observe_storage_move(
        &self,
        state: &mut ExecutionState,
        plan: bray_bound_tree::StorageAccessPlan,
        reached: Option<&bray_bound_tree::StorageTarget>,
    ) {
        let Some(path) = reached
            .filter(|target| target.is_exact())
            .and_then(bray_bound_tree::StorageTarget::value_observation_path)
        else {
            return;
        };

        let ty = self
            .storage
            .access(plan.access())
            .expect("checked move retains its source access")
            .reached_type();

        let observed = self.value(state, plan.expression());

        self.observe_move(state, &path, ty, &observed);
    }

    pub(in crate::analysis) fn admit_inline_invocation(
        &self,
        state: &mut ExecutionState,
        expression: BoundExpressionId,
        captures: &[bray_bound_tree::StorageValueCapture],
    ) {
        if self.values.can_repeat(expression.into()) {
            state.retire_evaluation(bray_bound_tree::StorageMutation::Operation(expression.into()));
            self.vacate_expression_slot(state, expression);
        }

        if let Some(entry) = self.call_entry(state, expression.into(), captures) {
            state.entries.insert(expression.into(), entry.into());
        }
    }

    pub(in crate::analysis) fn admit_await_inputs(&self, state: &mut ExecutionState, expression: BoundExpressionId) {
        state.suspend_admitted_witnesses(expression.into());

        self.consume_value_slots(
            state,
            expression.into(),
            bray_bound_tree::StorageValueConsumptionPhase::Admission,
        );
    }

    pub(in crate::analysis) fn admit_call_inputs(
        &self,
        state: &mut ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
    ) -> (Option<ExecutionCondition>, bool) {
        let observed = match invocation {
            bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(expression)) => {
                self.observed_call_result(state, expression)
            }
            _ => None,
        };

        let deferred = state.admitted_call_mut(invocation).is_some_and(|entry| {
            // This invocation's own effects do not revoke its captured entry.
            std::mem::replace(&mut entry.pending_execution, false)
        });

        // Formation moves the owner into an inactive frame. Its witness remains live until execution can start.
        if !deferred {
            state.suspend_admitted_witnesses(invocation);
        }

        self.consume_value_slots(state, invocation, bray_bound_tree::StorageValueConsumptionPhase::Admission);

        (observed, deferred)
    }

    pub(in crate::analysis) fn produce_call_attempt(
        &self,
        state: &mut ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
        admitted: (Option<ExecutionCondition>, bool),
        invalidation: Option<&bray_bound_tree::StorageInvalidation>,
        assignment: Option<(&bray_bound_tree::StorageTarget, bray_symbols::TypeId)>,
    ) {
        let (observed, deferred) = admitted;

        if let bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(expression)) = invocation {
            if let Some(observed) = observed {
                state.pending_results.insert(expression, observed);
            }

            self.expression(state, expression, invalidation, assignment, false);

            if let Some(value) = state.expressions.remove(&expression) {
                state.pending_results.insert(expression, value);
            }

            state.trust_boundaries.remove(&expression);
        } else {
            self.invalidate(state, invocation, invalidation);
        }

        if let Some(entry) = state.admitted_call_mut(invocation) {
            entry.pending_execution = deferred;
        }
    }

    pub(in crate::analysis::guarantee::flow) fn consume_value_slots(
        &self,
        state: &mut ExecutionState,
        occurrence: bray_bound_tree::BoundExecutionSite,
        phase: bray_bound_tree::StorageValueConsumptionPhase,
    ) {
        for path in self.storage.value_retirements(occurrence, phase) {
            let selected =
                crate::ExecutionPlace::select_storage_value(self.storage, path, &state.current, |place, projection| {
                    match projection {
                        bray_bound_tree::StorageProjection::ElementFromEnd(offset) => {
                            let actual = place.value_in(&state.current);

                            let ty = self
                                .observed_types
                                .get(place)
                                .copied()
                                .flatten()
                                .map(|ty| self.request.semantic_values().unborrowed_type(ty))
                                .or_else(|| {
                                    if place.projections.is_empty() {
                                        self.storage.identity_type(path.root)
                                    } else {
                                        None
                                    }
                                })
                                .or_else(|| actual.as_ref().and_then(|value| self.value_types.type_of(value)))
                                .or_else(|| {
                                    actual
                                        .as_ref()
                                        .and_then(|value| self.value_types.type_of(value.owner_identity()))
                                })?;

                            let length = crate::constant::known_array_length(self.request.semantic_values(), ty)?;
                            let index = length.checked_sub(usize::try_from(offset.raw()).ok()?.checked_add(1)?)?;

                            Some(bray_symbols::SymbolOrdinal::new(u32::try_from(index).ok()?))
                        }
                        bray_bound_tree::StorageProjection::Element(expression) => {
                            let mut actual = self.value(state, expression);

                            loop {
                                match actual.kind() {
                                    crate::ExecutionConditionKind::Observation {
                                        contents,
                                        kind:
                                            crate::execution_guarantees::ExecutionObservationKind::Owned
                                            | crate::execution_guarantees::ExecutionObservationKind::Scalar,
                                        ..
                                    } => actual = contents.as_ref().clone(),
                                    crate::ExecutionConditionKind::Literal(value) => {
                                        let bray_symbols::ConstantValueKind::Integer(value) = value.kind() else {
                                            return None;
                                        };

                                        let index = crate::constant::integer_to_usize(value)?;

                                        return Some(bray_symbols::SymbolOrdinal::new(u32::try_from(index).ok()?));
                                    }
                                    _ => return None,
                                }
                            }
                        }
                        _ => None,
                    }
                })
                .expect("checked evaluated-value consumption retains its produced root identity");

            match selected {
                crate::execution_guarantees::ExecutionStorageSelection::Inline(place) => state.current.retire(&place),
                crate::execution_guarantees::ExecutionStorageSelection::Reached => {}
                crate::execution_guarantees::ExecutionStorageSelection::UnresolvedInline(place) => {
                    // No particular child is established as live after an unnamed
                    // inline selection. Keep its terminal tree, but stop using
                    // the containing evaluated view as a complete owner.
                    state.current.retire(&place);
                }
            }
        }
    }

    pub(super) fn vacate_expression_slot(&self, state: &mut ExecutionState, expression: BoundExpressionId) {
        if let Some(identity) = self.storage.value_slot(expression) {
            let place = crate::ExecutionPlace::storage_identity(self.storage, identity)
                .expect("planned expression value slot has an execution place");

            state.vacate(place);
        }
    }
}
