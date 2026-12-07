use super::super::model::ExecutionFlowDomain;
use std::collections::{BTreeMap, BTreeSet};

use crate::CheckerRequestContext;
use crate::execution_guarantees::ExecutionCondition;

use super::super::super::state::ExecutionState;
use bray_bound_tree::{StorageInvalidation, StorageObservationKind, StoragePath, StorageProjection};

pub(super) struct StoragePreservation<'path> {
    place: Option<crate::ExecutionPlace>,
    path: &'path StoragePath,
    kind: StorageObservationKind,
}

impl StoragePreservation<'_> {
    pub(super) fn mask(&self) -> Option<(&crate::ExecutionPlace, &[StorageProjection], StorageObservationKind)> {
        Some((self.place.as_ref()?, &self.path.projections, self.kind))
    }
}

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(super) fn disjoint_initialized_values(
        &self,
        state: &ExecutionState,
        occurrence: bray_bound_tree::BoundExecutionSite,
        pointee: bray_symbols::TypeId,
    ) -> BTreeSet<ExecutionCondition> {
        let Some(pointer) = state.entries.get(&occurrence).and_then(|entry| {
            crate::ValueName::argument(bray_symbols::SymbolOrdinal::new(0)).value_in(&entry.arguments)
        }) else {
            return BTreeSet::new();
        };

        let predicate = |name| {
            let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new(name)
                .expect("closed memory predicate key must be valid");

            self.request
                .context()
                .available_compiler_known_symbols()
                .provider()
                .declaration_symbol::<bray_symbols::PredicateSymbolId>(&key)
                .map(Into::into)
        };

        let non_overlapping = predicate("NonOverlapping");
        let initialized = predicate("InitializedAs");
        let equalities = state.proofs.equalities(&state.assumptions, None);

        let normalize = |condition: &ExecutionCondition| {
            condition
                .with_equalities(&equalities)
                .pointer_observations(&self.pointer_predicates)
        };

        let pointer = normalize(&pointer).descriptor_identity().clone();

        if pointer.observation_path().is_none() {
            return BTreeSet::new();
        }

        let element_matches = |substitution| {
            let substitution = self.request.semantic_values().generic_substitution_data(substitution);

            matches!(substitution.bindings(), [binding] if binding.argument() == bray_symbols::GenericArgument::Type(pointee))
        };

        let count = |value: &ExecutionCondition| match value.kind() {
            crate::ExecutionConditionKind::Literal(value) => match value.kind() {
                bray_symbols::ConstantValueKind::Integer(value) => value.to_u64(),
                _ => None,
            },
            _ => None,
        };

        // These facts bound exactly one typed slot. Do not preserve opaque predicates:
        // they can observe reachable storage outside a disjoint header's own bytes.
        let mut disjoint = BTreeSet::new();
        let mut preserved = BTreeSet::new();

        for (original, holds) in &state.trusted_assumptions {
            if !holds {
                continue;
            }

            let normalized = normalize(original);

            let crate::ExecutionConditionKind::Trusted(condition) = normalized.kind() else {
                continue;
            };

            let crate::ExecutionConditionKind::Predicate(identity, substitution, arguments) =
                (condition.as_ref()).kind()
            else {
                continue;
            };

            if Some(*identity) != non_overlapping || !element_matches(*substitution) {
                continue;
            }

            let [left, left_count, right, right_count] = arguments.as_ref() else {
                continue;
            };

            // Contents transfers do not change this captured spatial relation. Its
            // original carrier and owner dependencies still expire normally.
            preserved.insert(original.clone());

            if left == right || left.observation_path().is_none() || right.observation_path().is_none() {
                continue;
            }

            if !count(left_count).is_some_and(|count| count >= 1) || !count(right_count).is_some_and(|count| count >= 1)
            {
                continue;
            }

            if left == &pointer {
                disjoint.insert(right.clone());
            }

            if right == &pointer {
                disjoint.insert(left.clone());
            }
        }

        preserved.extend(state.trusted_assumptions.iter().filter_map(|(original, holds)| {
            if !holds {
                return None;
            }

            let normalized = normalize(original);

            let crate::ExecutionConditionKind::Trusted(condition) = normalized.kind() else {
                return None;
            };

            let crate::ExecutionConditionKind::Predicate(identity, substitution, arguments) =
                (condition.as_ref()).kind()
            else {
                return None;
            };

            if !element_matches(*substitution) {
                return None;
            }

            let pointer = match arguments.as_ref() {
                [pointer] if Some(*identity) == initialized => pointer,
                [pointer, extent] if Some(*identity) == self.initialized_range && count(extent) == Some(1) => pointer,
                _ => return None,
            };

            disjoint.contains(pointer).then(|| original.clone())
        }));

        preserved
    }

    pub(super) fn storage_preservations<'path>(
        &self,
        paths: &'path BTreeMap<StoragePath, StorageObservationKind>,
    ) -> Vec<StoragePreservation<'path>> {
        paths
            .iter()
            .map(|(path, kind)| StoragePreservation { place: self.storage_place(path), path, kind: *kind })
            .collect()
    }

    pub(super) fn preserved_storage_values(
        &self,
        state: &ExecutionState,
        values: &[StoragePreservation<'_>],
    ) -> crate::execution_guarantees::ObservationSet {
        let mut observations = crate::execution_guarantees::ObservationSet::default();

        for StoragePreservation { place, path, kind } in values
            .iter()
            .filter(|entry| entry.kind.is_immutable_inline() || entry.kind == StorageObservationKind::Discriminant)
        {
            let value = match place {
                Some(place) => state.current.live_value(place),
                None => Some(self.storage_path_value(state, path)),
            };

            let Some(snapshot) = value else {
                continue;
            };

            if kind.is_immutable_inline() {
                for value in state
                    .owned_values(&snapshot)
                    .filter(|value| *value != ExecutionCondition::unknown())
                {
                    // Existing loans can still observe the unchanged value.
                    observations.insert(value.clone());

                    if !value.is_reference() && value.has_discriminant() {
                        // A complete inline value also retains its tag after an
                        // earlier result wrapper has left the live value tree.
                        observations.insert_classified(value.clone(), StorageObservationKind::Discriminant);
                    }

                    let borrowed = if value.is_reference() {
                        value.predicate_observation()
                    } else {
                        value.borrowed()
                    };

                    observations.insert(borrowed);
                }
            } else {
                observations.insert_classified(snapshot.clone(), *kind);
                observations.insert_classified(snapshot.borrowed(), *kind);
            }
        }

        observations
    }

    pub(super) fn preserve_normal_snapshots(
        &self,
        state: &ExecutionState,
        mutation: bray_bound_tree::StorageMutation,
        snapshots: &BTreeMap<
            (
                bray_bound_tree::StorageSnapshotRoot,
                std::sync::Arc<[bray_bound_tree::StorageProjection]>,
            ),
            bray_bound_tree::StorageObservationKind,
        >,
        observations: &mut crate::execution_guarantees::ObservationSet,
    ) {
        let bray_bound_tree::StorageMutation::Operation(site) = mutation else {
            return;
        };

        let Some(expression) = site.expression() else {
            return;
        };

        let entry = state.entries.get(&site);

        for ((root, projections), kind) in snapshots {
            let value = match root {
                bray_bound_tree::StorageSnapshotRoot::Produced(destination) => {
                    entry.and_then(|entry| entry.outputs.common_value(destination)).cloned()
                }
                bray_bound_tree::StorageSnapshotRoot::PendingResult => state
                    .pending_results
                    .get(&expression)
                    .or_else(|| state.expressions.get(&expression))
                    .cloned(),
                bray_bound_tree::StorageSnapshotRoot::Argument(ordinal) => entry
                    .and_then(|entry| entry.arguments.get(&crate::ValueName::argument(*ordinal)))
                    .cloned(),
                bray_bound_tree::StorageSnapshotRoot::Extracted { producer, term } => {
                    state.admitted_extraction(site, producer.as_ref(), *term).cloned()
                }
            };

            let Some(mut value) = value else {
                continue;
            };

            // The snapshot owns inline contents extracted from the old loan. It
            // does not preserve the source slot or the loan's mutable referents.
            value = value.into_referent();

            for projection in projections.iter().copied() {
                value = value.project(projection);
            }

            if *kind == bray_bound_tree::StorageObservationKind::Initialization {
                self.preserve_initialized_snapshot(
                    entry.map_or(&state.trusted_assumptions, |entry| &entry.trusted_assumptions),
                    value,
                    observations,
                );
            } else if matches!(root, bray_bound_tree::StorageSnapshotRoot::Extracted { .. })
                && projections.is_empty()
                && *kind == bray_bound_tree::StorageObservationKind::Value
            {
                for retained in state.owned_values(&value).filter(|value| !value.is_unknown()) {
                    observations.insert(retained.clone());
                    observations.insert(retained.borrowed());
                }
            } else {
                observations.insert_classified(value.clone(), *kind);
                observations.insert_classified(value.borrowed(), *kind);
            }
        }
    }

    fn preserve_initialized_snapshot(
        &self,
        facts: &crate::execution_guarantees::ExecutionAssumptions,
        value: ExecutionCondition,
        observations: &mut crate::execution_guarantees::ObservationSet,
    ) {
        let predicate = self
            .request
            .available_compiler_known_symbols()
            .provider()
            .declaration_symbol::<bray_symbols::PredicateSymbolId>(
                &bray_compiler_known::CompilerKnownDeclarationKey::try_new("UninitInitialized")
                    .expect("closed protected initialization predicate key is valid"),
            )
            .map(bray_symbols::PredicateDefinitionSymbolId::from);

        let snapshots = crate::execution_guarantees::RetainedSnapshots::from_iter([value]);

        for (condition, holds) in facts {
            let crate::ExecutionConditionKind::Trusted(inner) = condition.kind() else {
                continue;
            };

            let crate::ExecutionConditionKind::Predicate(identity, _, arguments) = inner.kind() else {
                continue;
            };

            // Carry the existing initialization clause, never an opaque predicate
            // on the wrapper or a permission on its consumed source storage.
            if *holds
                && Some(*identity) == predicate
                && let [owner] = arguments.as_ref()
                && snapshots.retains_inline_contents(&owner.clone().into_referent())
            {
                observations.insert(condition.clone());
            }
        }
    }

    pub(super) fn invalidate_all_observations(
        &self,
        state: &mut ExecutionState,
        mutation: bray_bound_tree::StorageMutation,
        invalidation: &StorageInvalidation,
        moved: &crate::execution_guarantees::RetainedSnapshots,
    ) {
        let StorageInvalidation::All {
            stable_descriptors: descriptors,
            stable_values,
            stable_allocation_addresses,
            normal_snapshots,
            ..
        } = invalidation
        else {
            unreachable!("global observation invalidation has an opaque frame");
        };

        let descriptor_paths = descriptors
            .iter()
            .flat_map(|path| self.storage_place(path).into_iter().map(move |place| (place, path.clone())))
            .collect::<BTreeMap<_, _>>();

        let values = self.storage_preservations(stable_values);
        let mut snapshots = self.preserved_storage_values(state, &values);

        for preservation in values.iter().filter(|value| stable_allocation_addresses.contains(value.path)) {
            if let Some(value) = preservation.place.as_ref().and_then(|place| state.current.live_value(place)) {
                snapshots.retain_allocation_address(&value);
            }
        }

        self.preserve_normal_snapshots(state, mutation, normal_snapshots, &mut snapshots);

        let pointees = self.pointee_preservations(state, invalidation, Some(&mut snapshots));

        let mut masks = self.preservation_masks(
            descriptor_paths.iter().map(|(place, path)| (place, path.projections.as_ref())),
            values
                .iter()
                .filter_map(StoragePreservation::mask)
                .chain(pointees.iter().map(|(place, path, kind)| (place, path.as_ref(), *kind))),
        );

        let current = state
            .current
            .root_slots()
            .filter(|(_, _, availability)| {
                super::super::merge::resolve_availability(state, availability)
                    != super::super::super::current::ValueAvailability::Absent
            })
            .map(|(place, value, _)| (place.clone(), value.clone()))
            .collect::<Vec<_>>();

        for (place, source) in current {
            let mut mask = masks.remove(&place).unwrap_or_default();

            mask.prepare_frame(&source);

            let next = mask.frame_prepared(state, &source, &[], Some(&place), mutation, moved);

            if !std::ptr::eq(source.kind(), next.kind()) {
                // Whole-root framing changes contents while the current slot
                // retains its existing availability and observed components.
                *state.current.get_mut(&place).expect("framing a current root retains its slot") = next;
            }
        }

        // Authority follows the actual surviving value tree. A descriptor keeps
        // its own identity, but cannot retain overwritten children by prefix.
        // Evaluated snapshots are not a second source of live ownership.
        let owners = state
            .current
            .live_values()
            .collect::<crate::execution_guarantees::RetainedSnapshots>();

        state.invalidate_cleanup(&snapshots, &owners, mutation.invocation(), |predicate| {
            self.pointer_predicates
                .get(&predicate)
                .copied()
                .filter(|_| self.content_predicates.contains(&predicate))
        });
    }

    pub(super) fn preservation_masks<'a>(
        &self,
        descriptors: impl Iterator<Item = (&'a crate::ExecutionPlace, &'a [bray_bound_tree::StorageProjection])>,
        values: impl Iterator<
            Item = (
                &'a crate::ExecutionPlace,
                &'a [bray_bound_tree::StorageProjection],
                bray_bound_tree::StorageObservationKind,
            ),
        >,
    ) -> BTreeMap<crate::ExecutionPlace, super::super::preservation::ValuePreservation> {
        let mut masks = BTreeMap::<crate::ExecutionPlace, super::super::preservation::ValuePreservation>::new();

        for (place, path, kind) in descriptors
            .map(|(place, path)| (place, path, bray_bound_tree::StorageObservationKind::Identity))
            .chain(values)
        {
            let root = super::super::super::current::root_place(place);
            let mask = masks.entry(root).or_default().at_mut(path);

            mask.record(kind);
        }

        masks
    }
}
