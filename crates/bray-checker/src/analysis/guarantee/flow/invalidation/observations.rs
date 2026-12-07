use super::super::model::ExecutionFlowDomain;
use super::super::pointee::record_pointee_changes;
use super::survival::StoragePreservation;
use std::collections::{BTreeMap, BTreeSet};

use crate::CheckerRequestContext;
use crate::execution_guarantees::ExecutionCondition;

use super::super::super::state::ExecutionState;
use bray_bound_tree::{StorageInvalidation, StoragePath, StorageProjection};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis::guarantee::flow) fn invalidate(
        &self,
        state: &mut ExecutionState,
        occurrence: bray_bound_tree::BoundExecutionSite,
        invalidation: Option<&StorageInvalidation>,
    ) {
        let Some(invalidation) = invalidation else {
            return;
        };

        self.invalidate_observations(state, bray_bound_tree::StorageMutation::Operation(occurrence), invalidation);
    }

    pub(in crate::analysis) fn invalidate_observations(
        &self,
        state: &mut ExecutionState,
        mutation: bray_bound_tree::StorageMutation,
        invalidation: &StorageInvalidation,
    ) {
        use bray_bound_tree::StorageObservationTransition;

        let transition = invalidation.observation_transition();
        let unchanged = transition == StorageObservationTransition::Unchanged;

        record_admitted_storage_change(state, mutation, unchanged);

        if unchanged {
            return;
        }

        let transfers = transition == StorageObservationTransition::Transfer;
        let content_only = transition.changes_contents_only();

        if self.repeats_mutation(mutation) {
            state.retire_evaluation(mutation);
        }

        let admitted = mutation.invocation();
        let moved = self.extracted_input_snapshots(state, mutation);
        let extraction = admitted.map(|site| (site, &moved));

        if matches!(invalidation, StorageInvalidation::All { .. }) {
            self.invalidate_all_observations(state, mutation, invalidation, &moved);

            return;
        }

        let values = match invalidation {
            StorageInvalidation::Observed { stable_values, .. } => self.storage_preservations(stable_values),
            _ => Vec::new(),
        };

        let collect_snapshots = |state: &ExecutionState| {
            let mut observations = self.preserved_storage_values(state, &values);

            if let Some(snapshots) = invalidation.normal_snapshots() {
                self.preserve_normal_snapshots(state, mutation, snapshots, &mut observations);
            }

            let pointees = self.pointee_preservations(state, invalidation, Some(&mut observations));

            observations.preserve_copied_data(state.current.live_scalar_data().cloned());

            (observations, pointees)
        };

        // The proof only needs observation snapshots when something reached
        // an existing observation. Framing the current slots uses the checked mask.
        let mut snapshots = None;

        if !transfers && let StorageInvalidation::Observed { referents, .. } = invalidation {
            let (observed, address_slots) = self.observed_referent_values(state, referents);

            if !observed.is_empty() {
                let unstable = BTreeSet::new();

                let preserved = match (transition, admitted) {
                    (StorageObservationTransition::CellContents(ty), Some(invocation)) => {
                        self.disjoint_initialized_values(state, invocation, ty)
                    }
                    _ => BTreeSet::new(),
                };

                let (stable_values, _) = snapshots.get_or_insert_with(|| collect_snapshots(state));

                state.invalidate_referents(
                    &observed,
                    &address_slots,
                    if content_only {
                        &self.content_predicates
                    } else {
                        &unstable
                    },
                    &preserved,
                    stable_values,
                    extraction,
                );
            }
        }

        let StorageInvalidation::Observed {
            accesses,
            referents,
            stable_descriptors,
            affected_pointees,
            ..
        } = invalidation
        else {
            unreachable!("finite proof invalidation retains its checked observation frame");
        };

        // Storage flow distinguishes the descriptor slot from its reached elements.
        // Keep only descriptor identity. A fresh payload snapshot prevents opaque calls
        // and predicates from equating the old contents with the new contents.
        let descriptor_paths = stable_descriptors
            .iter()
            .filter_map(|path| {
                let place = self.storage_place(path)?;

                Some((place, path.projections.clone()))
            })
            .collect::<BTreeMap<_, _>>();

        let (mut changed_places, mut invalidated_values) =
            self.changed_observation_places(state, accesses, referents, &descriptor_paths, transfers);

        record_pointee_changes(state, affected_pointees.as_ref(), &mut changed_places);

        let mut scalar_places = BTreeSet::new();

        invalidated_values.extend(
            changed_places
                .keys()
                .filter(|place| !transfers || place.is_pointee())
                .filter(|place| !descriptor_paths.contains_key(*place))
                .filter_map(|place| {
                    let value = value_for_invalidation(state, place)?;

                    if self
                        .observed_types
                        .get(place)
                        .copied()
                        .flatten()
                        .map(|ty| self.request.semantic_values().unborrowed_type(ty))
                        .and_then(|ty| crate::representation::type_representation(self.request, ty))
                        .is_some_and(crate::representation::is_scalar_value)
                    {
                        // A write retires this slot's borrowed observation, not
                        // the immutable value also held by another scalar copy.
                        scalar_places.insert(place.clone());

                        return None;
                    }

                    Some(value)
                }),
        );

        if !scalar_places.is_empty() || !invalidated_values.is_empty() {
            let no_predicates = BTreeSet::new();

            let (stable_values, _) = snapshots.get_or_insert_with(|| collect_snapshots(state));

            state.invalidate_contents(
                &scalar_places,
                invalidated_values,
                if content_only {
                    &self.content_predicates
                } else {
                    &no_predicates
                },
                stable_values,
                extraction,
            );
        }

        let pointees =
            snapshots.map_or_else(|| self.pointee_preservations(state, invalidation, None), |(_, paths)| paths);

        let changed_roots = changed_places.keys().map(|place| &place.root).collect::<BTreeSet<_>>();

        let masks = self.preservation_masks(
            descriptor_paths
                .iter()
                .filter(|(place, _)| changed_roots.contains(&place.root))
                .map(|(place, path)| (place, path.as_ref())),
            values
                .iter()
                .filter_map(StoragePreservation::mask)
                .chain(pointees.iter().map(|(place, path, kind)| (place, path.as_ref(), *kind)))
                .filter(|(place, _, _)| changed_roots.contains(&place.root)),
        );

        Self::frame_changed_observations(state, (mutation, &moved), transfers, changed_places, masks);

        if !transfers && let StorageInvalidation::Observed { snapshots, .. } = invalidation {
            self.refresh_storage_observations(state, snapshots);
        }
    }

    /// The current values of the observed referents. An address referent also observes its descriptor, and both
    /// identities are returned as address slots.
    fn observed_referent_values<'path>(
        &self,
        state: &ExecutionState,
        referents: impl IntoIterator<Item = &'path StoragePath>,
    ) -> (Vec<ExecutionCondition>, BTreeSet<ExecutionCondition>) {
        let mut observed = Vec::new();
        let mut address_slots = BTreeSet::new();

        for path in referents {
            let Some(value) = self.storage_place(path).and_then(|place| place.value_in(&state.current)) else {
                continue;
            };

            let ty = self.storage_path_type(path);

            if ty.is_some_and(|ty| {
                crate::representation::reference_kind(self.request, ty)
                    == Some(bray_symbols::DependencyReferenceKind::Address)
            }) {
                address_slots.insert(value.owner_identity().clone());

                let pointer = value.descriptor_identity().clone();

                address_slots.insert(pointer.clone());
                observed.push(pointer);
            }

            observed.push(value);
        }

        (observed, address_slots)
    }

    /// Projects the accessed and static referent paths to the observable places that a mutation
    /// changes. A write that is not a transfer also invalidates each borrow it reaches outside a
    /// stable descriptor.
    fn changed_observation_places<'path>(
        &self,
        state: &ExecutionState,
        accesses: &'path BTreeMap<bray_bound_tree::StorageAccessId, Vec<StoragePath>>,
        referents: &'path BTreeSet<StoragePath>,
        descriptor_paths: &BTreeMap<crate::ExecutionPlace, std::sync::Arc<[StorageProjection]>>,
        transfers: bool,
    ) -> (
        BTreeMap<crate::ExecutionPlace, &'path [StorageProjection]>,
        Vec<ExecutionCondition>,
    ) {
        let static_referents = referents.iter().filter(|path| {
            matches!(
                self.storage.identity(path.root),
                Some(bray_bound_tree::StorageIdentity::Static(_))
            )
        });

        let logical_paths = accesses.values().flatten().chain(static_referents).collect::<BTreeSet<_>>();
        let mut changed_places = BTreeMap::new();
        let mut invalidated_values = Vec::new();

        for path in logical_paths {
            let Some(root) = crate::ExecutionPlace::storage_identity(self.storage, path.root) else {
                continue;
            };

            let (place, observed) = root.project_observation(&path.projections);

            // Borrow invalidation uses the reached path. Value framing uses
            // precisely the observable prefix that selected the current place.
            if !transfers
                && !descriptor_paths.contains_key(&place)
                && let Some(value) = crate::execution_guarantees::storage_borrow_identity(
                    self.request.semantic_values(),
                    self.request.available_compiler_known_symbols(),
                    self.storage,
                    &state.current,
                    path,
                )
            {
                invalidated_values.push(value.borrowed());
            }

            changed_places.insert(place, observed);
        }

        (changed_places, invalidated_values)
    }

    fn extracted_input_snapshots(
        &self,
        state: &ExecutionState,
        mutation: bray_bound_tree::StorageMutation,
    ) -> crate::execution_guarantees::RetainedSnapshots {
        // A move retires its source even when none of the old observations survive.
        let frame = match mutation {
            bray_bound_tree::StorageMutation::Operation(site) => self
                .direct_await_body(state, site)
                .map(|(_, _, producer)| producer.entry.as_ref()),
            _ => None,
        };

        let mut moved = state.extracted_input_snapshots(mutation, frame);

        if let bray_bound_tree::StorageMutation::Operation(site) = mutation
            && let Some(entry) = state.admitted_call(site)
            && let Some(payload) = self.protected_extraction_payload(site, entry)
        {
            moved.insert(payload);
        }

        moved
    }

    fn frame_changed_observations(
        state: &mut ExecutionState,
        (mutation, moved): (
            bray_bound_tree::StorageMutation,
            &crate::execution_guarantees::RetainedSnapshots,
        ),
        transfers: bool,
        changed_places: BTreeMap<crate::ExecutionPlace, &[StorageProjection]>,
        mut masks: BTreeMap<crate::ExecutionPlace, super::super::preservation::ValuePreservation>,
    ) {
        let mut updates = BTreeMap::new();

        for (place, path) in changed_places {
            if !can_invalidate(state, &place) {
                continue;
            }

            let root = super::super::super::current::root_place(&place);

            let (source, updated, mask, covered_path) = match updates.entry(root) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let root = entry.key();

                    let Some(source) = state.current.get(root).cloned() else {
                        continue;
                    };

                    let mut mask = masks.remove(root).unwrap_or_default();

                    mask.prepare_frame(&source);

                    entry.insert((source.clone(), source, mask, None))
                }
            };

            // The map visits enclosing paths before their descendants. The
            // enclosing update already frames that storage with its checked mask.
            if covered_path.is_some_and(|covered| path.starts_with(covered)) {
                continue;
            }

            let next = if transfers && !place.is_pointee() {
                ExecutionCondition::unknown()
            } else {
                mask.frame_prepared(state, source, path, Some(&place), mutation, moved)
            };

            *updated = updated.with_component(path, next);
            *covered_path = Some(path);
        }

        state
            .current
            .install_rewritten_values(updates.into_iter().filter_map(|(place, (source, value, ..))| {
                (!std::ptr::eq(source.kind(), value.kind())).then_some((place, value))
            }));
    }

    fn repeats_mutation(&self, mutation: bray_bound_tree::StorageMutation) -> bool {
        use bray_bound_tree::StorageMutation;

        match mutation {
            StorageMutation::Operation(_) => false,
            StorageMutation::Cleanup(action)
            | StorageMutation::CleanupOutcome { action, .. }
            | StorageMutation::CleanupFailure { action, .. } => {
                self.values.can_repeat(action.occurrence) || self.disposal.repeats_action(action)
            }
            _ => self.values.can_repeat(mutation.occurrence()),
        }
    }

    pub(in crate::analysis) fn refresh_storage_observations(
        &self,
        state: &mut ExecutionState,
        observations: &BTreeMap<bray_bound_tree::StoragePath, bray_bound_tree::StorageObservedTarget>,
    ) {
        // Read all targets before assigning aliases, so map order cannot change the result.
        let aliases = observations
            .iter()
            .filter_map(|(path, observation)| {
                let target = &observation.target;

                if target.value_observation_path().as_ref() == Some(path) {
                    return None;
                }

                let place = self.storage_place(path);
                let value = self.current_target_value(state, target, observation.pointee)?;

                let value = if observation.pointee.is_some() {
                    let previous = self.storage_path_value(state, path);

                    if previous.is_reference() {
                        previous.with_referent(value)
                    } else {
                        value.borrowed()
                    }
                } else {
                    value
                };

                Some((path, place, value))
            })
            .collect::<Vec<_>>();

        for (path, place, value) in aliases {
            if let Some(place) = place {
                state.observe(place, value);
            } else if let Some(bray_bound_tree::StorageIdentity::Temporary(expression)) =
                self.storage.identity(path.root)
            {
                // Refresh the retained result in its current publication phase.
                // A dead temporary is not recreated from its source identity.
                let Some(previous) = state
                    .expressions
                    .get_mut(&expression)
                    .or_else(|| state.pending_results.get_mut(&expression))
                else {
                    continue;
                };

                let value = if path.projections.is_empty() {
                    value
                } else {
                    if !path.projections.iter().all(|projection| projection.names_component()) {
                        continue;
                    }

                    previous.with_component(&path.projections, value)
                };

                *previous = value;
            }
        }
    }
}

