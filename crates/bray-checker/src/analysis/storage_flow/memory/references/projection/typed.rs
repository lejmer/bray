use super::super::super::model::{AddressValue, Origin, Place, RetainedBorrow, State, Target, Transfer};
use bray_bound_tree::{BorrowCapabilityId, StorageProjection};
use bray_symbols::TypeId;

impl State {
    pub(in crate::analysis::storage_flow) fn enclosing_typed_view<C: crate::CheckerRequestContext + ?Sized>(
        &self,
        request: crate::CheckerUnitView<'_, C>,
        target: &Target,
        ty: TypeId,
    ) -> crate::CheckerQueryResult<Option<bray_bound_tree::StorageObservedTarget>, C::UpstreamError> {
        if target.previous
            || !target.is_exact()
            || target.value_observation_path().is_some()
            || !self
                .contents
                .get(target)
                .is_some_and(|contents| contents.storage_type == Some(ty) && contents.invalidations.is_empty())
        {
            return Ok(None);
        }

        for length in (0..target.projections().len()).rev() {
            let path = &target.projections()[length..];

            if !bray_bound_tree::StoragePath::inline_projections(path) {
                break;
            }

            let ancestor = target.prefix(length);

            let Some(contents) = self.contents.get(&ancestor) else {
                continue;
            };

            let Some(owner) = contents.storage_type else {
                continue;
            };

            if !contents.invalidations.is_empty()
                || matches!(
                    ancestor.projections().last(),
                    Some(StorageProjection::OwnedTarget | StorageProjection::SliceRange { .. })
                )
            {
                break;
            }

            let mut projected = owner;

            for projection in path {
                // An inline view cannot pass through a stored loan descriptor.
                if request.semantic_values().unborrowed_type(projected) != projected {
                    return Ok(None);
                }

                let checked = crate::storage::projected_storage_type(request, projected, *projection)?;

                let Some(component) = *checked.value() else {
                    return Ok(None);
                };

                projected = component;
            }

            return Ok((projected == ty).then(|| bray_bound_tree::StorageObservedTarget::borrowed(ancestor, owner)));
        }

        Ok(None)
    }

