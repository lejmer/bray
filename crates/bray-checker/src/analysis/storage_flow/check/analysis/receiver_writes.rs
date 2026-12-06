use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::StorageMutation;

use super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::guarantee::ExecutionState;
use crate::analysis::storage_flow::model::StorageFlowState;
use crate::analysis::storage_flow::memory::{State, Target};

/// The receiver writes of a lifecycle call, bound to the receiver it reached.
pub(super) struct ReceiverWrites {
    input: Arc<bray_bound_tree::StorageCapturedValue>,
    transition: Arc<bray_bound_tree::StorageValueTransition>,
    pub(super) values: BTreeMap<bray_bound_tree::StorageValueDestination, crate::ExecutionCondition>,
}

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    /// Bind the writes that a lifecycle call makes to an exactly reached receiver and its reached parts.
    pub(super) fn bind_receiver_writes(
        &self,
        memory: &State,
        execution: &ExecutionState,
        mutation: StorageMutation,
        call: &crate::analysis::guarantee::LifecycleInvocation<'_>,
        receiver: &Target,
    ) -> Option<ReceiverWrites> {
        if !receiver.is_exact() { return None; }

        let storage = &self.input.lifecycle_storage[&call.lifecycle.call.callable];
        let recipes = self.execution.cleanup_receiver_writes(call, mutation);

        let writes = recipes.into_iter().filter_map(|(subject, value)| {
            let (ty, target) = if subject.projections().is_empty() {
                (call.ty, receiver.clone())
            } else {
                let (ty, path) = storage.subject(subject)?;

                let locations = memory.reference_locations(self.request.semantic_values(), receiver.clone(), path, None)?;

                let [target] = locations.as_slice() else { return None; };

                if !target.is_exact() { return None; }

                (ty, target.clone())
            };

            let destination = bray_bound_tree::StorageValueDestination::Current { target, ty, installed: false };

            Some((destination, self.execution.storage_value_expression(value)))
        });

        let transition = bray_bound_tree::StorageValueTransition::new(None, writes);

        if transition.outcome.bindings.is_empty() { return None; }

        let input = memory.capture_reached_value(receiver)
            .with_observations(self.input.footprint.typed_observations(call.ty));

        let values = self.execution.bind_cleanup_receiver_outputs(execution, call.entry, mutation, &input, &transition);

        Some(ReceiverWrites { input: Arc::new(input), transition: Arc::new(transition), values })
    }

    /// Publish bound receiver writes as current values and record them in the completion.
    pub(super) fn publish_receiver_writes(
        &self,
        state: &mut StorageFlowState,
        execution: &mut ExecutionState,
        mutation: StorageMutation,
        writes: ReceiverWrites,
        completion: &mut bray_bound_tree::StorageCompletion,
    ) {
        completion.record_lifecycle_receiver(writes.input, writes.transition);

        for (destination, value) in writes.values {
            let bray_bound_tree::StorageValueDestination::Current { target, ty, .. } = &destination else {
                unreachable!("cleanup publishes a reached receiver slot");
            };

            let value = self.execution.complete_captured_references(execution, mutation, value);

            if let Some(path) = target.storage_path() {
                state.initialization.initialize(path);
            }

            self.record_current_write(state, target, *ty);
            self.publish_value_graph(state, target.clone(), value.clone(), super::references::ValuePublication::ReceiverWrite);

            if let Some(path) = target.storage_path() {
                self.observe_transferred_value(state, Some(&value), path, *ty);
            }

            let snapshot = Arc::new(state.memory.capture_reached_value(target)
                .with_observations(self.input.footprint.typed_observations(*ty)));

            self.execution.publish_current_value(execution, target, *ty, value.captured_value(snapshot.clone()));
            completion.publish(destination, snapshot);
        }
    }
}
