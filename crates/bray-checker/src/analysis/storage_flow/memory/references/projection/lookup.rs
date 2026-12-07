use super::super::super::model::{AddressValue, Origin, Place, RetainedBorrow, State, Target};
use super::super::slots::storage_subtree;
use bray_bound_tree::{BorrowCapabilityId, StorageProjection};
use bray_symbols::TypeId;
use std::sync::Arc;

impl State {
    pub(in crate::analysis::storage_flow::memory::references) fn addressed_target(
        &mut self,
        target: Target,
        ty: TypeId,
        kind: bray_symbols::DependencyReferenceKind,
    ) -> AddressValue {
        self.observe_addressed_target(&target, ty, kind);

        AddressValue::one(target)
    }

    pub(in crate::analysis::storage_flow::memory::references) fn observe_addressed_target(
        &mut self,
        target: &Target,
        ty: TypeId,
        kind: bray_symbols::DependencyReferenceKind,
    ) {
        let contents = self.contents.entry(target.clone()).or_default();

        contents.storage_type.get_or_insert(ty);
        contents.exposed |= kind == bray_symbols::DependencyReferenceKind::Address;
    }

    #[cfg(test)]
    pub(in crate::analysis::storage_flow) fn reference_location(
        &self,
        values: &bray_symbols::SemanticValueStore,
        target: Target,
        path: &bray_bound_tree::StorageReferencePath,
        root_borrow: Option<Target>,
    ) -> Option<Target> {
        let locations = self.reference_locations(values, target, path, root_borrow)?;

        let [location] = locations.as_slice() else {
            return None;
        };

        Some(location.clone())
    }

    pub(in crate::analysis::storage_flow) fn referenced_regions(&self, location: &Target) -> Option<Vec<Target>> {
        self.reached_route_binding(location, None)?.reference_regions()
    }

    pub(in crate::analysis::storage_flow) fn value_targets(&self, location: &Target) -> Option<Vec<Target>> {
        let binding = self.reached_route_binding(location, None)?;
        let references = binding.address.as_ref()?;

        references.actual_targets()
    }

    pub(in crate::analysis::storage_flow) fn borrow_regions(
        &self,
        capability: BorrowCapabilityId,
    ) -> Option<Vec<Target>> {
        self.borrow_address(capability)?.regions()
    }

    pub(in crate::analysis::storage_flow) fn borrow_address(
        &self,
        capability: BorrowCapabilityId,
    ) -> Option<&AddressValue> {
        self.borrows.get(&capability).map(|borrow| &borrow.address)
    }

    pub(in crate::analysis::storage_flow) fn borrow_ancestors(
        &self,
        capability: BorrowCapabilityId,
    ) -> Option<&[BorrowCapabilityId]> {
        let borrow = self.borrows.get(&capability)?;

        (!borrow.address.is_unknown() && borrow.address.targets.iter().all(|target| !target.previous))
            .then_some(borrow.ancestors.as_ref())
    }

    pub(in crate::analysis::storage_flow) fn borrow_relationship<'target>(
        &self,
        capability: BorrowCapabilityId,
        targets: impl Iterator<Item = &'target Target> + Clone,
        located: bool,
    ) -> bray_bound_tree::StorageRelationship {
        use bray_bound_tree::StorageRelationship;

        let Some(borrow) = self.borrow_address(capability) else {
            return StorageRelationship::PotentiallyOverlapping;
        };

        if targets.clone().next().is_none() || borrow.targets.is_empty() || borrow.is_unknown() || borrow.is_displaced()
        {
            return StorageRelationship::PotentiallyOverlapping;
        }

        let mut relationship = StorageRelationship::Disjoint;

        for region in &borrow.targets {
            for target in targets.clone() {
                match self.target_relationship(region, target) {
                    StorageRelationship::Identical
                        if located && borrow.has_values() && region.is_exact() && target.is_exact() =>
                    {
                        return StorageRelationship::Identical;
                    }
                    StorageRelationship::Disjoint => {}
                    _ => relationship = StorageRelationship::PotentiallyOverlapping,
                }
            }
        }

        relationship
    }

    pub(in crate::analysis::storage_flow) fn borrow_targets(
        &self,
        capability: BorrowCapabilityId,
    ) -> Option<Vec<Target>> {
        let references = self.borrow_address(capability)?;

        references.actual_targets()
    }

    pub(in crate::analysis::storage_flow) fn borrow_observation(
        &self,
        capability: BorrowCapabilityId,
    ) -> Option<Place> {
        let references = self.borrow_address(capability)?;

        if !references.is_exact() {
            return None;
        }

        references
            .targets
            .first()
            .expect("exact borrow has one target")
            .observation_path()
    }

    pub(in crate::analysis::storage_flow) fn entry_reference_at(
        &mut self,
        reference: Place,
        layer: usize,
        location: Target,
        ty: Option<TypeId>,
        kind: bray_symbols::DependencyReferenceKind,
    ) {
        let target = Target {
            origin: Origin::Entry {
                reference,
                layer,
                kind,
                projections: std::sync::Arc::from([]),
            },
            previous: false,
        };

        self.contents.entry(target.clone()).or_default().storage_type = ty;

        Arc::make_mut(&mut self.values).insert(location, AddressValue::one(target).into());
    }

    pub(in crate::analysis::storage_flow) fn has_value(&self, target: &Target) -> bool {
        storage_subtree(&self.values, target).any(|(_, value)| {
            value.reference().is_some()
                || value.owned_backing().is_some()
                || value.whole_sources().is_some()
                || value.report_dependencies().is_some()
        }) || storage_subtree(&self.contents, target).any(|(candidate, _)| {
            candidate.projections()[target.projections().len()..].contains(&StorageProjection::UninitPayload)
        })
    }

    pub(in crate::analysis::storage_flow) fn begin_entry_borrow(
        &mut self,
        capability: BorrowCapabilityId,
        reference: Place,
        ty: TypeId,
    ) {
        let target = Target {
            origin: Origin::entry(reference.clone(), bray_symbols::DependencyReferenceKind::Borrow),
            previous: false,
        };

        self.contents.entry(target.clone()).or_default().storage_type = Some(ty);

        Arc::make_mut(&mut self.values).insert(
            Target::storage(reference),
            super::super::super::model::ValueBinding::borrowed(AddressValue::one(target.clone()), capability),
        );

        self.borrows.insert(
            capability,
            RetainedBorrow {
                address: AddressValue::one(target),
                ancestors: Default::default(),
            },
        );
    }

    pub(in crate::analysis::storage_flow) fn borrow_target(
        &self,
        capability: BorrowCapabilityId,
        ty: TypeId,
    ) -> Option<Target> {
        self.typed_target(self.borrow_address(capability)?, ty)
    }

    #[cfg(test)]
    pub(in crate::analysis::storage_flow) fn value_target(&self, location: &Target, ty: TypeId) -> Option<Target> {
        self.typed_target(self.values.get(location)?.address.as_ref()?, ty)
    }

    pub(in crate::analysis::storage_flow) fn captured_value_target(
        &self,
        binding: &super::super::super::model::ValueBinding,
        ty: TypeId,
    ) -> Option<Target> {
        self.typed_target(binding.reference()?, ty)
    }

    pub(in crate::analysis::storage_flow) fn declared_type(&self, target: &Target) -> Option<TypeId> {
        self.contents.get(target)?.storage_type
    }
}
