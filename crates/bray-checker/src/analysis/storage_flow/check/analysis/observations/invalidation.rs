use crate::analysis::storage_flow::memory::Effect;
use std::collections::BTreeMap;

use bray_bound_tree::{
    StorageInvalidation, StorageObservationKind, StorageObservedTarget, StoragePath, StorageProjection,
    StorageRelationship,
};

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::Target;

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    fn opaque_observations(
        &self,
        memory: &crate::analysis::storage_flow::memory::State,
        roots: impl IntoIterator<Item = Target>,
        backing_scope_known: bool,
    ) -> StorageInvalidation {
        self.opaque_observations_with_escapes(memory, (roots, false), &Default::default(), &[], backing_scope_known)
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn opaque_observations_with_escapes(
        &self,
        memory: &crate::analysis::storage_flow::memory::State,
        (roots, incomplete): (impl IntoIterator<Item = Target>, bool),
        escaped: &std::collections::BTreeSet<Target>,
        inline_writes: &[&Target],
        backing_scope_known: bool,
    ) -> StorageInvalidation {
        let mut stable_descriptors = std::collections::BTreeSet::new();
        let mut stable_values = BTreeMap::new();
        let mut stable_allocation_addresses = std::collections::BTreeSet::new();

        let mut reached = memory.reachable_regions(roots.into_iter().chain(escaped.iter().cloned()));

        let exposed = memory.raw_exposed_regions();

        reached.1 |= incomplete;

        for path in memory.unexposed_storage_within(&self.input.opaque_candidates, &reached) {
            if !inline_writes.is_empty() {
                let target = Target::storage(path.clone());

                if inline_writes
                    .iter()
                    .any(|write| memory.target_relationship(write, &target) != StorageRelationship::Disjoint)
                {
                    continue;
                }
            }

            if self.input.opaque_descriptors.contains(path) {
                stable_descriptors.insert(path.clone());
            }

            if let Some(kind) = self.input.opaque_values.get(path) {
                // Reaching one payload does not expose disjoint scalar or marker fields.
                // Only the prepared immutable observations retain their values.
                kind.record_preservation(path.clone(), &mut stable_descriptors, &mut stable_values);

                if backing_scope_known
                    && *kind == StorageObservationKind::Address
                    && memory.retains_allocation_address(path, &reached, &exposed)
                {
                    stable_allocation_addresses.insert(path.clone());
                }
            }
        }

        for (path, kind) in &self.input.opaque_values {
            if *kind == StorageObservationKind::Discriminant
                && memory.retains_discriminant(path, &reached, inline_writes)
            {
                kind.record_preservation(path.clone(), &mut stable_descriptors, &mut stable_values);
            }
        }

        // Ordinary statics cannot be replaced while their product or exact-thread
        // owner is retained. Interior mutation cannot reach their empty markers.
        let protected = |target: &Target| {
            !exposed
                .iter()
                .chain(escaped)
                .chain(inline_writes.iter().copied())
                .any(|raw| memory.target_relationship(raw, target) != StorageRelationship::Disjoint)
        };

        let static_observation =
            |kind| matches!(kind, StorageObservationKind::Identity | StorageObservationKind::Marker(_));

        for (root, observations) in &self.input.footprint.owned_observations {
            if matches!(self.storage.identity(*root), Some(bray_bound_tree::StorageIdentity::Static(_)))
                && protected(&Target::storage(StoragePath::root(*root)))
            {
                stable_descriptors.insert(StoragePath::root(*root));

                for (path, observation) in observations {
                    if static_observation(*observation) {
                        observation.record_preservation(path.clone(), &mut stable_descriptors, &mut stable_values);
                    }
                }
            }
        }

        let mut stable_pointees = BTreeMap::new();

        // A returned view may be the only access to this exact static instance.
        for (target, ty) in memory.typed_storage().filter(|(target, _)| {
            matches!(
                target.origin,
                bray_bound_tree::StorageOrigin::Static {
                    root: bray_symbols::DependencySubjectRoot::StaticInstance(
                        _,
                        bray_symbols::StaticStorageDuration::Product
                    ),
                    selection: Some(_),
                    ..
                }
            )
        }) {
            for (path, observation) in self.input.footprint.typed_observations(ty) {
                if static_observation(observation) && protected(&target.project(path)) {
                    observation.record_pointee_preservation([target], ty, path, &mut stable_pointees);
                }
            }
        }

        StorageInvalidation::All {
            stable_descriptors,
            stable_values,
            stable_allocation_addresses,
            stable_reference_slots: Default::default(),
            normal_snapshots: Default::default(),
            stable_pointees,
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn resolved_observations(
        &self,
        memory: &crate::analysis::storage_flow::memory::State,
        effects: &[Effect],
        roots: impl IntoIterator<Item = Target> + Clone,
        escaped: &std::collections::BTreeSet<Target>,
    ) -> StorageInvalidation {
        use bray_bound_tree::StorageObservationTransition;

        let transition = if effects.iter().all(Effect::preserves_storage_lifetimes) {
            StorageObservationTransition::Contents
        } else {
            StorageObservationTransition::Unknown
        };

        let all_inputs = effects.iter().any(Effect::may_reach_all_inputs);
        let ambient = effects.iter().any(Effect::is_ambient);

        let atomic = if !all_inputs && effects.iter().any(Effect::is_atomic) {
            let frame = self
                .input
                .footprint
                .atomic
                .as_ref()
                .expect("atomic effects prepare their observation frame");

            let targets = if effects.contains(&Effect::Atomic) {
                self.opaque_observations_with_escapes(memory, (roots.clone(), false), escaped, &[], false)
            } else {
                self.target_observations(
                    memory,
                    effects
                        .iter()
                        .filter_map(Effect::mutation)
                        .filter(|(_, kind)| *kind == bray_symbols::DependencyMutationKind::Atomic)
                        .map(|(target, _)| target),
                )
            };

            Some(crate::storage::observation::restrict(targets, frame))
        } else {
            None
        };

        let ordinary = effects
            .iter()
            .filter_map(Effect::mutation)
            .filter(|(_, kind)| *kind != bray_symbols::DependencyMutationKind::Atomic)
            .map(|(target, _)| target);

        if !all_inputs && !ambient && ordinary.clone().next().is_none() {
            return match atomic {
                Some(invalidation) => invalidation.with_observation_transition(transition),
                None => self
                    .target_observations(memory, ordinary)
                    .with_observation_transition(StorageObservationTransition::Unchanged),
            };
        }

        let mut invalidation = if all_inputs || ambient {
            // Atomic access does not expose ordinary input storage. Keep its
            // protected write domain separate from ambient and ordinary writes.
            let unbounded_escape = effects.contains(&Effect::Escape(None));

            // Unresolved operands do not establish a finite lifetime footprint.
            let incomplete_capture = Effect::incomplete_captured_cleanup(effects);

            let backing_scope_known = !unbounded_escape
                && !incomplete_capture
                && !effects.iter().any(|effect| {
                    matches!(
                        effect,
                        Effect::Unknown | Effect::Invocation { .. } | Effect::UnboundedMutation { ambient: false, .. }
                    ) && !effect.preserves_storage_lifetimes()
                });

            let roots = roots
                .into_iter()
                .filter(|_| all_inputs || unbounded_escape)
                .chain(Effect::borrowed_reach_regions(effects).cloned())
                .chain(ordinary.cloned())
                .chain(Effect::captured_cleanup_regions(effects).cloned());

            let inline = effects
                .iter()
                .filter_map(|effect| match effect {
                    Effect::CapturedCleanup { inline, .. } => Some(inline.iter()),
                    _ => None,
                })
                .flatten()
                .collect::<Vec<_>>();

            self.opaque_observations_with_escapes(
                memory,
                (roots, incomplete_capture),
                escaped,
                &inline,
                backing_scope_known,
            )
        } else {
            self.target_observations(memory, ordinary)
        };

        if let Some(atomic) = atomic {
            invalidation.merge(&atomic);
        }

        invalidation.with_observation_transition(transition)
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn cleanup_invalidation(
        &self,
        memory: &crate::analysis::storage_flow::memory::State,
        effects: Option<&[Effect]>,
        receiver: Option<&Target>,
    ) -> StorageInvalidation {
        if receiver.is_none() && effects.is_none_or(|effects| effects.iter().any(Effect::may_reach_all_inputs)) {
            return StorageInvalidation::unknown();
        }

        match effects {
            Some(effects) => self.resolved_observations(memory, effects, receiver.cloned(), &Default::default()),
            None => self.opaque_observations(memory, receiver.cloned(), false),
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn target_observations<'target>(
        &self,
        memory: &crate::analysis::storage_flow::memory::State,
        mutations: impl Iterator<Item = &'target Target> + Clone,
    ) -> StorageInvalidation {
        let mut observations = BTreeMap::new();
        let mut snapshots = BTreeMap::new();
        let mut referents = std::collections::BTreeSet::new();
        let mut stable_descriptors = std::collections::BTreeSet::new();

        if mutations.clone().next().is_none() {
            return StorageInvalidation::Observed {
                transition: Default::default(),
                scope: self.mutation_scope(mutations.clone()),
                accesses: observations,
                snapshots,
                affected_pointees: Some(BTreeMap::new()),
                referents,
                stable_descriptors,
                stable_values: BTreeMap::new(),
                stable_reference_slots: Default::default(),
                normal_snapshots: Default::default(),
                stable_pointees: Default::default(),
            };
        }

        // A symbolic target can have a precise physical effect without an ordinary
        // observation of its bytes. Such a target must not produce an empty invalidation.
        let mut unrepresented = mutations
            .clone()
            .filter(|target| target.storage_path().is_none())
            .collect::<Vec<_>>();

        self.observed_reference_aliases(memory, mutations.clone(), &mut unrepresented, &mut referents);

        let candidates = self.local_observation_accesses(mutations.clone());

        let all_accesses = candidates
            .is_none()
            .then(|| self.storage.access_entries().map(|(access, _)| access));

        for access in candidates.into_iter().flatten().chain(all_accesses.into_iter().flatten()) {
            let Some(logical) = self.storage.logical_path(access) else {
                continue;
            };

            let access_data = self
                .storage
                .access(access)
                .expect("observation indexes retain checked accesses");

            let direct = self.input.direct_reference_target(self.storage, access);
            let indirect;

            let observed = if let Some(direct) = &direct {
                Some(std::slice::from_ref(direct))
            } else {
                indirect = self
                    .input
                    .reference_targets(self.request.semantic_values(), memory, self.storage, access);

                indirect.as_deref()
            };

            // Stored borrows observe their reached contents. Borrow-capability routes
            // already name their target. Raw-address accesses observe descriptor slots.
            let pointee = if matches!(access_data.root(), bray_bound_tree::StorageAccessRoot::Storage(_)) {
                crate::representation::borrow_target_type(self.request.semantic_values(), access_data.reached_type())
            } else {
                None
            };

            let referents;

            let observed = if pointee.is_some() {
                let Some(slots) = observed else {
                    continue;
                };

                // The access names a stored loan. A pointee write changes reached
                // data, while a disjoint descriptor retains the evaluated loan.
                if slots.iter().all(|slot| {
                    mutations
                        .clone()
                        .all(|mutation| memory.target_relationship(slot, mutation) == StorageRelationship::Disjoint)
                }) {
                    stable_descriptors.insert(logical.clone());
                }

                let Some(targets) = slots.iter().map(|slot| memory.value_targets(slot)).collect::<Option<Vec<_>>>()
                else {
                    continue;
                };

                let mut targets = targets.into_iter().flatten().collect::<Vec<_>>();

                targets.sort();
                targets.dedup();

                referents = targets;

                Some(referents.as_slice())
            } else {
                observed
            };

            self.stable_descriptors(memory, access, logical.root, mutations.clone(), &mut stable_descriptors);

            if let Some(observed) = &observed {
                unrepresented.retain(|mutation| !observed.iter().any(|target| target.contains(mutation)));
            }

            let mut changed = Vec::new();

            for mutation in mutations.clone() {
                // Possible origin bounds revoke evidence independently. They do
                // not establish a particular new snapshot through another loan.
                if pointee.is_some()
                    && !observed
                        .as_ref()
                        .is_some_and(|observed| observed.iter().any(|target| target.contains(mutation)))
                {
                    continue;
                }

                if observed.as_ref().is_some_and(|observed| {
                    observed
                        .iter()
                        .all(|target| memory.target_relationship(target, mutation) == StorageRelationship::Disjoint)
                }) {
                    continue;
                }

                // A known enclosing target preserves the unaffected components. Other
                // possible aliases lose the entire observation, never acquire equality.
                let unique = observed.and_then(|targets| match targets {
                    [target] => Some(target),
                    _ => None,
                });

                let suffix = observed
                    .as_ref()
                    .and_then(|targets| {
                        let mut suffix = None;

                        for target in targets.iter().filter(|target| {
                            memory.target_relationship(target, mutation) != StorageRelationship::Disjoint
                        }) {
                            if !target.contains(mutation) {
                                return None;
                            }

                            let relative = &mutation.projections()[target.projections().len()..];

                            if suffix.is_some_and(|previous| previous != relative) {
                                return None;
                            }

                            suffix = Some(relative);
                        }

                        suffix
                    })
                    .unwrap_or_default();

                let path = observable_path(logical.root, logical.projections.iter().chain(suffix).copied());

                if unique.is_some_and(|observed| observed.contains(mutation))
                    && path.projections.len() == logical.projections.len() + suffix.len()
                {
                    // An enclosing invalidation is not a value alias of protected
                    // contents. Keep their precise target with the mutation only.
                    snapshots.insert(
                        path.clone(),
                        StorageObservedTarget {
                            target: mutation.clone(),
                            pointee: if suffix.is_empty() {
                                pointee
                            } else {
                                None
                            },
                        },
                    );
                }

                changed.push(path);
            }

            if !changed.is_empty() {
                changed.sort_unstable();
                changed.dedup();
                observations.insert(access, changed);
            }
        }

        if unrepresented.is_empty() {
            let affected_pointees = memory.affected_pointee_paths(mutations.clone());

            StorageInvalidation::Observed {
                transition: Default::default(),
                scope: self.mutation_scope(mutations.clone()),
                accesses: observations,
                snapshots,
                affected_pointees: Some(affected_pointees),
                referents,
                stable_descriptors,
                stable_values: BTreeMap::new(),
                stable_reference_slots: Default::default(),
                normal_snapshots: Default::default(),
                stable_pointees: Default::default(),
            }
        } else {
            self.opaque_observations(memory, mutations.cloned(), true)
        }
    }

    fn observed_reference_aliases<'target>(
        &self,
        memory: &crate::analysis::storage_flow::memory::State,
        mutations: impl Iterator<Item = &'target Target> + Clone,
        unrepresented: &mut Vec<&'target Target>,
        referents: &mut std::collections::BTreeSet<StoragePath>,
    ) {
        let unknown_referents_affected = mutations.clone().any(|target| memory.unknown_reference_may_reach(target));

        for (target, targets, unknown) in memory.observed_references() {
            let Some(slot) = target.value_observation_path() else {
                continue;
            };

            if crate::ExecutionPlace::storage_path(self.storage, &slot).is_none() {
                continue;
            }

            unrepresented.retain(|mutation| !targets.iter().any(|target| target.contains(mutation)));

            if unknown && unknown_referents_affected {
                referents.insert(slot.clone());
            }

            for target in targets {
                for mutation in mutations
                    .clone()
                    .filter(|mutation| memory.target_relationship(target, mutation) != StorageRelationship::Disjoint)
                {
                    let suffix = if target.contains(mutation) {
                        &mutation.projections()[target.projections().len()..]
                    } else {
                        &[]
                    };

                    referents.insert(observable_path(slot.root, slot.projections.iter().chain(suffix).copied()));
                }
            }
        }
    }

    fn mutation_scope<'target>(
        &self,
        mutations: impl Iterator<Item = &'target Target>,
    ) -> bray_bound_tree::StorageMutationScope {
        mutations
            .map(|target| target.mutation_scope(self.storage, self.request.semantic_values()))
            .max()
            .unwrap_or(bray_bound_tree::StorageMutationScope::Invocation)
    }

    fn local_observation_accesses<'target>(
        &self,
        mutations: impl Iterator<Item = &'target Target>,
    ) -> Option<Vec<bray_bound_tree::StorageAccessId>> {
        use crate::analysis::storage_flow::memory::Origin;

        let mut roots = std::collections::BTreeSet::new();

        for mutation in mutations {
            match &mutation.origin {
                Origin::Storage(path)
                    if !matches!(
                        self.storage.identity(path.root),
                        Some(bray_bound_tree::StorageIdentity::Static(_))
                    ) =>
                {
                    roots.insert(path.root);
                }
                Origin::Allocation { .. } => {}
                Origin::Storage(_)
                | Origin::Static { .. }
                | Origin::Entry { .. }
                | Origin::Returned { .. }
                | Origin::BackingRegion => return None,
            }
        }

        // Only direct slots on the same storage origin can overlap these
        // mutations. Indirect routes can still reach any of those origins.
        let mut accesses = self.input.indirect_observation_accesses.clone();

        for root in roots {
            accesses.extend(self.input.direct_observation_accesses.get(&root).into_iter().flatten());
        }

        accesses.sort_unstable();

        Some(accesses)
    }

    fn stable_descriptors<'target>(
        &self,
        memory: &crate::analysis::storage_flow::memory::State,
        access: bray_bound_tree::StorageAccessId,
        root: bray_bound_tree::StorageIdentityId,
        mutations: impl Iterator<Item = &'target Target> + Clone,
        descriptors: &mut std::collections::BTreeSet<StoragePath>,
    ) {
        let Some((_, path)) = self.storage.reference_route(access) else {
            return;
        };

        for (step, index, ty, _) in path.reads() {
            if !matches!(self.request.semantic_values().type_data(ty), bray_symbols::TypeData::Slice(_)) {
                continue;
            }

            let descriptor = path.prefix(index, step);

            let Some(locations) = memory.reference_locations(
                self.request.semantic_values(),
                Target::storage(StoragePath::root(root)),
                &descriptor,
                None,
            ) else {
                continue;
            };

            if locations.iter().all(|location| {
                mutations
                    .clone()
                    .all(|mutation| memory.target_relationship(location, mutation) == StorageRelationship::Disjoint)
            }) {
                descriptors.insert(StoragePath {
                    root,
                    projections: path.projections()[..index].into(),
                });
            }
        }
    }
}

fn observable_path(
    root: bray_bound_tree::StorageIdentityId,
    projections: impl Iterator<Item = bray_bound_tree::StorageProjection>,
) -> StoragePath {
    // A region can change the enclosing observation without naming a value
    // component. Protected bytes likewise use their Uninit owner's observation.
    StoragePath {
        root,
        projections: projections
            .take_while(|projection| projection.is_exact() && *projection != StorageProjection::UninitPayload)
            .collect(),
    }
}
