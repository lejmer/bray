use super::super::super::model::{AddressValue, Contents, Origin, Place, State, Target, Transfer, ValueBinding};
use bray_symbols::TypeId;

impl State {
    /// Returned bounds of the current or of retired evaluations.
    const fn returned_bounds(&self, previous: bool) -> &std::collections::BTreeMap<Place, AddressValue> {
        if previous {
            &self.retired_returned_inputs
        } else {
            &self.returned_inputs
        }
    }

    #[track_caller]
    pub(in crate::analysis::storage_flow::memory::references) fn returned_reference_bounds(
        &self,
        reference: &Place,
        previous: bool,
    ) -> &AddressValue {
        let Some(bounds) = self.returned_bounds(previous).get(reference) else {
            panic!("returned reference {reference:?} (previous={previous}) has no complete input-region bound");
        };

        bounds
    }

    pub(in crate::analysis::storage_flow) fn actual_borrow_choices(
        &self,
        target: &Target,
        staged: Option<(&Transfer, &Target)>,
    ) -> Option<Vec<Target>> {
        if !self.current_route_target(target, staged) {
            return None;
        }

        let Origin::Returned { projections, .. } = &target.origin else {
            return Some(vec![target.clone()]);
        };

        let bounds = self.route_returned_bounds(target, staged)?;

        if !Place::inline_projections(projections) || !bounds.has_values() || bounds.targets.is_empty() {
            return None;
        }

        bounds
            .targets
            .iter()
            .map(|choice| {
                (self.current_route_target(choice, staged) && !matches!(choice.origin, Origin::Returned { .. }))
                    .then(|| choice.project(projections))
            })
            .collect()
    }

    pub(in crate::analysis::storage_flow::memory::references) fn route_returned_bounds<'a>(
        &'a self,
        target: &Target,
        staged: Option<(&'a Transfer, &Target)>,
    ) -> Option<&'a AddressValue> {
        let Origin::Returned { reference, staged: private, .. } = &target.origin else {
            return None;
        };

        if *private {
            staged?.0.returned_inputs.get(reference)
        } else {
            self.returned_bounds(target.previous).get(reference)
        }
    }

    pub(in crate::analysis::storage_flow::memory::references) fn forwarded_reference_contents(
        &self,
        location: &Target,
        staged: Option<(&Transfer, &Target)>,
    ) -> Option<AddressValue> {
        if location.previous || !location.is_exact() {
            return None;
        }

        let Origin::Returned { projections, .. } = &location.origin else {
            return None;
        };

        if projections.is_empty() || !Place::inline_projections(projections) {
            return None;
        }

        let parent = location.prefix(0);

        let bounds = self.route_returned_bounds(location, staged)?;

        if !bounds.has_values() || bounds.targets.is_empty() {
            return None;
        }

        let ty = self.route_declared_type(&parent, staged)?;

        let mut addresses = bounds.targets.iter().map(|target| {
            if !self.current_route_target(target, staged) || self.route_declared_type(target, staged) != Some(ty) {
                return None;
            }

            self.direct_route_binding(&target.project(projections), staged)?
                .address
                .as_ref()
                .filter(|value| !value.is_unknown() && !value.is_displaced())
        });

        let first = addresses.next().flatten()?;
        let mut contents = first.clone();

        for address in addresses {
            let address = address?;

            if address != first {
                contents.merge(address);
                contents.bound();
            }
        }

        Some(contents)
    }

    fn direct_route_binding<'a>(
        &'a self,
        target: &Target,
        staged: Option<(&'a Transfer, &Target)>,
    ) -> Option<&'a ValueBinding> {
        if let Some((transfer, root)) = staged {
            transfer
                .values
                .get(target)
                .or_else(|| (!Self::staged_target(root, target)).then(|| self.values.get(target)).flatten())
        } else {
            self.values.get(target)
        }
    }

    pub(in crate::analysis::storage_flow::memory::references) fn route_declared_type(
        &self,
        target: &Target,
        staged: Option<(&Transfer, &Target)>,
    ) -> Option<TypeId> {
        self.route_contents(target, staged)?.storage_type
    }

    fn route_contents<'a>(&'a self, target: &Target, staged: Option<(&'a Transfer, &Target)>) -> Option<&'a Contents> {
        if let Some((transfer, root)) = staged {
            if let Some(contents) = transfer.payloads.get(target) {
                return Some(contents);
            }

            if Self::staged_target(root, target) {
                return None;
            }
        }

        self.contents.get(target)
    }

    fn current_route_target(&self, target: &Target, staged: Option<(&Transfer, &Target)>) -> bool {
        !target.previous
            && target.is_exact()
            && self
                .route_contents(target, staged)
                .is_none_or(|contents| contents.invalidations.is_empty())
            && target.allocation_region().is_none_or(|allocation| {
                self.route_contents(&allocation, staged)
                    .is_none_or(|contents| contents.invalidations.is_empty())
            })
    }

    fn staged_target(root: &Target, target: &Target) -> bool {
        root.contains_storage(target) || target.is_staged()
    }

    pub(in crate::analysis::storage_flow::memory::references) fn reached_route_binding<'a>(
        &'a self,
        target: &Target,
        staged: Option<(&'a Transfer, &Target)>,
    ) -> Option<std::borrow::Cow<'a, ValueBinding>> {
        self.direct_route_binding(target, staged)
            .map(std::borrow::Cow::Borrowed)
            .or_else(|| {
                self.forwarded_reference_contents(target, staged)
                    .map(|address| std::borrow::Cow::Owned(address.into()))
            })
    }
}
