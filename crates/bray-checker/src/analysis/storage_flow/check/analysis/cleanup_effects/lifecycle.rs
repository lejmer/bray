use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::{StorageAccessId, StorageInvalidation, StorageMutation, StoragePath};
use bray_symbols::DependencySubjectRoot;

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::guarantee::ExecutionState;
use crate::analysis::model::AnalysisOperationKind;
use crate::analysis::storage_flow::memory::{Effect, State, Target};
use crate::analysis::storage_flow::model::StorageFlowState;

/// The receiver writes of a lifecycle call, bound to the receiver it reached.
pub(super) struct ReceiverWrites {
    input: Arc<bray_bound_tree::StorageCapturedValue>,
    transition: Arc<bray_bound_tree::StorageValueTransition>,
    pub(super) values: BTreeMap<bray_bound_tree::StorageValueDestination, crate::ExecutionCondition>,
}

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn cleanup_receiver(
        &self,
        memory: &State,
        access: StorageAccessId,
        route: Option<&bray_bound_tree::StorageReferencePath>,
        replacement: Option<(bray_bound_tree::BoundExpressionId, StorageAccessId)>,
    ) -> Option<Target> {
        let route = route?;

        let reached = if let Some((assignment, _)) = replacement.filter(|&(_, destination)| destination == access) {
            self.assignment_destination(memory, assignment, access)?
                .address
                .single_location()?
                .clone()
        } else {
            self.input
                .reference_target(self.request.semantic_values(), memory, self.storage, access)?
        };

        let locations = memory.reference_locations(self.request.semantic_values(), reached, route, None)?;

        let [receiver] = locations.as_slice() else {
            return None;
        };

        Some(receiver.clone())
    }

    /// Stage the reference outputs of a completing lifecycle call into the state, and return the reference
    /// outputs of the call's outcome.
    pub(super) fn stage_lifecycle_outputs(
        &self,
        state: &mut StorageFlowState,
        operation: AnalysisOperationKind,
        call: &crate::analysis::guarantee::LifecycleInvocation<'_>,
        receiver: Option<&Target>,
        failure: Option<(bray_symbols::DependencyFailureKind, Option<usize>)>,
        normal: Option<usize>,
    ) -> Vec<bray_bound_tree::BoundCallReference> {
        let failure_rows = failure
            .map(|(kind, row)| call.failure_outcomes(kind, row).collect::<Vec<_>>())
            .unwrap_or_default();

        let storage = &self.input.lifecycle_storage[&call.lifecycle.call.callable];

        let mut references = if failure.is_none() {
            storage.reference_outputs(call.normal_outcomes(normal))
        } else {
            storage.failure_reference_outputs(failure_rows.iter().copied())
        };

        if !call.completes {
            return references;
        }

        let output = super::super::references::InvocationOutputs::Lifecycle { storage, receiver, path: call.path };

        if failure.is_some() {
            let failure_stored = bray_symbols::CapturedFailureOutcome::stored_dependencies(
                failure_rows.iter().copied(),
                bray_symbols::DependencySubject::contains,
            );

            self.stage_failure_outputs(state, operation.occurrence(), output, &mut references, &failure_stored, true);
        } else {
            self.stage_invocation_outputs(
                state,
                operation.occurrence(),
                output,
                &mut references,
                call.normal_outcomes(normal),
                None,
            );
        }

        references
    }

    pub(super) fn cleanup_observations(
        &self,
        state: &StorageFlowState,
        receiver: Option<&Target>,
        call: &crate::analysis::guarantee::LifecycleInvocation<'_>,
        references: &[bray_bound_tree::BoundCallReference],
        effects: &[Effect],
        invalidation: &mut StorageInvalidation,
    ) -> bray_bound_tree::StorageCompletion {
        let memory = &state.memory;
        let mut observations = std::collections::BTreeMap::new();

        let (Some(path), Some(receiver)) = (call.path, receiver) else {
            return bray_bound_tree::StorageCompletion::default();
        };

        let storage = &self.input.lifecycle_storage[&call.lifecycle.call.callable];

        for reference in references {
            let relation = reference.relation();

            if !relation.is_exact()
                || relation.kind() != bray_symbols::DependencyReferenceKind::Borrow
                || relation.dereferences() != 0
                || !relation.target_projections().is_empty()
                || relation.exit().subject_root() != DependencySubjectRoot::Receiver
                || (!call.completes && relation.entry() != Some(relation.exit()))
            {
                continue;
            }

            let Some((ty, prepared)) = storage.subject(relation.exit()) else {
                continue;
            };

            let pointee = crate::representation::borrow_target_type(self.request.semantic_values(), ty)
                .expect("a checked borrow relation binds a borrow type");

            let Some(locations) =
                memory.reference_locations(self.request.semantic_values(), receiver.clone(), prepared, None)
            else {
                continue;
            };

            let observed = StoragePath {
                root: path.root,
                projections: path.projections.iter().chain(prepared.projections()).copied().collect(),
            };

            for location in locations {
                self.reference_observation(
                    memory,
                    effects,
                    invalidation,
                    call.access,
                    (observed.clone(), pointee),
                    &crate::analysis::storage_flow::memory::Source::Value(location),
                    call.completes && relation.entry() != Some(relation.exit()),
                );
            }
        }

        // A normal destructor can establish facts about a borrowed field even
        // when it consumes that field instead of forwarding it into another value.
        if call.completes {
            for (subject, ty, prepared) in storage.subjects() {
                if subject.subject_root() != DependencySubjectRoot::Receiver {
                    continue;
                }

                let Some(pointee) = crate::representation::borrow_target_type(self.request.semantic_values(), ty)
                else {
                    continue;
                };

                let Some(locations) =
                    memory.reference_locations(self.request.semantic_values(), receiver.clone(), prepared, None)
                else {
                    continue;
                };

                let [location] = locations.as_slice() else {
                    continue;
                };

                let Some(targets) = memory.value_targets(location) else {
                    continue;
                };

                let Some(target) = memory.unique_effect_origin(&targets) else {
                    continue;
                };

                observations.insert(
                    StoragePath {
                        root: path.root,
                        projections: path.projections.iter().chain(prepared.projections()).copied().collect(),
                    },
                    bray_bound_tree::StorageObservedTarget::borrowed(target, pointee),
                );
            }

            if let Some(root) = receiver.storage_path() {
                self.complete_reference_footprint(state, root, &mut observations);
            }
        }

        bray_bound_tree::StorageCompletion::new(observations)
    }

    /// Bind the writes that a lifecycle call makes to an exactly reached receiver and its reached parts.
    pub(super) fn bind_receiver_writes(
        &self,
        memory: &State,
        execution: &ExecutionState,
        mutation: StorageMutation,
        call: &crate::analysis::guarantee::LifecycleInvocation<'_>,
        receiver: &Target,
    ) -> Option<ReceiverWrites> {
        if !receiver.is_exact() {
            return None;
        }

        let storage = &self.input.lifecycle_storage[&call.lifecycle.call.callable];
        let recipes = self.execution.cleanup_receiver_writes(call, mutation);

        let writes = recipes.into_iter().filter_map(|(subject, value)| {
            let (ty, target) = if subject.projections().is_empty() {
                (call.ty, receiver.clone())
            } else {
                let (ty, path) = storage.subject(subject)?;

                let locations =
                    memory.reference_locations(self.request.semantic_values(), receiver.clone(), path, None)?;

                let [target] = locations.as_slice() else {
                    return None;
                };

                if !target.is_exact() {
                    return None;
                }

                (ty, target.clone())
            };

            let destination = bray_bound_tree::StorageValueDestination::Current { target, ty, installed: false };

            Some((destination, self.execution.storage_value_expression(value)))
        });

        let transition = bray_bound_tree::StorageValueTransition::new(None, writes);

        if transition.outcome.bindings.is_empty() {
            return None;
        }

        let input = memory
            .capture_reached_value(receiver)
            .with_observations(self.input.footprint.typed_observations(call.ty));

        let values = self
            .execution
            .bind_cleanup_receiver_outputs(execution, call.entry, mutation, &input, &transition);

        Some(ReceiverWrites {
            input: Arc::new(input),
            transition: Arc::new(transition),
            values,
        })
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

            self.publish_value_graph(
                state,
                target.clone(),
                value.clone(),
                super::super::references::ValuePublication::ReceiverWrite,
            );

            if let Some(path) = target.storage_path() {
                self.observe_transferred_value(state, Some(&value), path, *ty);
            }

            let snapshot = Arc::new(
                state
                    .memory
                    .capture_reached_value(target)
                    .with_observations(self.input.footprint.typed_observations(*ty)),
            );

            self.execution
                .publish_current_value(execution, target, *ty, value.captured_value(snapshot.clone()));

            completion.publish(destination, snapshot);
        }
    }
}
