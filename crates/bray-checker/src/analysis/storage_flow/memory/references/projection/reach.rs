use super::super::super::model::{AddressValue, Origin, Place, State, Target};
use super::super::slots::storage_subtree;
use bray_bound_tree::{StorageIdentityId, StorageProjection};
use bray_symbols::TypeId;

impl State {
    pub(in crate::analysis::storage_flow) fn for_storage(
        storage: &bray_bound_tree::StoragePlan,
        cleanup: &crate::asynchronous::StorageCleanupRequirements,
        complete_reference_types: &std::sync::Arc<std::collections::BTreeMap<TypeId, bool>>,
    ) -> Self {
        let borrowed = storage
            .borrow_capabilities()
            .iter()
            .filter(|borrow| {
                // Borrowing an entry referent or reborrowing through a capability
                // does not form an address of the slot holding its reference.
                borrow.entry_binding().is_none()
                    && storage
                        .access(borrow.access())
                        .is_some_and(|access| matches!(access.root(), bray_bound_tree::StorageAccessRoot::Storage(_)))
            })
            .flat_map(|borrow| storage.retained_roots(borrow.access()))
            .collect::<std::collections::BTreeSet<_>>();

        let entry_borrows = storage
            .borrow_capabilities()
            .iter()
            .filter(|borrow| borrow.entry_binding().is_some() && borrow.parent().is_none())
            .filter_map(|borrow| {
                let path = storage.logical_path(borrow.access())?;

                path.projections.is_empty().then_some((path.root, borrow.kind()))
            })
            .collect::<std::collections::BTreeMap<_, _>>();

        let owned_storage = storage
            .identity_entries()
            .filter_map(|(id, identity)| identity.is_invocation_owned(storage.kind()).then_some(id))
            .collect::<std::sync::Arc<[_]>>();

        let unaddressed_storage = owned_storage
            .iter()
            .copied()
            .filter(|identity| cleanup.ends_at_last_use(*identity) && !borrowed.contains(identity))
            .collect();

        Self {
            storage_slots: storage.shared_identities(),
            complete_reference_types: std::sync::Arc::clone(complete_reference_types),
            entry_borrows: std::sync::Arc::new(entry_borrows),
            owned_storage,
            unaddressed_storage,
            ..Self::default()
        }
    }

    pub(in crate::analysis::storage_flow) fn unknown_reference_may_reach(&self, target: &Target) -> bool {
        if Self::unaddressed_inline_slot(&self.unaddressed_storage, target) {
            return false;
        }

        let Some(path) = target.storage_path().filter(|path| self.is_owned_inline_storage(path)) else {
            return true;
        };

        // A language loan alone does not publish an address to ambient code.
        // Actual raw exposure or an escaping call does. Explicit call inputs are
        // reached separately, including during the call that first publishes them.
        let root = Target::storage(Place::root(path.root));

        storage_subtree(&self.contents, &root).any(|(_, contents)| contents.exposed || contents.escaped)
    }

    pub(in crate::analysis::storage_flow::memory::references) fn unaddressed_inline_slot(
        unaddressed: &[StorageIdentityId],
        target: &Target,
    ) -> bool {
        // Even an unknown pointer cannot reach invocation-local inline storage whose
        // address is never formed, including implicit lifecycle receivers. Heap
        // payloads can have aliases from before entry.
        target.storage_path().is_some_and(|path| {
            unaddressed.binary_search(&path.root).is_ok() && !path.projections.contains(&StorageProjection::OwnedTarget)
        })
    }

    pub(in crate::analysis::storage_flow::memory::references) fn is_owned_inline_storage(&self, path: &Place) -> bool {
        Self::owned_inline_path(&self.owned_storage, path)
    }

    fn owned_inline_path(owned: &[StorageIdentityId], path: &Place) -> bool {
        owned.binary_search(&path.root).is_ok() && !path.projections.contains(&StorageProjection::OwnedTarget)
    }

    pub(in crate::analysis::storage_flow) fn unlocated_deallocation_may_reach(&self, target: &Target) -> bool {
        Self::deallocation_may_reach(&self.owned_storage, target)
    }

    pub(in crate::analysis::storage_flow::memory::references) fn deallocation_may_reach(
        owned: &[StorageIdentityId],
        target: &Target,
    ) -> bool {
        target.storage_path().is_none_or(|path| !Self::owned_inline_path(owned, path))
    }

    pub(in crate::analysis::storage_flow::memory::references) fn reachable_inline_roots(
        &self,
        target: &Target,
    ) -> impl Iterator<Item = StorageIdentityId> + '_ {
        let (storage, returned) = match &target.origin {
            Origin::Storage(path) => (Some(path.root), None),
            Origin::Returned { reference, .. } => {
                (None, Some(self.returned_reference_bounds(reference, target.previous)))
            }
            Origin::Entry { .. } | Origin::Allocation { .. } | Origin::Static { .. } | Origin::BackingRegion => {
                (None, None)
            }
        };

