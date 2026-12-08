use super::super::super::model::{Origin, Place, Retirement, State, Target};
use super::super::slots::take_subtree;
use bray_bound_tree::StorageIdentityId;
use std::sync::Arc;

impl State {
    pub(in crate::analysis::storage_flow::memory::references) fn retire(&mut self, current: &Target) {
        self.retire_region(current, Retirement::Storage);
    }

    pub(in crate::analysis::storage_flow::memory) fn retire_region(
        &mut self,
        current: &Target,
        retirement: Retirement,
    ) {
        if current.previous || current.is_staged() {
            return;
        }

        // A projected view can survive as a historical alias while other parts
        // of the returned region still belong to the current incarnation.
        let has_returned_region = if let Origin::Returned { reference, projections, .. } = &current.origin {
            let bounds = if projections.is_empty() && retirement == Retirement::Producer {
                self.returned_inputs.remove(reference)
            } else {
                self.returned_inputs.get(reference).cloned()
            };

            // First publication has no prior evaluation for retained captures to retire.
            let Some(bounds) = bounds else {
                return;
            };

            self.retired_returned_inputs
                .entry(reference.clone())
                .or_default()
                .merge(&bounds);

            true
        } else {
            // Returned bounds are flattened to their original input regions at publication.
            for bounds in self
                .returned_inputs
                .values_mut()
                .chain(self.retired_returned_inputs.values_mut())
            {
                bounds.retire(current, retirement);
            }

            false
        };

        self.retirements.insert((current.clone(), retirement));

        for destination in self.assignment_destinations.values_mut() {
            destination.retire(current, retirement);
        }

        if !has_returned_region
            && !self
                .contents
                .range(current.clone()..)
                .take_while(|(target, _)| current.contains(target))
                .any(|(target, _)| retirement.contains(current, target))
            && !self
                .values
                .range(current.clone()..)
                .take_while(|(target, _)| current.contains(target))
                .any(|(target, value)| {
                    retirement.contains(current, target)
                        && (value.whole_sources().is_some()
                            || value.report_dependencies().is_some()
                            || value.dependency_support().is_some())
                })
        {
            return;
        }

        for value in Arc::make_mut(&mut self.values).values_mut() {
            value.retire_references(current, retirement);
        }

        for references in self.borrows.values_mut() {
            references.retire(current, retirement);
        }

        for transfer in self.pending.values_mut() {
            transfer.retire_dependencies(current, retirement);
        }

        let values = take_subtree(Arc::make_mut(&mut self.values), current, retirement).collect::<Vec<_>>();

        for (target, value) in values {
            self.remember_retired_value(target, value);
        }

        let contents = take_subtree(&mut self.contents, current, retirement).collect::<Vec<_>>();

        for (target, contents) in contents {
            self.remember_retired_contents(target, contents);
        }
    }

    pub(in crate::analysis::storage_flow) fn begin(&mut self, identity: StorageIdentityId) {
        // Descriptor storage ends independently of separately allocated backing.
        self.retire(&Target::storage(Place::root(identity)));
    }
}
