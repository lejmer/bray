use super::super::super::model::{AddressValue, Origin, Place, Retirement, State, Target, Transfer, ValueBinding};
use bray_symbols::TypeId;
use std::sync::Arc;

impl State {
    pub(in crate::analysis::storage_flow) fn stage_returned_references<I: IntoIterator<Item = Target>>(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        references: impl IntoIterator<Item = (Place, TypeId)>,
        opaque_inputs: impl FnOnce(&Self) -> I,
    ) {
        // Established pointer values and known absence need no symbolic result.
        // Preserve displacement as well as exact identity. Opaque values receive
        // region bounds without asserting an input address.
        let references = references
            .into_iter()
            .filter_map(|(destination, ty)| {
                let binding = self
                    .pending
                    .get(&call)
                    .and_then(|pending| pending.values.get(&Target::storage(destination.clone())));

                if binding.is_some_and(ValueBinding::is_no_payload) {
                    return None;
                }

                let forwarded = binding.and_then(|value| value.address.as_ref());

                let bounded_allocation =
                    binding.and_then(|value| value.address_bounds.as_ref()).is_some_and(|bounds| {
                        bounds.targets.iter().any(|target| {
                            target.origin.is_backing_region() || matches!(target.origin, Origin::Allocation { .. })
                        })
                    });

                if bounded_allocation
                    || forwarded.is_some_and(|references| {
                        let owning_region = references.is_bounded()
                            && references.targets.iter().any(|target| {
                                target.origin.is_backing_region() || matches!(target.origin, Origin::Allocation { .. })
                            });

                        !references.is_unknown()
                            && (references.is_displaced() || !references.is_bounded() || owning_region)
                    })
                {
                    return None;
                }

                Some((
                    destination,
                    ty,
                    binding.and_then(|value| value.reference_regions()),
                    forwarded.is_some_and(AddressValue::has_empty_alternative),
                ))
            })
            .collect::<Vec<_>>();

        let opaque_bounds = references
            .iter()
            .any(|(_, _, bounds, _)| bounds.is_none())
            .then(|| self.unbounded_reference_regions(self.transitive_regions(opaque_inputs(self), |_, _| true).0));

        for (destination, ty, forwarded, nullable) in references {
            let bounds = match forwarded {
                Some(regions) => {
                    let root = Target::storage(Place::root(destination.root));

                    self.expand_returned_regions(regions, self.pending.get(&call).map(|transfer| (transfer, &root)))
                }
                None => {
                    // Each output retains independent bounds across later joins and retirement.
                    opaque_bounds
                        .as_ref()
                        .expect("opaque results prepare their input bounds")
                        .clone()
                }
            };

            if let Some(pending) = self.pending.get_mut(&call)
                && let Some(value) = pending.values.get_mut(&Target::storage(destination.clone()))
            {
                value.clear_address();
            }

            self.stage_bounded_reference(call, Target::storage(destination.clone()), destination.clone(), ty, bounds);

            if nullable {
                self.stage_empty_reference(call, Target::storage(destination));
            }
        }
    }

    fn expand_returned_regions(
        &self,
        regions: impl IntoIterator<Item = Target>,
        staged: Option<(&Transfer, &Target)>,
    ) -> AddressValue {
        let mut bounds = AddressValue::default();

        for target in regions {
            match &target.origin {
                Origin::Returned { projections, .. } => {
                    let returned = self
                        .route_returned_bounds(&target, staged)
                        .expect("a reached returned target retains its producing bounds");

                    if returned.has_values() {
                        if let Some(choices) = self.actual_borrow_choices(&target, staged) {
                            bounds.targets.extend(choices);
                        } else {
                            bounds.merge(returned);
                            bounds.forget_value();
                        }
                    } else {
                        bounds.merge(returned);
                    }

                    if target.previous || projections.contains(&bray_bound_tree::StorageProjection::OwnedTarget) {
                        bounds.forget_value();
                    }
                }
                _ => {
                    bounds.targets.insert(target);
                }
            }
        }

        bounds.bound();

        bounds
    }

    fn unbounded_reference_regions(&self, inputs: impl IntoIterator<Item = Target>) -> AddressValue {
        // An external result can reach inline storage already published at its
        // introduction. Later publication cannot change an older reference's origins.
        let exposed = self
            .contents
            .iter()
            .filter(|(target, contents)| {
                !target.previous
                    && contents.escaped
                    && target.storage_path().is_some_and(|path| self.is_owned_inline_storage(path))
            })
            .map(|(target, _)| target.clone());

        let mut bounds = self.expand_returned_regions(inputs.into_iter().chain(exposed), None);

        bounds.forget_value();

        bounds
    }

    pub(in crate::analysis::storage_flow) fn stage_returned_reference(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        destination: Target,
        reference: Place,
        ty: TypeId,
        inputs: impl IntoIterator<Item = Target>,
    ) {
        // Expand symbolic addresses before storing their established input regions.
        // Repeated writes can otherwise make an output its own region bound.
        let bounds = self.unbounded_reference_regions(inputs);

        self.stage_bounded_reference(call, destination, reference, ty, bounds);
    }

