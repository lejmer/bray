use super::super::super::model::{AddressValue, Contents, Origin, Place, Retirement, State, Target, ValueBinding};
use bray_bound_tree::BoundExpressionId;
use bray_symbols::TypeId;
use std::sync::Arc;

impl State {
    pub(in crate::analysis::storage_flow) fn fresh(&mut self, slot: Place, allocation: BoundExpressionId) -> Target {
        let current = self.allocate_current(&slot, allocation);

        Arc::make_mut(&mut self.values).insert(Target::storage(slot), AddressValue::one(current.clone()).into());

        current
    }

    pub(in crate::analysis::storage_flow) fn acquire_owned_backing(
        &mut self,
        owner: Place,
        producer: BoundExpressionId,
    ) {
        let backing = self.allocate_current(&owner, producer);

        Arc::make_mut(&mut self.values)
            .entry(Target::storage(owner))
            .or_default()
            .attach_owned_backing(AddressValue::one(backing));
    }

    pub(in crate::analysis::storage_flow) fn declare_entry_backing(&mut self, owner: Target, ty: TypeId) {
        if self.values.get(&owner).is_some_and(|value| value.owned_backing().is_some()) {
            return;
        }

        let backing = owner.project(&[bray_bound_tree::StorageProjection::OwnedTarget]);

        if backing.is_exact() {
            let contents = self.contents.entry(backing.clone()).or_default();

            contents.storage_type = Some(ty);
            contents.observe_initialized(ty);
        }

        Arc::make_mut(&mut self.values)
            .entry(owner)
            .or_default()
            .attach_owned_backing(AddressValue::one(backing));
    }

    pub(in crate::analysis::storage_flow) fn owned_backing(&self, owner: &Target) -> Option<&Target> {
        let backing = self.values.get(owner)?.owned_backing()?;

        backing.is_exact().then(|| backing.targets.first()).flatten()
    }

    pub(in crate::analysis::storage_flow) fn stage_owned_backing(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        owner: Target,
        produced: Place,
        initialized: Option<TypeId>,
        allocated: bool,
    ) -> Option<Target> {
        let backing = Target {
            previous: false,
            origin: if allocated {
                Origin::Allocation {
                    allocation: produced,
                    projections: [].into(),
                    staged: true,
                }
            } else {
                Origin::Returned {
                    reference: produced,
                    projections: [].into(),
                    staged: true,
                }
            },
        };

        let pending = self.pending.entry(call).or_default();
        let value = pending.values.entry(owner).or_default();

        if value.is_no_payload() || value.owned_backing().is_some() {
            return None;
        }

        value.attach_owned_backing(AddressValue::one(backing.clone()));

        if let Origin::Returned { reference, .. } = &backing.origin {
            pending
                .returned_inputs
                .entry(reference.clone())
                .or_insert_with(AddressValue::unknown);
        }

        let contents = pending.payloads.entry(backing.clone()).or_default();

        contents.allocations.extend(call.expression());

        if let Some(ty) = initialized {
            contents.storage_type = Some(ty);
            contents.record_write(ty);
        }

        Some(backing)
    }

    pub(in crate::analysis::storage_flow) fn allocate_current(
        &mut self,
        slot: &Place,
        allocation: BoundExpressionId,
    ) -> Target {
        // A new execution cannot equate old aliases with this incarnation.
        let current = Target {
            origin: Origin::Allocation {
                allocation: slot.clone(),
                projections: [].into(),
                staged: false,
            },
            previous: false,
        };

        self.retire_region(&current, Retirement::Producer);

        let mut contents = Contents::default();

        contents.allocations.insert(allocation);

        self.contents.insert(current.clone(), contents);

        current
    }

