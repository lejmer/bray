use crate::analysis::storage_flow::memory::Effect;

use bray_bound_tree::{
    StorageInvalidation, StorageObservationKind, StoragePath, StorageRelationship, StorageSnapshotRoot,
};

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::Target;

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn preserve_returned_observations(
        &self,
        occurrence: bray_bound_tree::BoundExecutionSite,
        execution: &crate::analysis::guarantee::ExecutionState,
        memory: &crate::analysis::storage_flow::memory::State,
        effects: Option<&[Effect]>,
        invalidation: &mut StorageInvalidation,
    ) {
        let (producer, entry, storage) =
            if let Some((_, source, producer)) = self.execution.direct_await_body(execution, occurrence) {
                let Some((storage, _)) = self.execution.frame_storage_outcomes(source, producer) else {
                    return;
                };

                (Some(source), producer.entry.as_ref(), storage)
            } else if let Some(entry) = execution.admitted_call(occurrence)
                && let Some(contracts) = self.dependencies.calls().get(&occurrence)
            {
                (None, entry, contracts.storage())
            } else {
                return;
            };

        let snapshots = match invalidation {
            StorageInvalidation::All { normal_snapshots, .. }
            | StorageInvalidation::Observed { normal_snapshots, .. } => normal_snapshots,
            StorageInvalidation::Unchanged => return,
        };

        let layouts = entry.outputs.reachable_rows().map(|row| &row.ownership);
        let transfers = bray_symbols::DependencyOwnedResult::common_transfers(layouts, &[]);

        for transfer in transfers {
            let route = storage.returned_value(&transfer);

            if route.is_borrowed() {
                continue;
            }

            let (root, prefix, value) = if let Some(value) = entry.extracted_values.get(&transfer.input()) {
                (
                    StorageSnapshotRoot::Extracted {
                        producer: producer.cloned(),
                        term: transfer.input(),
                    },
                    &[][..],
                    value.clone(),
                )
            } else {
                if producer.is_some() {
                    continue;
                }

                let Some(ordinal) = occurrence
                    .expression()
                    .and_then(|expression| self.execution.semantics.selections().expression(expression))
                    .and_then(|selection| selection.invocation_input_ordinal(occurrence, route.input_root()))
                else {
                    continue;
                };

                let Some(argument) = entry.arguments.get(&crate::ValueName::argument(ordinal)) else {
                    continue;
                };

                let prefix = route.input_path().projections();

                let value = prefix
                    .iter()
                    .copied()
                    .fold(argument.clone().into_referent(), crate::ExecutionCondition::project);

                (StorageSnapshotRoot::Argument(ordinal), prefix, value)
            };

            if matches!(root, StorageSnapshotRoot::Extracted { .. })
                && transfer.preservation().preserves_value()
                && transfer.preservation().children().is_empty()
                && value
                    .inline_captured_storage()
                    .is_some_and(|capture| retained_capture(memory, capture, effects))
            {
                snapshots.insert((root, [].into()), StorageObservationKind::Value);
                continue;
            }

            let preservation = crate::storage::owned_storage_preservation(transfer.preservation());

            for (path, kind) in value.captured_observations() {
                if !kind.is_immutable_inline() && kind != StorageObservationKind::Discriminant {
                    continue;
                }

                if path.iter().all(|projection| projection.names_component())
                    && preservation.subtree(&path).preserves_value()
                {
                    let selected = prefix.iter().copied().chain(path).collect();

                    snapshots.entry((root.clone(), selected)).or_insert(kind);
                }
            }
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn preserve_consumed_input_observations(
        &self,
        invocation: bray_bound_tree::BoundExecutionSite,
        entry: Option<&crate::ExecutionCallEvidence>,
        invalidation: &mut StorageInvalidation,
    ) {
        use bray_bound_tree::{StorageSnapshotRoot, StorageValueConsumptionPhase};

        let Some(entry) = entry else {
            return;
        };

        let Some(expression) = invocation.expression() else {
            return;
        };

        let (stable, snapshots) = match invalidation {
            StorageInvalidation::All { stable_values, normal_snapshots, .. }
            | StorageInvalidation::Observed { stable_values, normal_snapshots, .. } => {
                (stable_values, normal_snapshots)
            }
            StorageInvalidation::Unchanged => return,
        };

        for &ordinal in entry.owned_inputs.iter() {
            let staged = self
                .storage
                .invocation_input(expression, ordinal)
                .and_then(|access| self.storage.logical_path(access));

            let captured = entry
                .argument_storage(ordinal)
                .and_then(bray_bound_tree::StorageCapturedValue::storage_coordinate);

            let Some(source) = staged.into_iter().chain(captured).find(|source| {
                self.storage
                    .value_consumptions(invocation, StorageValueConsumptionPhase::Admission)
                    .any(|path| path == *source)
            }) else {
                continue;
            };

            for (path, kind) in stable.range(source.clone()..).take_while(|(path, _)| source.contains(path)) {
                if source.contains_storage(path)
                    && (kind.is_immutable_inline() || *kind == bray_bound_tree::StorageObservationKind::Discriminant)
                {
                    snapshots
                        .entry((
                            StorageSnapshotRoot::Argument(ordinal),
                            path.projections[source.projections.len()..].into(),
                        ))
                        .or_insert(*kind);
                }
            }
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn preserve_store_values(
        &self,
        memory: &crate::analysis::storage_flow::memory::State,
        invalidation: &mut StorageInvalidation,
        tags: bool,
        contents: bool,
    ) {
        let (stable_descriptors, stable_values) = match invalidation {
            StorageInvalidation::All { stable_descriptors, stable_values, .. }
            | StorageInvalidation::Observed { stable_descriptors, stable_values, .. } => {
                (stable_descriptors, stable_values)
            }
            StorageInvalidation::Unchanged => return,
        };

        let exposed = memory.raw_exposed_regions();

        if tags {
            // Tag-free stores run no replacement cleanup. Inexact aliasing
            // cannot turn one into a variant replacement.
            for descriptor in self
                .input
                .footprint
                .discriminants
                .iter()
                .filter(|(root, _)| {
                    let target = self
                        .storage
                        .root_access(**root)
                        .and_then(|access| {
                            self.input
                                .reference_target(self.request.semantic_values(), memory, self.storage, access)
                        })
                        .unwrap_or_else(|| Target::storage(StoragePath::root(**root)));

                    !exposed
                        .iter()
                        .any(|raw| memory.target_relationship(raw, &target) != StorageRelationship::Disjoint)
                })
                .flat_map(|(_, paths)| paths)
            {
                bray_bound_tree::StorageObservationKind::Discriminant.record_preservation(
                    descriptor.clone(),
                    stable_descriptors,
                    stable_values,
                );
            }
        }

        if contents {
            // Plain assignments and typed data stores cannot transfer empty
            // ownership markers, even when their destination has inexact aliases.
            stable_values.extend(
                self.input
                    .footprint
                    .empty_markers
                    .keys()
                    .map(|path| (path.clone(), bray_bound_tree::StorageObservationKind::Value)),
            );
        }
    }
}

fn retained_capture(
    memory: &crate::analysis::storage_flow::memory::State,
    capture: &bray_bound_tree::StorageCapturedValue,
    effects: Option<&[Effect]>,
) -> bool {
    let Some(effects) = effects else {
        return false;
    };

    if effects
        .iter()
        .any(|effect| effect.is_ambient() || effect.is_atomic() || effect.may_reach_all_inputs())
    {
        return false;
    }

    let Some(regions) = capture.complete_carried_regions() else {
        return false;
    };

    let (reached, unknown) = memory.transitive_regions(regions, |region, slot| region.contains_storage(slot));

    !unknown
        && effects.iter().filter_map(Effect::mutation).all(|(changed, _)| {
            reached
                .iter()
                .all(|region| memory.target_relationship(region, changed) == StorageRelationship::Disjoint)
        })
}