    pub(in crate::analysis::storage_flow) fn stage_unresolved_backing_reference(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        destination: Target,
    ) {
        let mut backing = AddressValue::one(Target { previous: false, origin: Origin::BackingRegion });

        // The route identifies the backing domain. There is no reached cell.
        backing.bound();

        self.pending
            .entry(call)
            .or_default()
            .values
            .entry(destination)
            .or_default()
            .produced_address()
            .merge(&backing);
    }

    pub(in crate::analysis::storage_flow) fn stage_reference_regions(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        destination: Target,
        reference: Option<&Place>,
        ty: TypeId,
        inputs: impl IntoIterator<Item = Target>,
    ) {
        if let Some(parent) = super::super::slots::selector_parent(&destination) {
            let affected = super::super::slots::selected_subtree(&self.values, &destination)
                .map(|(slot, _)| slot.clone())
                .collect::<Vec<_>>();

            let affected_payloads = super::super::slots::selected_subtree(&self.contents, &destination)
                .map(|(slot, _)| slot.clone())
                .collect::<Vec<_>>();

            let exact = self
                .pending
                .get(&call)
                .into_iter()
                .flat_map(|pending| pending.values.iter())
                .filter(|(_, value)| value.reference().is_some_and(AddressValue::is_exact))
                .map(|(slot, _)| slot.clone())
                .collect::<std::collections::BTreeSet<_>>();

            let established_payloads = self
                .pending
                .get(&call)
                .into_iter()
                .flat_map(|pending| pending.payloads.keys())
                .cloned()
                .collect::<std::collections::BTreeSet<_>>();

            self.stage_preserved_subtree(call, &parent);

            let pending = self.pending.get_mut(&call).expect("preserved selection stages its transition");

            for slot in affected {
                if !exact.contains(&slot)
                    && let Some(references) = pending.values.get_mut(&slot).and_then(|value| value.address.as_mut())
                {
                    references.bound();
                }
            }

            for slot in affected_payloads {
                if !established_payloads.contains(&slot)
                    && let Some(contents) = pending.payloads.get_mut(&slot)
                {
                    contents.clear_initialization();
                }
            }
        }

        let bounds = self.expand_returned_regions(inputs, None);

        if let Some(reference) = reference {
            self.stage_bounded_reference(call, destination, reference.clone(), ty, bounds);
        } else {
            self.pending
                .entry(call)
                .or_default()
                .values
                .entry(destination)
                .or_default()
                .produced_address()
                .merge(&bounds);
        }
    }

    pub(in crate::analysis::storage_flow) fn observe_reference(
        &mut self,
        destination: Target,
        reference: Place,
        ty: TypeId,
        inputs: impl IntoIterator<Item = Target>,
    ) {
        if self.values.get(&destination).is_some_and(ValueBinding::is_no_payload) {
            return;
        }

        if let Some(contents) = self.forwarded_reference_contents(&destination, None) {
            *Arc::make_mut(&mut self.values)
                .entry(destination)
                .or_default()
                .produced_address() = contents;

            return;
        }

        let bounds = self.unbounded_reference_regions(inputs);
        let target = Self::returned_reference(reference.clone(), false);

        // A new read after replacement must not equal a pointer retained from the old value.
        self.retire_region(&target, Retirement::Producer);
        self.returned_inputs.insert(reference, bounds);

        self.contents.entry(target.clone()).or_default().storage_type = Some(ty);

        *Arc::make_mut(&mut self.values)
            .entry(destination)
            .or_default()
            .produced_address() = AddressValue::one(target);
    }

    fn returned_reference(reference: Place, staged: bool) -> Target {
        Target {
            previous: false,
            origin: Origin::Returned { reference, projections: Arc::from([]), staged },
        }
    }

    pub(super) fn stage_bounded_reference(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        destination: Target,
        reference: Place,
        ty: TypeId,
        bounds: AddressValue,
    ) {
        let target = self.stage_returned_origin(call, reference, ty, bounds);

        self.pending
            .entry(call)
            .or_default()
            .values
            .entry(destination)
            .or_default()
            .produced_address()
            .merge(&AddressValue::one(target));
    }

    pub(super) fn stage_returned_origin(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        reference: Place,
        ty: TypeId,
        bounds: AddressValue,
    ) -> Target {
        let target = Self::returned_reference(reference.clone(), true);

        self.pending
            .entry(call)
            .or_default()
            .returned_inputs
            .entry(reference)
            .or_default()
            .merge(&bounds);

        self.pending
            .entry(call)
            .or_default()
            .payloads
            .entry(target.clone())
            .or_default()
            .storage_type = Some(ty);

        target
    }

    #[cfg(test)]
    pub(in crate::analysis::storage_flow) fn bound_staged_reference(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        destination: &Target,
    ) {
        if let Some(references) = self
            .pending
            .get_mut(&call)
            .and_then(|pending| pending.values.get_mut(destination))
            .and_then(|value| value.address.as_mut())
        {
            references.bound();
        }
    }
}
