use super::super::super::model::{AddressValue, DependencyCompleteness, Place, State, Target, ValueBinding};
use bray_bound_tree::BorrowCapabilityId;
use bray_symbols::TypeId;

impl State {
    pub(in crate::analysis::storage_flow) fn stage_empty_reference(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        destination: Target,
    ) {
        // Empty alternatives contribute no target and cannot erase another origin.
        let binding = self.pending.entry(call).or_default().values.entry(destination).or_default();

        if binding.address.is_none()
            && let Some(bounds) = &mut binding.address_bounds
        {
            bounds.nullable = true;
        } else {
            binding.produced_address().nullable = true;
        }
    }

    pub(in crate::analysis::storage_flow) fn stage_unresolved_value<'a>(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        destination: Target,
        complete: bool,
        references: impl IntoIterator<Item = &'a [bray_bound_tree::StorageProjection]>,
    ) {
        // Unknown replacement carries no previous contents or reference bounds.
        // Incomplete generic layouts retain whole-value uncertainty separately.
        let root = self
            .pending
            .entry(call)
            .or_default()
            .values
            .entry(destination.clone())
            .or_default();

        root.make_present();

        root.completeness = if complete {
            DependencyCompleteness::Untracked
        } else {
            DependencyCompleteness::Partial
        };

        for path in references {
            self.stage_unknown(call, destination.project(path));
        }
    }

    pub(in crate::analysis::storage_flow) fn stage_unknown(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        destination: Target,
    ) {
        let pending = self.pending.entry(call).or_default();

        pending
            .values
            .entry(destination.clone())
            .or_default()
            .produced_address()
            .forget_value();

        for (_, contents) in pending
            .payloads
            .range_mut(destination.clone()..)
            .take_while(|(target, _)| destination.contains(target))
            .filter(|(target, _)| destination.contains_storage(target))
        {
            contents.clear_initialization();
        }
    }

    pub(in crate::analysis::storage_flow) fn stage_borrow(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        source: BorrowCapabilityId,
        destination: Target,
    ) {
        let Some(references) = self.borrow_address(source).cloned() else {
            return;
        };

        self.pending
            .entry(call)
            .or_default()
            .values
            .entry(destination)
            .or_default()
            .include_value(&ValueBinding::borrowed(references, source));
    }

    pub(in crate::analysis::storage_flow) fn stage_address(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        source: Target,
        destination: Target,
        reference: &bray_bound_tree::BoundCallReference,
    ) {
        let relation = reference.relation();

        let ty = reference
            .addressed_type()
            .expect("address formation retains its checked target type");

        if relation.kind() == bray_symbols::DependencyReferenceKind::Borrow
            && relation.provenance() == bray_symbols::DependencyReferenceProvenance::Alternatives
            && let Some(logical) = destination.storage_path().filter(|path| path.is_inline()).cloned()
            && let Some(choices) = self.actual_borrow_choices(&source, None)
        {
            let choices = self.register_borrow_choices(choices, ty);

            self.stage_bounded_reference(call, destination, logical, ty, choices);

            return;
        }

        let mut references = if relation.is_exact() {
            self.addressed_target(source, ty, relation.kind())
        } else {
            // A widened target bounds an allocation, not one declared cell.
            // Retain exposure without assigning the bound's view type to its storage.
            self.contents.entry(source.clone()).or_default().exposed |=
                relation.kind() == bray_symbols::DependencyReferenceKind::Address;

            AddressValue::one(source)
        };

        if !relation.is_exact() {
            references.bound();
        }

        self.pending
            .entry(call)
            .or_default()
            .values
            .entry(destination)
            .or_default()
            .produced_address()
            .merge(&references);
    }

    pub(in crate::analysis::storage_flow) fn stage_forwarded_reference(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        destination: Target,
        source: &super::super::Source,
        borrow_target: Option<TypeId>,
    ) {
        let mut captured = self.capture_source(source, &destination);

        if let Some(binding) = captured.values.get_mut(&destination) {
            let borrow = (|| {
                let ty = borrow_target?;
                let logical = destination.storage_path().filter(|path| path.is_inline())?;

                let address = binding
                    .address
                    .as_ref()
                    .filter(|address| address.has_values() && !address.targets.is_empty())?;

                let choices = address.targets.iter().try_fold(Vec::new(), |mut choices, candidate| {
                    choices.extend(self.actual_borrow_choices(candidate, None)?);

                    Some(choices)
                })?;

                Some((logical, ty, choices))
            })();

            if let Some((logical, ty, choices)) = borrow {
                let choices = self.register_borrow_choices(choices, ty);
                let forwarded = self.stage_returned_origin(call, logical.clone(), ty, choices);

                binding.address = Some(AddressValue::one(forwarded));
            } else if let Some(address) = binding.address.as_mut() {
                address.bound();
            }

            if let Some(bounds) = binding.address_bounds.as_mut() {
                bounds.bound();
            }
        }

        self.stage_captured_value(call, destination, captured);
    }

    fn register_borrow_choices(&mut self, choices: Vec<Target>, ty: TypeId) -> AddressValue {
        for choice in &choices {
            self.observe_addressed_target(choice, ty, bray_symbols::DependencyReferenceKind::Borrow);
        }

        AddressValue::from_targets(choices)
    }

    pub(in crate::analysis::storage_flow) fn stage_exposed_borrow(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        source: super::super::Source,
        destination: Target,
        exact: bool,
    ) {
        let reached = match source {
            super::super::Source::Value(slot) => {
                self.reached_route_binding(&slot, None).map(|value| value.exposed_address())
            }
            super::super::Source::Borrow(loan) => self
                .borrow_address(loan)
                .map(|address| ValueBinding::from(address.clone()).exposed_address()),
            super::super::Source::Captured(value) => value.binding().map(ValueBinding::exposed_address),
        };

        let Some(mut reached) = reached else {
            self.stage_unknown(call, destination);
            return;
        };

        if !exact {
            for address in reached.address.iter_mut().chain(reached.address_bounds.iter_mut()) {
                address.bound();
            }
        }

        self.pending
            .entry(call)
            .or_default()
            .values
            .entry(destination)
            .or_default()
            .include_value(&reached);
    }

    pub(in crate::analysis::storage_flow) fn point_at(
        &mut self,
        target: Target,
        destination: Place,
        ty: TypeId,
        kind: bray_symbols::DependencyReferenceKind,
    ) {
        self.point_at_addresses(AddressValue::one(target), destination, ty, kind);
    }

    pub(in crate::analysis::storage_flow) fn point_at_addresses(
        &mut self,
        references: AddressValue,
        destination: Place,
        ty: TypeId,
        kind: bray_symbols::DependencyReferenceKind,
    ) {
        if !references.is_unknown() {
            for target in &references.targets {
                self.observe_addressed_target(target, ty, kind);
            }
        }

        self.replace_value(destination, references.into());
    }
}