    pub(in crate::analysis::storage_flow) fn stage_allocation_reference(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        destination: Target,
        allocation: Place,
        projections: &[bray_bound_tree::StorageProjection],
        provenance: bray_symbols::DependencyReferenceProvenance,
    ) {
        let target = Target {
            previous: false,
            origin: Origin::Allocation { allocation, projections: [].into(), staged: true },
        };

        let pending = self.pending.entry(call).or_default();

        pending
            .payloads
            .entry(target.clone())
            .or_default()
            .allocations
            .extend(call.expression());

        let mut address = AddressValue::one(target.project(projections));
        let binding = pending.values.entry(destination).or_default();

        if provenance == bray_symbols::DependencyReferenceProvenance::InputRegions {
            if let Some(actual) = binding.address.take() {
                address.merge(&actual);
            }

            address.bound();

            binding.address_bounds.get_or_insert_with(AddressValue::default).merge(&address);
        } else {
            binding.produced_address().merge(&address);
        }
    }

    pub(in crate::analysis::storage_flow) fn uninit(&mut self, target: Target, element: TypeId) {
        self.retire(&target);

        let mut contents = Contents::default();

        contents.storage_type = Some(element);

        self.contents.insert(target, contents);
    }

    fn owned_value(
        &self,
        owner: &Target,
        pointer: bray_bound_tree::StorageProjection,
    ) -> Option<std::borrow::Cow<'_, ValueBinding>> {
        self.values
            .get(owner)
            .filter(|value| owner.is_exact() && !owner.previous && value.is_no_payload())
            .map(std::borrow::Cow::Borrowed)
            .or_else(|| self.reached_route_binding(&owner.project(&[pointer]), None))
    }

    pub(in crate::analysis::storage_flow) fn declare_owned_buffer(
        &mut self,
        owner: Target,
        pointer: Target,
        element: TypeId,
    ) {
        if [&owner, &pointer]
            .into_iter()
            .any(|slot| self.values.get(slot).is_some_and(ValueBinding::is_no_payload))
        {
            return;
        }

        if self.values.get(&pointer).is_some_and(|value| value.reference().is_some()) {
            return;
        }

        // A complete owning descriptor supplies a region, not a fresh allocation.
        // Later moves retain this pointer record without deriving another origin.
        let backing = owner.project(&[bray_bound_tree::StorageProjection::OwnedTarget]);

        let declared = self
            .contents
            .entry(backing.clone())
            .or_default()
            .storage_type
            .get_or_insert(element);

        assert_eq!(*declared, element, "an owned buffer keeps its declared backing element type");

        *Arc::make_mut(&mut self.values).entry(pointer).or_default().produced_address() = AddressValue::one(backing);
    }

    pub(in crate::analysis::storage_flow) fn owned_regions(
        &self,
        owner: &Target,
        pointer: bray_bound_tree::StorageProjection,
    ) -> Option<Vec<Target>> {
        let value = self.owned_value(owner, pointer)?;

        if value.is_no_payload() {
            Some(Vec::new())
        } else {
            value.reference()?.regions()
        }
    }

    pub(in crate::analysis::storage_flow) fn owned_mutation_targets(
        &self,
        owner: &super::super::super::MutationTarget,
        pointer: bray_bound_tree::StorageProjection,
    ) -> Option<Vec<super::super::super::MutationTarget>> {
        let value = match &owner.address {
            Some(address) => self.owned_value(address, pointer),
            None => self
                .values
                .get(&owner.footprint().project(&[pointer]))
                .filter(|value| value.reference().is_some())
                .map(std::borrow::Cow::Borrowed),
        }?;

        let mut targets = value.mutation_targets()?;

        if owner.address.is_none() {
            for target in &mut targets {
                target.address = None;
            }
        }

        Some(targets)
    }

    pub(in crate::analysis::storage_flow) fn owned_region(
        &mut self,
        owners: &[Target],
        destination: Target,
        ty: TypeId,
        pointer: bray_bound_tree::StorageProjection,
        inexact: bool,
    ) {
        let mut references = AddressValue::default();

        if inexact {
            references.bound();
        }

        for owner in owners {
            let value = self.owned_value(owner, pointer);
            let value = value.as_deref();

            if value.is_some_and(ValueBinding::is_no_payload) {
                continue;
            }

            if let Some(owned) = value.and_then(ValueBinding::reference) {
                references.merge(owned);
            } else {
                references.forget_value();
            }
        }

        for target in &references.targets {
            self.contents.entry(target.clone()).or_default().storage_type.get_or_insert(ty);
        }

        Arc::make_mut(&mut self.values).insert(destination, references.into());
    }
}