    pub(in crate::analysis::storage_flow) fn affected_pointee_paths<'target>(
        &self,
        mutations: impl Iterator<Item = &'target Target> + Clone,
    ) -> std::collections::BTreeMap<Target, bray_bound_tree::StoragePointeeChange> {
        use bray_bound_tree::{StoragePointeeChange, StorageRelationship};
        use std::collections::{BTreeMap, BTreeSet};

        let mut changes = BTreeMap::new();

        for (target, ty) in self.typed_storage() {
            let mut paths = BTreeSet::new();

            for mutation in mutations
                .clone()
                .filter(|mutation| self.target_relationship(target, mutation) != StorageRelationship::Disjoint)
            {
                let extent = target.projections().len();

                let relative = if target.contains_storage(mutation) && mutation.prefix(extent) == *target {
                    &mutation.projections()[extent..]
                } else {
                    &[]
                };

                let length = relative
                    .iter()
                    .take_while(|projection| {
                        projection.is_exact() && Place::inline_projections(std::slice::from_ref(*projection))
                    })
                    .count();

                if length == 0 {
                    changes.insert(target.clone(), StoragePointeeChange::Whole);
                    paths.clear();
                    break;
                }

                paths.insert(relative[..length].into());
            }

            if !paths.is_empty() {
                changes.insert(target.clone(), StoragePointeeChange::Components { ty, paths });
            }
        }

        changes
    }

    pub(in crate::analysis::storage_flow) fn typed_storage(&self) -> impl Iterator<Item = (&Target, TypeId)> {
        self.contents
            .iter()
            .filter(|(target, _)| !target.previous && target.is_exact())
            .filter_map(|(target, contents)| contents.storage_type.map(|ty| (target, ty)))
    }

    pub(in crate::analysis::storage_flow) fn entry_observations(
        &self,
        raw_addresses: bool,
    ) -> Vec<bray_bound_tree::StorageObservedTarget> {
        use bray_symbols::DependencyReferenceKind::{Address, Borrow};

        let addresses = raw_addresses
            .then(|| self.typed_storage())
            .into_iter()
            .flatten()
            .filter(|(target, _)| matches!(target.origin, Origin::Entry { kind: Address, .. }));

        let loans = self.values.iter().filter_map(|(slot, binding)| {
            let path = slot.storage_path()?;

            if path.projections.is_empty()
                || !path.is_exact()
                || !path.is_inline()
                || path.projections.iter().any(|projection| {
                    matches!(
                        projection,
                        StorageProjection::NullableValue | StorageProjection::ActiveUnionPayloadField { .. }
                    )
                })
            {
                return None;
            }

            let target = binding.reference()?.single_location()?;

            let Origin::Entry { reference, layer: 1, kind: Borrow, projections } = &target.origin else {
                return None;
            };

            if reference != path || !projections.is_empty() {
                return None;
            }

            let pointee = self.contents.get(target)?.storage_type?;

            Some((target, pointee))
        });

        addresses
            .chain(loans)
            .map(|(target, pointee)| bray_bound_tree::StorageObservedTarget {
                target: target.clone(),
                pointee: Some(pointee),
            })
            .collect()
    }

    pub(in crate::analysis::storage_flow) fn projected_type<C: crate::CheckerRequestContext + ?Sized>(
        &self,
        request: crate::CheckerUnitView<'_, C>,
        target: &Target,
    ) -> crate::CheckerQueryResult<Option<TypeId>, C::UpstreamError> {
        // A projection keeps its containing storage's checked type even when no
        // operation has declared that component as a separate memory cell.
        let mut ancestor = target.clone();

        loop {
            // An enclosing element region stores its element type. Resolve a
            // longer route from its owner so an array element is not mistaken
            // for an element of an array-valued cell.
            if let Some(mut ty) = self.declared_type(&ancestor)
                && (ancestor == *target
                    || !matches!(
                        ancestor.projections().last(),
                        Some(StorageProjection::OwnedTarget | StorageProjection::SliceRange { .. })
                    ))
            {
                let mut element_region = false;

                for projection in &target.projections()[ancestor.projections().len()..] {
                    if element_region
                        && !matches!(
                            projection,
                            StorageProjection::Element(_)
                                | StorageProjection::ElementFromStart(_)
                                | StorageProjection::ElementFromInput(_)
                                | StorageProjection::AnyElement
                                | StorageProjection::ElementFromEnd(_)
                                | StorageProjection::SliceRange { .. }
                        )
                    {
                        ty = Self::owned_element_type(request.semantic_values(), ty);
                    }

                    let projected = crate::storage::projected_storage_type(request, ty, *projection)?;

                    let Some(projected) = *projected.value() else {
                        return Ok(None);
                    };

                    element_region =
                        matches!(
                            projection,
                            StorageProjection::OwnedTarget | StorageProjection::SliceRange { .. }
                        ) && matches!(request.semantic_values().type_data(projected), bray_symbols::TypeData::Slice(_));

                    ty = projected;
                }

                return Ok(Some(if element_region {
                    Self::owned_element_type(request.semantic_values(), ty)
                } else {
                    ty
                }));
            }

            let length = ancestor.projections().len();

            if length == 0 {
                return Ok(None);
            }

            ancestor = target.prefix(length - 1);
        }
    }

    fn typed_targets<'a>(
        &self,
        references: &'a AddressValue,
        ty: TypeId,
    ) -> Option<&'a std::collections::BTreeSet<Target>> {
        self.typed_route_targets(references, ty, None)
    }

    pub(in crate::analysis::storage_flow::memory::references) fn typed_route_targets<'a>(
        &self,
        references: &'a AddressValue,
        ty: TypeId,
        staged: Option<(&Transfer, &Target)>,
    ) -> Option<&'a std::collections::BTreeSet<Target>> {
        (references.has_values()
            && !references.targets.is_empty()
            && references
                .targets
                .iter()
                .all(|target| !target.previous && self.route_declared_type(target, staged) == Some(ty)))
        .then_some(&references.targets)
    }

    pub(super) fn typed_target(&self, references: &AddressValue, ty: TypeId) -> Option<Target> {
        let targets = self.typed_targets(references, ty)?;

        // A typed dynamic selection supplies a location, without making it an exact cell.
        (targets.len() == 1).then(|| targets.first().expect("one current typed reference has one target").clone())
    }

    #[cfg(test)]
    pub(in crate::analysis::storage_flow) fn borrow_target_storage(
        &mut self,
        values: &bray_symbols::SemanticValueStore,
        capability: BorrowCapabilityId,
        targets: impl IntoIterator<Item = Target>,
        ty: TypeId,
    ) {
        self.borrow_reached_storage(values, capability, AddressValue::from_targets(targets), ty, Default::default());
    }

    pub(in crate::analysis::storage_flow) fn borrow_reached_storage(
        &mut self,
        values: &bray_symbols::SemanticValueStore,
        capability: BorrowCapabilityId,
        address: AddressValue,
        ty: TypeId,
        ancestors: std::sync::Arc<[BorrowCapabilityId]>,
    ) {
        for target in address.targets.iter().filter(|_| address.has_values()) {
            let cell = if target.projections().last() == Some(&StorageProjection::OwnedTarget) {
                Self::owned_element_type(values, ty)
            } else {
                ty
            };

            self.contents
                .entry(target.clone())
                .or_default()
                .storage_type
                .get_or_insert(cell);
        }

        self.borrows.insert(capability, RetainedBorrow { address, ancestors });
    }

    fn owned_element_type(values: &bray_symbols::SemanticValueStore, ty: TypeId) -> TypeId {
        // An owned slice denotes an element region in physical memory, rather
        // than a separately stored slice descriptor.
        match values.type_data(ty) {
            bray_symbols::TypeData::Slice(element) => *element,
            _ => ty,
        }
    }
}
