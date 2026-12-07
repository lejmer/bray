use std::collections::BTreeMap;

use bray_bound_tree::{
    StorageInvalidation, StorageObservationKind, StoragePath, StorageProjection, StorageRelationship,
};

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Source, Target};

/// Surviving observations of exact typed pointees.
type StablePointees = BTreeMap<
    (Target, bray_symbols::TypeId),
    std::collections::BTreeSet<(std::sync::Arc<[StorageProjection]>, StorageObservationKind)>,
>;

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    /// Frames the referents of loans that stayed active through the whole effect interval.
    pub(in crate::analysis::storage_flow::check::analysis) fn preserve_active_borrows(
        &self,
        loans: &std::collections::BTreeSet<bray_bound_tree::BorrowCapabilityId>,
        memory: &crate::analysis::storage_flow::memory::State,
        survives: &impl Fn(&Target, bray_bound_tree::StorageObservationKind, bray_symbols::TypeId, bool) -> bool,
        invalidation: &mut StorageInvalidation,
    ) {
        let mut references = Vec::new();

        let (stable_descriptors, stable_values, stable_pointees) = match invalidation {
            StorageInvalidation::All {
                stable_descriptors, stable_values, stable_pointees, ..
            }
            | StorageInvalidation::Observed {
                stable_descriptors, stable_values, stable_pointees, ..
            } => (stable_descriptors, stable_values, stable_pointees),
            StorageInvalidation::Unchanged => return,
        };

        let exposed = memory.raw_exposed_regions();

        for borrow in loans {
            let capability = self.storage.borrow_capability(*borrow).expect("active borrow retains its plan");

            let referent = memory.borrow_observation(*borrow);

            let ty = self
                .storage
                .access(capability.access())
                .expect("active borrow retains its checked access")
                .reached_type();

            let ty = self.request.semantic_values().unborrowed_type(ty);

            // Resolve the loan once. Historical or unknown backing cannot frame
            // a current owner, and one possible target cannot protect its siblings.
            let source = Source::Borrow(*borrow);

            let Some(targets) = source
                .regions(memory)
                .filter(|targets| !targets.is_empty() && targets.iter().all(|target| !target.previous))
            else {
                continue;
            };

            let exact_targets = source.targets(memory).filter(|targets| targets.len() == 1).unwrap_or_default();

            let exposed_referent = targets.iter().any(|target| {
                exposed
                    .iter()
                    .any(|raw| memory.target_relationship(raw, target) != StorageRelationship::Disjoint)
            });

            for path in self
                .storage
                .logical_path(capability.access())
                .into_iter()
                .chain(referent.as_ref())
            {
                if capability.kind() == bray_symbols::BorrowKind::Mutable {
                    self.preserve_mutable_borrow(
                        memory,
                        path,
                        &targets,
                        &exact_targets,
                        exposed_referent,
                        ty,
                        survives,
                        (stable_descriptors, stable_values, stable_pointees),
                    );

                    continue;
                }

                let discriminants = self.input.footprint.discriminants.get(&path.root);
                let mut observed = false;

                if !exposed_referent {
                    for (value, observation) in self
                        .input
                        .opaque_values
                        .range(path.clone()..)
                        .take_while(|(value, _)| path.contains(value))
                    {
                        if targets.iter().all(|target| {
                            survives(
                                &target.project(&value.projections[path.projections.len()..]),
                                bray_bound_tree::StorageObservationKind::Mutable,
                                ty,
                                true,
                            )
                        }) {
                            observation.record_preservation(value.clone(), stable_descriptors, stable_values);

                            observation.record_pointee_preservation(
                                &exact_targets,
                                ty,
                                &value.projections[path.projections.len()..],
                                stable_pointees,
                            );

                            observed = true;
                        }
                    }
                }

                for (value, observation) in self.input.footprint.observations(path) {
                    // Pointer descriptors belong to the shared owner, separately
                    // from the mutable storage they reach.
                    if observation == bray_bound_tree::StorageObservationKind::Address {
                        if targets.iter().all(|target| {
                            survives(
                                &target.project(&value.projections[path.projections.len()..]),
                                observation,
                                ty,
                                true,
                            )
                        }) {
                            observation.record_preservation(value.clone(), stable_descriptors, stable_values);

                            observation.record_pointee_preservation(
                                &exact_targets,
                                ty,
                                &value.projections[path.projections.len()..],
                                stable_pointees,
                            );

                            references.extend(targets.iter().map(|target| {
                                (value.clone(), target.project(&value.projections[path.projections.len()..]))
                            }));

                            observed = true;
                        }

                        continue;
                    }

                    let survives = targets.iter().all(|target| {
                        survives(
                            &target.project(&value.projections[path.projections.len()..]),
                            observation,
                            ty,
                            true,
                        )
                    });

                    // The shared loan keeps the referent unchanged. Only mutable
                    // observations can change through an exposed alias: protected
                    // storage, and state the loan doesn't cover, such as a pointee
                    // behind a raw pointer field.
                    if survives
                        && (!exposed_referent || observation != bray_bound_tree::StorageObservationKind::Mutable)
                    {
                        observation.record_preservation(value.clone(), stable_descriptors, stable_values);

                        observation.record_pointee_preservation(
                            &exact_targets,
                            ty,
                            &value.projections[path.projections.len()..],
                            stable_pointees,
                        );

                        observed = true;
                    }
                }

                if !observed && discriminants.is_none() {
                    continue;
                }

                // The logical access can be an invocation input. Its exact physical
                // referent still retains the complete owner for this shared loan.
                stable_descriptors.insert(path.clone());

                for descriptor in discriminants
                    .into_iter()
                    .flatten()
                    .filter(|descriptor| path.contains(descriptor))
                {
                    if targets.iter().all(|target| {
                        !target.previous
                            && survives(
                                &target.project(&descriptor.projections[path.projections.len()..]),
                                bray_bound_tree::StorageObservationKind::Discriminant,
                                ty,
                                true,
                            )
                    }) {
                        bray_bound_tree::StorageObservationKind::Discriminant.record_preservation(
                            descriptor.clone(),
                            stable_descriptors,
                            stable_values,
                        );

                        bray_bound_tree::StorageObservationKind::Discriminant.record_pointee_preservation(
                            &exact_targets,
                            ty,
                            &descriptor.projections[path.projections.len()..],
                            stable_pointees,
                        );
                    }
                }
            }
        }

        for (logical, physical) in references {
            invalidation.preserve_reference_slot(logical, physical);
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "mutable loan preservation uses one reached referent and three publication indexes"
    )]
    fn preserve_mutable_borrow(
        &self,
        memory: &crate::analysis::storage_flow::memory::State,
        path: &StoragePath,
        targets: &[Target],
        exact_targets: &[Target],
        exposed_referent: bool,
        ty: bray_symbols::TypeId,
        survives: &impl Fn(&Target, StorageObservationKind, bray_symbols::TypeId, bool) -> bool,
        (stable_descriptors, stable_values, stable_pointees): (
            &mut std::collections::BTreeSet<StoragePath>,
            &mut BTreeMap<StoragePath, StorageObservationKind>,
            &mut StablePointees,
        ),
    ) {
        for (value, observation) in self.input.footprint.observations(path) {
            if observation.is_ordinary_inline()
                && targets.iter().all(|target| {
                    survives(
                        &target.project(&value.projections[path.projections.len()..]),
                        observation,
                        ty,
                        false,
                    )
                })
            {
                observation.record_preservation(value.clone(), stable_descriptors, stable_values);

                observation.record_pointee_preservation(
                    exact_targets,
                    ty,
                    &value.projections[path.projections.len()..],
                    stable_pointees,
                );
            }
        }

        if !exposed_referent {
            for descriptor in
                self.input
                    .footprint
                    .discriminants
                    .get(&path.root)
                    .into_iter()
                    .flatten()
                    .filter(|descriptor| {
                        descriptor.contains(path)
                            && matches!(
                                path.projections.get(descriptor.projections.len()),
                                Some(
                                    bray_bound_tree::StorageProjection::NullableValue
                                        | bray_bound_tree::StorageProjection::ActiveUnionPayloadField { .. }
                                )
                            )
                    })
            {
                let target = descriptor.access_id(self.storage).and_then(|access| {
                    self.input
                        .reference_target(self.request.semantic_values(), memory, self.storage, access)
                });

                if target.is_some_and(|target| {
                    !target.previous
                        && survives(&target, bray_bound_tree::StorageObservationKind::Discriminant, ty, false)
                }) {
                    bray_bound_tree::StorageObservationKind::Discriminant.record_preservation(
                        descriptor.clone(),
                        stable_descriptors,
                        stable_values,
                    );
                }
            }
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn preserve_shared_views(
        &self,
        memory: &crate::analysis::storage_flow::memory::State,
        survives: &impl Fn(&Target, bray_bound_tree::StorageObservationKind, bray_symbols::TypeId) -> bool,
        slot_survives: &impl Fn(&Target) -> bool,
        invalidation: &mut StorageInvalidation,
    ) {
        let mut references = Vec::new();

        let exposed = memory.raw_exposed_regions();

        // Project views after active loans have established preservation of their
        // physical referents. A stored alias forwards those classified facts.
        // Raw exposure still governs payload and pointee observations.
        for (reference, (kind, ty, observations)) in &self.input.footprint.borrowed_observations {
            if *kind != bray_symbols::BorrowKind::Shared {
                continue;
            }

            let access = reference.access_id(self.storage);

            let locations = if let Some((slot, _, _)) = self.input.entry_references.get(&(reference.clone(), 1)) {
                memory.reference_locations(
                    self.request.semantic_values(),
                    Target::storage(StoragePath::root(reference.root)),
                    slot,
                    None,
                )
            } else {
                match access {
                    _ if reference.projections.is_empty() => Some(Target::storage(reference.clone())),
                    Some(access) => {
                        self.input
                            .reference_target(self.request.semantic_values(), memory, self.storage, access)
                    }
                    None if self
                        .storage
                        .identity(reference.root)
                        .is_some_and(|identity| identity.is_invocation_owned(self.storage.kind())) =>
                    {
                        Some(Target::storage(reference.clone()))
                    }
                    None => None,
                }
                .map(|location| vec![location])
            };

            // A shared loan protects each possible referent. Exact pointer identity
            // is unnecessary, but unknown or retired backing supplies no protection.
            let Some(locations) = locations else {
                continue;
            };

            let [location] = locations.as_slice() else {
                continue;
            };

            // Classify the actual descriptor before following its shared referent.
            // The loan protects reached data, not replacement of its containing slot.
            if location.previous
                || !crate::analysis::storage_flow::memory::State::stable_reference_slot(location, invalidation)
                    && !slot_survives(location)
            {
                continue;
            }

            invalidation.preserve_reference_slot(reference.clone(), location.clone());

            let (stable_descriptors, stable_values, stable_pointees) = match invalidation {
                StorageInvalidation::All {
                    stable_descriptors, stable_values, stable_pointees, ..
                }
                | StorageInvalidation::Observed {
                    stable_descriptors, stable_values, stable_pointees, ..
                } => (stable_descriptors, stable_values, stable_pointees),
                StorageInvalidation::Unchanged => return,
            };

            let source = Source::Value(location.clone());

            let Some(targets) = source.regions(memory) else {
                continue;
            };

            let exact = source.is_exact(memory);

            let exact_targets = source.targets(memory).filter(|targets| targets.len() == 1).unwrap_or_default();

            for (path, observation) in observations {
                // A whole-value frame must not hide a retired marker inside it.
                // Disjoint observations already survive the physical invalidation.
                let address = *observation == bray_bound_tree::StorageObservationKind::Address;

                if !targets.is_empty()
                    && targets.iter().all(|target| {
                        let target = target.project(&path.projections[reference.projections.len()..]);

                        if target.previous || !survives(&target, *observation, *ty) {
                            return false;
                        }

                        match &target.origin {
                            // These referents have stable identities, and the shared
                            // loan keeps their storage unchanged. Only mutable
                            // observations can change through an exposed alias:
                            // protected storage, and state the loan doesn't cover,
                            // such as a pointee behind a raw pointer field.
                            bray_bound_tree::StorageOrigin::Entry { .. }
                            | bray_bound_tree::StorageOrigin::Returned { .. }
                            | bray_bound_tree::StorageOrigin::Static { .. } => {
                                *observation != bray_bound_tree::StorageObservationKind::Mutable
                                    || stable_values
                                        .get(path)
                                        .is_some_and(|kind| *kind == *observation || kind.is_immutable_inline())
                                    || !exposed.iter().any(|raw| {
                                        memory.target_relationship(raw, &target) != StorageRelationship::Disjoint
                                    })
                            }
                            _ => target.storage_path().is_some_and(|path| {
                                stable_values
                                    .get(path)
                                    .is_some_and(|kind| *kind == *observation || kind.is_immutable_inline())
                                    || address && stable_descriptors.contains(path)
                            }),
                        }
                    })
                {
                    observation.record_pointee_preservation(
                        &exact_targets,
                        *ty,
                        &path.projections[reference.projections.len()..],
                        stable_pointees,
                    );

                    // The copied logical path shares immutable projection metadata.
                    if address {
                        observation.record_preservation(path.clone(), stable_descriptors, stable_values);

                        references.extend(targets.iter().map(|target| {
                            (path.clone(), target.project(&path.projections[reference.projections.len()..]))
                        }));

                        if exact
                            && let Some(physical) = targets[0]
                                .project(&path.projections[reference.projections.len()..])
                                .observation_path()
                        {
                            bray_bound_tree::StorageObservationKind::Address.record_preservation(
                                physical,
                                stable_descriptors,
                                stable_values,
                            );
                        }
                    } else {
                        observation.record_preservation(path.clone(), stable_descriptors, stable_values);
                    }
                }
            }
        }

        for (logical, physical) in references {
            invalidation.preserve_reference_slot(logical, physical);
        }
    }
}
