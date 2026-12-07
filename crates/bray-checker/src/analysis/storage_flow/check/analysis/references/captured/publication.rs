use bray_bound_tree::{
    AnalysisOperationId, BoundExecutionSite, StorageOutcomeRows, StorageValueBoundary, StorageValueDestination,
};

use super::super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::model::StorageFlowState;

#[derive(Clone, Copy)]
pub(in crate::analysis::storage_flow::check::analysis) enum ValuePublication {
    Replacement,
    StagedResult,
    ReceiverWrite,
}

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn record_current_write(
        &self,
        state: &mut StorageFlowState,
        target: &bray_bound_tree::StorageTarget,
        ty: bray_symbols::TypeId,
    ) {
        if !target.is_exact() {
            return;
        }

        let bray_bound_tree::StorageOrigin::Entry {
            reference,
            layer: 1,
            kind: bray_symbols::DependencyReferenceKind::Borrow,
            projections,
        } = &target.origin
        else {
            return;
        };

        let Some(root) = self.formal_root(reference.root) else {
            return;
        };

        let path = reference
            .projections
            .iter()
            .chain(projections.iter())
            .copied()
            .collect::<Vec<_>>();

        let Some(path) = crate::storage::dependency_projections(self.request, &path) else {
            return;
        };

        state.record_written_input(
            bray_symbols::DependencySubject::new(root, path),
            bray_bound_tree::StorageObservedTarget::borrowed(target.clone(), ty),
        );
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn preserve_captured_observations(
        &self,
        execution: &crate::analysis::guarantee::ExecutionState,
        invocation: BoundExecutionSite,
        invalidation: &mut bray_bound_tree::StorageInvalidation,
    ) {
        let snapshots = match invalidation {
            bray_bound_tree::StorageInvalidation::All { normal_snapshots, .. }
            | bray_bound_tree::StorageInvalidation::Observed { normal_snapshots, .. } => normal_snapshots,
            bray_bound_tree::StorageInvalidation::Unchanged => {
                unreachable!("captured outputs retain resolved observations")
            }
        };

        let Some(outputs) = execution.admitted_call(invocation).map(|entry| &entry.outputs) else {
            return;
        };

        for destination in outputs.destinations() {
            let Some(value) = outputs.common_value(destination) else {
                continue;
            };

            for (path, kind) in value.captured_observations() {
                if kind.is_immutable_inline() || kind == bray_bound_tree::StorageObservationKind::Discriminant {
                    snapshots.insert(
                        (bray_bound_tree::StorageSnapshotRoot::Produced(destination.clone()), path.into()),
                        kind,
                    );
                }
            }
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn publish_captured_outputs(
        &self,
        state: &mut StorageFlowState,
        invocation: BoundExecutionSite,
        completion: &mut bray_bound_tree::StorageCompletion,
    ) {
        let Some(execution) = state.execution.as_ref() else {
            return;
        };

        // Completed values and admitted outputs share immutable handles. The plan owns destinations.
        let Some(outputs) = execution.admitted_call(invocation).map(|entry| &entry.outputs) else {
            return;
        };

        let regions = outputs
            .possible_region_values()
            .map(|(target, value)| (target.clone(), value.clone()))
            .collect::<std::collections::BTreeSet<_>>();

        let outputs = outputs
            .destinations()
            .filter_map(|destination| {
                self.execution
                    .captured_output(execution, invocation, destination)
                    .map(|value| (destination.clone(), value))
            })
            .collect::<Vec<_>>();

        for (destination, value) in outputs {
            let target = match &destination {
                StorageValueDestination::Region { .. } => {
                    unreachable!("a possible region has no current value")
                }
                StorageValueDestination::Result => {
                    let Some(path) = self.invocation_result(invocation) else {
                        continue;
                    };

                    bray_bound_tree::StorageTarget::storage(path)
                }
                StorageValueDestination::Current { target, ty, .. } => {
                    self.record_current_write(state, target, *ty);

                    target.clone()
                }
            };

            let produced = match destination {
                StorageValueDestination::Result => state.memory.capture_produced_reference(&target),
                StorageValueDestination::Current { installed: true, .. } => {
                    Some(state.memory.capture_reached_value(&target))
                }
                _ => None,
            };

            let mut snapshot = produced.unwrap_or_else(|| {
                // Install the actual component captures before reading the new
                // destination. The preceding contents do not describe this value.
                let publication = if destination == StorageValueDestination::Result {
                    ValuePublication::StagedResult
                } else {
                    ValuePublication::Replacement
                };

                self.publish_value_graph(state, target.clone(), value.clone(), publication);

                state.memory.capture_reached_value(&target)
            });

            if destination == StorageValueDestination::Result {
                snapshot = snapshot.with_observations(
                    self.value_observations(
                        target
                            .storage_path()
                            .expect("a result publication has its planned storage coordinate"),
                    ),
                );
            }

            // Publication and replay share the produced snapshot. Both apply physical retirements
            // at the end of this same operation, including those raised by installing its payload.
            let snapshot = std::sync::Arc::new(snapshot);
            let value = value.captured_value(snapshot.clone());

            self.execution.publish_captured_output(
                state
                    .execution
                    .as_mut()
                    .expect("publication retains its paired execution state"),
                invocation,
                &destination,
                value,
            );

            completion.publish(destination, snapshot);
        }

        for (region, value) in regions {
            if let Some(bounds) = value.inline_captured_storage() {
                state.memory.include_captured_bounds(&region, bounds);
            } else {
                state.memory.lose_captured_information(&region);
            }
        }
    }

    pub(super) fn value_observations<'a>(
        &'a self,
        coordinate: &'a bray_bound_tree::StoragePath,
    ) -> impl Iterator<
        Item = (
            &'a [bray_bound_tree::StorageProjection],
            bray_bound_tree::StorageObservationKind,
        ),
    > + 'a {
        self.input
            .footprint
            .observations(coordinate)
            .chain(
                self.input
                    .footprint
                    .references_below(coordinate)
                    .map(|(path, ty)| (path, bray_bound_tree::StorageObservationKind::Reference(ty))),
            )
            .map(move |(path, kind)| (&path.projections[coordinate.projections.len()..], kind))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn publish_value_graph(
        &self,
        state: &mut StorageFlowState,
        target: bray_bound_tree::StorageTarget,
        value: crate::ExecutionCondition,
        publication: ValuePublication,
    ) {
        use crate::ExecutionConditionKind as K;
        use bray_bound_tree::StorageProjection;
        use bray_symbols::CapturedValueOperation as Op;

        let mut pending = vec![(target, value, false, publication)];

        while let Some((target, value, mut covered, publication)) = pending.pop() {
            if !covered && let Some(storage) = value.inline_captured_storage() {
                match publication {
                    ValuePublication::StagedResult | ValuePublication::ReceiverWrite if target.is_exact() => {
                        state.memory.complete_value_capture(
                            &target,
                            storage,
                            matches!(publication, ValuePublication::StagedResult),
                        );
                    }
                    _ => state.memory.publish_captured_value(&target, storage),
                }

                covered = true;
            }

            if value.is_reference() {
                continue;
            }

            for projection in value.component_projections() {
                let child = value.clone().project(projection);

                if projection == StorageProjection::OwnedTarget {
                    let K::StorageValue(Op::OwningStorage(pointer), contents) = child.computed_value().kind() else {
                        continue;
                    };

                    if !covered && !matches!(publication, ValuePublication::StagedResult) {
                        continue;
                    }

                    let owner = crate::analysis::storage_flow::memory::MutationTarget::location(target.clone());

                    let Some(regions) = state.memory.owned_mutation_targets(&owner, *pointer) else {
                        continue;
                    };

                    let exact =
                        matches!(regions.as_slice(), [region] if region.address.as_ref() == Some(region.footprint()));

                    for region in regions {
                        let elements = region.footprint().project(&[StorageProjection::AnyElement]);
                        let mut values = Vec::new();
                        let mut prefix = &contents[0];

                        loop {
                            if let Some(captured) = prefix.inline_captured_storage() {
                                if prefix.prefix_starts_empty() && exact {
                                    state.memory.clear_value(&elements);
                                }

                                state.memory.include_captured_bounds(&elements, captured);
                                break;
                            }

                            // A portable outcome can introduce new elements. Bind their actual
                            // operands only as far back as the first reached prefix snapshot.
                            match prefix.computed_value().kind() {
                                K::StorageValue(Op::Append, operands) => {
                                    values.push(operands[1].clone());
                                    prefix = &operands[0];
                                }
                                K::StorageValue(Op::EmptyPrefix, _) => {
                                    if exact {
                                        state.memory.clear_value(&elements);
                                    }

                                    break;
                                }
                                _ => {
                                    state.memory.lose_captured_information(&elements);
                                    break;
                                }
                            }
                        }

                        pending.extend(
                            values
                                .into_iter()
                                .map(|value| (elements.clone(), value, false, ValuePublication::Replacement)),
                        );
                    }
                } else {
                    pending.push((target.project(&[projection]), child, covered, publication));
                }
            }
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn record_capture_retirements(
        &mut self,
        execution: &mut crate::analysis::guarantee::ExecutionState,
        mutation: bray_bound_tree::StorageMutation,
        boundary: StorageValueBoundary,
        retirements: Vec<(bray_bound_tree::StorageTarget, bray_bound_tree::StorageValueRetirement)>,
    ) {
        if retirements.is_empty() {
            return;
        }

        execution.retire_captured_storage(&retirements);

        self.publish_retirements(mutation, boundary, retirements);
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn publish_retirements(
        &mut self,
        mutation: bray_bound_tree::StorageMutation,
        boundary: StorageValueBoundary,
        values: impl IntoIterator<Item = (bray_bound_tree::StorageTarget, bray_bound_tree::StorageValueRetirement)>,
    ) {
        let mut values = values.into_iter().peekable();

        if self.publish && values.peek().is_some() {
            self.capture_retirements.entry((mutation, boundary)).or_default().extend(values);
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn publish_capture_retirements(
        &mut self,
        state: &mut StorageFlowState,
        (operation, rows): (AnalysisOperationId, Option<&StorageOutcomeRows>),
        boundary: StorageValueBoundary,
    ) {
        let retirements = state.memory.take_retirements();

        if retirements.is_empty() {
            return;
        }

        let execution = state
            .execution
            .as_mut()
            .expect("storage retirement retains its paired execution state");

        execution.retire_captured_storage(&retirements);

        self.publish_operation_retirements((operation, rows), boundary, retirements);
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn publish_operation_retirements(
        &mut self,
        (operation, rows): (AnalysisOperationId, Option<&StorageOutcomeRows>),
        boundary: StorageValueBoundary,
        retirements: Vec<(bray_bound_tree::StorageTarget, bray_bound_tree::StorageValueRetirement)>,
    ) {
        if self.publish && !retirements.is_empty() {
            self.operation_retirements
                .entry(((operation, boundary), rows.cloned().unwrap_or_default()))
                .or_default()
                .extend(retirements);
        }
    }
}