        storage.into_iter().chain(
            returned
                .into_iter()
                .flat_map(|bounds| &bounds.targets)
                .filter_map(|target| target.storage_path().map(|path| path.root)),
        )
    }

    /// Physical input regions and whether an independent origin remains possible.
    pub(in crate::analysis::storage_flow) fn effect_origins<'a>(
        &'a self,
        target: &'a Target,
    ) -> (impl Iterator<Item = &'a Target>, bool) {
        let returned = match &target.origin {
            Origin::Returned { reference, .. } => Some(self.returned_reference_bounds(reference, target.previous)),
            _ => None,
        };

        Self::effect_origins_from(target, returned)
    }

    /// A current reference with one bounded physical pointee can be observed
    /// through that pointee, even when its descriptor has a symbolic origin.
    pub(in crate::analysis::storage_flow) fn unique_effect_origin(&self, targets: &[Target]) -> Option<Target> {
        let mut unique: Option<Target> = None;

        for target in targets {
            let (origins, unknown) = self.effect_origins(target);

            if unknown {
                return None;
            }

            for origin in origins {
                if !origin.is_exact() || origin.previous {
                    return None;
                }

                match &unique {
                    Some(existing) if existing != origin => return None,
                    _ => unique = Some(origin.clone()),
                }
            }
        }

        unique
    }

    pub(in crate::analysis::storage_flow::memory::references) fn effect_origins_from<'a>(
        target: &'a Target,
        returned: Option<&'a AddressValue>,
    ) -> (impl Iterator<Item = &'a Target>, bool) {
        let unbounded = target.origin.is_backing_region()
            || returned.is_some_and(|bounds| {
                bounds.is_unknown() || target.previous || target.projections().contains(&StorageProjection::OwnedTarget)
            });

        let origins = std::iter::once(target)
            .filter(|target| !matches!(target.origin, Origin::Returned { .. }))
            .chain(returned.into_iter().flat_map(|bounds| &bounds.targets));

        (origins, unbounded)
    }

    pub(in crate::analysis::storage_flow) fn target_relationship(
        &self,
        left: &Target,
        right: &Target,
    ) -> bray_bound_tree::StorageRelationship {
        if left.is_staged() || right.is_staged() {
            return left.relationship_in_slots(right, &self.storage_slots);
        }

        if [(left, right), (right, left)].iter().any(|(backing, other)| {
            backing.origin.is_backing_region()
                && other.storage_path().is_some_and(|path| self.is_owned_inline_storage(path))
        }) {
            return bray_bound_tree::StorageRelationship::Disjoint;
        }

        if !left.previous && !right.previous {
            for (returned, other) in [(left, right), (right, left)] {
                if let Origin::Returned { reference, projections, .. } = &returned.origin
                    && !projections.contains(&StorageProjection::OwnedTarget)
                {
                    let bounds = self.returned_reference_bounds(reference, returned.previous);

                    // Complete producer bounds exclude unrelated storage, without
                    // equating the returned address to any one possible source.
                    // Reaching another owner requires its own physical bounds.
                    if !bounds.is_unknown()
                        && !bounds.targets.is_empty()
                        && bounds.targets.iter().all(|region| {
                            self.target_relationship(region, other) == bray_bound_tree::StorageRelationship::Disjoint
                        })
                    {
                        return bray_bound_tree::StorageRelationship::Disjoint;
                    }
                }
            }
        }

        if !left.previous
            && !right.previous
            && let (
                Origin::Entry {
                    reference: left, layer: 1, projections: left_path, ..
                },
                Origin::Entry {
                    reference: right,
                    layer: 1,
                    projections: right_path,
                    ..
                },
            ) = (&left.origin, &right.origin)
            && left.root != right.root
            && left.projections.is_empty()
            && right.projections.is_empty()
            && let (Some(left), Some(right)) = (self.entry_borrows.get(&left.root), self.entry_borrows.get(&right.root))
            && (*left == bray_symbols::BorrowKind::Mutable || *right == bray_symbols::BorrowKind::Mutable)
            && (*left == bray_symbols::BorrowKind::Mutable || Place::inline_projections(left_path))
            && (*right == bray_symbols::BorrowKind::Mutable || Place::inline_projections(right_path))
        {
            // Mutable owners exclude aliases through their owned storage. Shared
            // owners can contain interior mutable storage, so their non-inline
            // projections remain conservative. Stored pointers have separate origins.
            return bray_bound_tree::StorageRelationship::Disjoint;
        }

        let returned_slot = match (&left.origin, &right.origin) {
            (Origin::Returned { reference, .. }, Origin::Storage(slot)) => {
                Some((reference, left.previous, slot, right.previous))
            }
            (Origin::Storage(slot), Origin::Returned { reference, .. }) => {
                Some((reference, right.previous, slot, left.previous))
            }
            _ => None,
        };

        if let Some((reference, previous, slot, slot_previous)) = returned_slot
            && self.is_owned_inline_storage(slot)
            && !self
                .returned_reference_bounds(reference, previous)
                .targets
                .iter()
                .any(|target| {
                    target.previous == slot_previous
                        && target
                            .storage_path()
                            .is_some_and(|path| path.root == slot.root && self.is_owned_inline_storage(path))
                })
        {
            return bray_bound_tree::StorageRelationship::Disjoint;
        }

        let slot = match (&left.origin, &right.origin) {
            (Origin::Entry { .. }, Origin::Storage(slot)) | (Origin::Storage(slot), Origin::Entry { .. }) => Some(slot),
            _ => None,
        };

        if slot.is_some_and(|slot| {
            self.is_owned_inline_storage(slot)
                || slot.is_inline()
                    && usize::try_from(slot.root.ordinal())
                        .ok()
                        .and_then(|index| self.storage_slots.get(index))
                        .is_some_and(|identity| {
                            matches!(identity, bray_bound_tree::StorageIdentity::PostconditionResult(_))
                        })
        }) {
            // Entry references predate both local inline slots and the produced
            // result observed by a postcondition. Reached pointees keep their own origins.
            return bray_bound_tree::StorageRelationship::Disjoint;
        }

        left.relationship_in_slots(right, &self.storage_slots)
    }
}
