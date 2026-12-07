use super::super::super::model::{AddressValue, Place, ReachedAccess, State, Target, Transfer};
use bray_bound_tree::BoundExpressionId;
use std::sync::Arc;

impl State {
    pub(in crate::analysis::storage_flow) fn capture_assignment_destination(
        &mut self,
        assignment: BoundExpressionId,
        destination: Option<ReachedAccess>,
    ) {
        let destination = destination.unwrap_or_else(|| ReachedAccess { address: AddressValue::unknown(), loan: None });

        self.assignment_destinations.insert(assignment, destination);
    }

    pub(in crate::analysis::storage_flow) fn assignment_destination(
        &self,
        assignment: BoundExpressionId,
    ) -> Option<&ReachedAccess> {
        self.assignment_destinations.get(&assignment)
    }

    pub(in crate::analysis::storage_flow) fn finish_assignment(&mut self, assignment: BoundExpressionId) {
        self.assignment_destinations.remove(&assignment);
    }

    pub(in crate::analysis::storage_flow) fn begin_transition(&mut self, call: bray_bound_tree::BoundExecutionSite) {
        self.stage_transition(call, Transfer::default());
    }

    pub(in crate::analysis::storage_flow) fn stage_transition(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        transition: Transfer,
    ) {
        self.pending.insert(call, transition);
    }

    pub(in crate::analysis::storage_flow) fn take_transition(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
    ) -> Option<Transfer> {
        self.pending.remove(&call)
    }

    #[cfg(test)]
    pub(in crate::analysis::storage_flow) fn stage_slot(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        source: &Place,
        destination: Place,
    ) {
        self.stage_value(call, &Target::storage(source.clone()), Target::storage(destination));
    }

    pub(in crate::analysis::storage_flow) fn capture_inputs<'capture>(
        &mut self,
        destination: Place,
        captures: impl IntoIterator<Item = &'capture bray_bound_tree::StorageCapturedValue>,
    ) {
        // Opaque frames retain reachable inputs, without being references to those inputs.
        let value = Arc::make_mut(&mut self.values).entry(Target::storage(destination)).or_default();

        value.capture_inputs([]);

        for capture in captures {
            value.capture_inputs(capture.carried_regions());

            for support in capture.dependency_support() {
                value.include_dependency_support(support);
            }
        }
    }

    pub(in crate::analysis::storage_flow) fn capture_failure_effects(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        outcome: (bray_symbols::DependencyFailureKind, Option<usize>),
        effects: Arc<super::super::super::CapturedEffects>,
    ) {
        self.pending.entry(call).or_default().failure_effects.insert(outcome, effects);
    }

    pub(in crate::analysis::storage_flow) fn fail_transition(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        outcome: (bray_symbols::DependencyFailureKind, Option<usize>),
        keep_outputs: bool,
    ) -> Option<Arc<super::super::super::CapturedEffects>> {
        let mut effects = if keep_outputs {
            std::mem::take(&mut self.pending.get_mut(&call)?.failure_effects)
        } else {
            self.pending.remove(&call)?.failure_effects
        };

        if outcome.1.is_some() {
            return effects.remove(&outcome);
        }

        let mut prefixes = effects
            .into_iter()
            .filter_map(|((kind, _), effects)| (kind == outcome.0).then_some(effects));

        let mut possible = prefixes.next()?;

        for prefix in prefixes {
            if possible != prefix {
                Arc::make_mut(&mut possible).merge(&prefix);
            }
        }

        Some(possible)
    }

    pub(in crate::analysis::storage_flow) fn weaken_transition(&mut self, call: bray_bound_tree::BoundExecutionSite) {
        self.pending
            .get_mut(&call)
            .expect("a weak assignment retains its captured transition")
            .weak_outputs = true;
    }

    pub(in crate::analysis::storage_flow) fn produce_transition(&mut self, call: bray_bound_tree::BoundExecutionSite) {
        if let Some(transfer) = self.pending.get_mut(&call).map(Transfer::take_outputs) {
            if transfer.weak_outputs {
                self.commit_weak_value(transfer);
                return;
            }

            self.commit_value(transfer, Some(call));
        }
    }

    pub(in crate::analysis::storage_flow) fn stage_cell_changes(
        &mut self,
        call: bray_bound_tree::BoundExecutionSite,
        effects: &[super::super::super::Effect],
    ) {
        let cells = self.checked_cell_changes(effects);

        if !cells.is_empty() {
            self.pending.entry(call).or_default().cell_changes.extend(cells);
        }
    }

    pub(in crate::analysis::storage_flow) fn checked_cell_changes(
        &self,
        effects: &[super::super::super::Effect],
    ) -> Vec<(Target, bray_symbols::DependencyMutationKind)> {
        let cells = effects
            .iter()
            .filter_map(super::super::super::Effect::cell_change)
            .collect::<Vec<_>>();

        cells
            .iter()
            .copied()
            .filter(|(target, kind)| {
                cells.iter().all(|(other, other_kind)| {
                    (other == target && other_kind == kind)
                        || self.target_relationship(target, other) == bray_bound_tree::StorageRelationship::Disjoint
                })
            })
            .map(|(target, kind)| (target.clone(), kind))
            .collect()
    }

    pub(in crate::analysis::storage_flow) fn complete_transition(&mut self, call: bray_bound_tree::BoundExecutionSite) {
        self.produce_transition(call);
        self.pending.remove(&call);
    }
}