/// Definite absence retains terminal data, not another object that an effect can update.
fn value_for_invalidation(state: &ExecutionState, place: &crate::ExecutionPlace) -> Option<ExecutionCondition> {
    if can_invalidate(state, place) {
        place.value_in(&state.current)
    } else {
        None
    }
}

fn can_invalidate(state: &ExecutionState, place: &crate::ExecutionPlace) -> bool {
    super::super::merge::resolved_availability(state, place) != super::super::super::current::ValueAvailability::Absent
}

/// Records on the admitted call entry whether its operation left storage unchanged.
fn record_admitted_storage_change(
    state: &mut ExecutionState,
    mutation: bray_bound_tree::StorageMutation,
    unchanged: bool,
) {
    if matches!(
        mutation,
        bray_bound_tree::StorageMutation::Operation(_) | bray_bound_tree::StorageMutation::TaskObservation { .. }
    ) && let Some(site) = mutation.invocation()
        && state
            .admitted_call(site)
            .is_some_and(|entry| entry.storage_unchanged != unchanged)
    {
        state
            .admitted_call_mut(site)
            .expect("the reached transition retains its call entry")
            .storage_unchanged = unchanged;
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::preservation::ValuePreservation;
    use super::{ExecutionFlowDomain, ExecutionState, record_pointee_changes, value_for_invalidation};
    use crate::analysis::guarantee::current::{CurrentValue, ValueAvailability};
    use crate::{ExecutionCondition, ExecutionPlace};
    use bray_bound_tree::{
        BoundUnitId, BoundUnitKind, StorageIdentity, StorageMutation, StorageOrigin, StoragePath, StoragePlanBuilder,
        StoragePointeeChange, StorageProjection, StorageTarget,
    };
    use bray_symbols::{
        DependencyOwnedResult as Layout, DependencyOwnedTransfer as Transfer,
        DependencyValuePreservation as Preservation, SymbolOrdinal,
    };

    #[test]
    fn a_reached_component_change_keeps_its_sibling_and_frames_other_typed_views() {
        let unit = BoundUnitId::new(0);

        let (_, expressions) = crate::test_support::integer_expression_unit(unit, 3);

        let mut storage = StoragePlanBuilder::new(unit, BoundUnitKind::CallableBody);

        let reference = storage
            .push_identity(StorageIdentity::Temporary(expressions[2]))
            .expect("test producer belongs to its storage unit");

        let storage = storage.finish();

        let target = StorageTarget {
            previous: false,
            origin: StorageOrigin::Returned {
                reference: StoragePath::root(reference),
                projections: [].into(),
                staged: false,
            },
        };

        let element = crate::test_support::semantic_values()
            .intern_type(bray_symbols::TypeData::ExactInteger {
                bits: std::num::NonZeroU16::new(32).expect("nonzero integer width"),
                signed: false,
            })
            .expect("integer type");

        let pair = crate::test_support::tuple_type([crate::test_support::array_type(element, 2), element]);

        let place = |ty| ExecutionPlace::pointee(&storage, &target, ty);

        let component = |ordinal| StorageProjection::TupleElement(SymbolOrdinal::new(ordinal));
        let view = place(pair);
        let left = view.clone().project(&[component(0)]).expect("left field");
        let right = view.clone().project(&[component(1)]).expect("right field");
        let origin = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[0]));
        let index = StorageProjection::ElementFromStart(SymbolOrdinal::new(0));
        let last = StorageProjection::ElementFromEnd(SymbolOrdinal::new(0));
        let member = left.clone().project(&[index]).expect("array member");
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[2]));
        let owned = ExecutionCondition::owned_value(owner.clone(), ExecutionCondition::unknown());
        let before = origin.with_component(&[component(0), index], owned);
        let effect = StorageMutation::Operation(expressions[1].into());

        assert_eq!(before.clone().project(component(0)).project(index).owner_identity(), &owner);

        for paths in [
            vec![vec![component(0)]],
            vec![vec![component(0)], vec![component(0), index]],
            vec![vec![component(0), last]],
        ] {
            let mut state = ExecutionState::default();

            state.current.insert(view.clone(), before.clone());
            state.current.insert(place(element), before.clone());

            let affected = [(
                target.clone(),
                StoragePointeeChange::Components {
                    ty: pair,
                    paths: paths.into_iter().map(std::sync::Arc::from).collect(),
                },
            )]
            .into();

            let mut changed = std::collections::BTreeMap::new();

            record_pointee_changes(&state, Some(&affected), &mut changed);

            ExecutionFlowDomain::<crate::test_support::TestCheckerContext>::frame_changed_observations(
                &mut state,
                (effect, &Default::default()),
                false,
                changed,
                Default::default(),
            );

            assert_ne!(left.value_in(&state.current), Some(before.clone().project(component(0))));
            assert_eq!(right.value_in(&state.current), Some(before.clone().project(component(1))));
            assert_ne!(place(element).value_in(&state.current), Some(before.clone()));

            assert_ne!(
                member.value_in(&state.current).map(|value| value.owner_identity().clone()),
                Some(owner.clone())
            );
        }
    }

    #[test]
    fn absent_sources_cannot_overwrite_live_return_ownership_during_invalidation() {
        let (_, expressions) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 2);

        let place = |ordinal| ExecutionPlace::slot(ordinal);
        let left = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place(3))));
        let right = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place(4))));
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[0]));
        let current = ExecutionCondition::owned_value(owner.clone(), ExecutionCondition::unknown());

        let unknown =
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place(5))));

        let guard = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place(6))));
        let transfer = |input| Layout::Transfer(Transfer::new(input, []).with_preservation(Preservation::all()));
        let mutation = StorageMutation::Operation(expressions[1].into());
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));

        for absent in [
            ValueAvailability::Absent,
            ValueAvailability::Guarded(guard.clone()),
        ] {
            let mut state = ExecutionState::default();

            guard.clone().assume(false, &mut state.assumptions);
            state.assign(place(0), current.clone());

            state
                .current
                .write(place(1), CurrentValue { value: owner.clone(), availability: absent });

            state.current.write(
                place(2),
                CurrentValue {
                    value: unknown.clone(),
                    availability: ValueAvailability::Unknown,
                },
            );

            let child = place(2).project(&[field]).expect("tuple child");

            state.current.retire(&child);
            state.owned_results.insert(current.clone(), transfer(right.clone()));
            state.owned_results.insert(owner.clone(), transfer(left.clone()));
            state.owned_results.insert(unknown.clone(), transfer(unknown.clone()));

            assert!(
                value_for_invalidation(&state, &place(2)).is_some(),
                "unknown storage remains a possible mutation target"
            );

            assert!(
                value_for_invalidation(&state, &child).is_none(),
                "an absent child does not suppress its remaining root"
            );

            let values = state
                .current
                .iter()
                .filter_map(|(place, _)| value_for_invalidation(&state, place).map(|value| (place.clone(), value)))
                .collect::<Vec<_>>();

            for (place, value) in values {
                let moved = state.extracted_input_snapshots(mutation, None);
                let next = ValuePreservation::default().frame(&mut state, &value, &[], Some(&place), mutation, &moved);

                state.observe(place, next);
            }

            let result = place(0).value_in(&state.current).expect("live return");
            let layout = state.owned_result(&result);
            let actual = layout.guaranteed_transfers().into_iter().collect::<Vec<_>>();

            assert_eq!(actual.len(), 1);

            assert_eq!(
                actual[0].input(),
                right,
                "the terminal source cannot replace the live return's input"
            );

            assert_eq!(
                place(1).value_in(&state.current),
                Some(owner.clone()),
                "terminal data remains readable and unchanged"
            );

            assert_ne!(
                place(2).value_in(&state.current),
                Some(unknown.clone()),
                "unknown availability cannot freeze contents"
            );
        }
    }
}
