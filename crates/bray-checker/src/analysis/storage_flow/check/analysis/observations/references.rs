use crate::analysis::storage_flow::memory::Effect;
use std::collections::BTreeMap;

use bray_bound_tree::{StorageInvalidation, StorageObservedTarget, StoragePath};

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Source, Target};
use crate::analysis::storage_flow::model::StorageFlowState;

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    #[expect(
        clippy::too_many_arguments,
        reason = "reference observation keeps memory state, effects, invalidation and replacement identity explicit"
    )]
    pub(in crate::analysis::storage_flow::check::analysis) fn reference_observation(
        &self,
        memory: &crate::analysis::storage_flow::memory::State,
        effects: &[Effect],
        invalidation: &mut StorageInvalidation,
        access: bray_bound_tree::StorageAccessId,
        (observed, pointee): (StoragePath, bray_symbols::TypeId),
        reference: &Source,
        replaced: bool,
    ) {
        let StorageInvalidation::Observed { accesses, snapshots, .. } = invalidation else {
            return;
        };

        let Some(targets) = reference.targets(memory) else {
            return;
        };

        let [target] = targets.as_slice() else {
            return;
        };

        if !replaced
            && !effects
                .iter()
                .filter_map(Effect::mutation)
                .any(|(changed, _)| target.contains(changed))
        {
            return;
        }

        // A preserved reference observes the target's updated components. Replacing
        // its whole snapshot would also revoke evidence about untouched siblings.
        // The target effects above already identify every changed component.
        if replaced {
            let paths = accesses.entry(access).or_default();

            if !paths.contains(&observed) {
                paths.push(observed.clone());
            }
        }

        snapshots.insert(observed, StorageObservedTarget::borrowed(target.clone(), pointee));
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn complete_reference_footprint(
        &self,
        state: &StorageFlowState,
        root: &StoragePath,
        observations: &mut BTreeMap<StoragePath, StorageObservedTarget>,
    ) {
        for (path, ty) in self.input.footprint.references_below(root) {
            let Some(pointee) = crate::representation::borrow_target_type(self.request.semantic_values(), ty) else {
                continue;
            };

            if state.no_payload_paths(path.root).any(|absent| absent.contains(path)) {
                continue;
            }

            let Some(targets) = state.memory.value_targets(&Target::storage(path.clone())) else {
                continue;
            };

            let Some(target) = state.memory.unique_effect_origin(&targets) else {
                continue;
            };

            observations.insert(path.clone(), StorageObservedTarget::borrowed(target, pointee));
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn completed_references(
        &mut self,
        state: &StorageFlowState,
        operation: crate::analysis::model::AnalysisOperationKind,
    ) -> Option<bray_bound_tree::StorageCompletion> {
        use crate::analysis::model::{AnalysisCallPhase, AnalysisOperationKind};

        let occurrence = operation.occurrence();
        let contracts = self.dependencies.calls().get(&occurrence);

        if !matches!(
            operation,
            AnalysisOperationKind::Call { phase: AnalysisCallPhase::Completion, .. }
                | AnalysisOperationKind::Result {
                    phase: crate::analysis::model::AnalysisResultPhase::Completion,
                    ..
                }
        ) && self.execution.single_phase_invocation(operation).is_none()
        {
            return None;
        }

        let mut observations = BTreeMap::new();

        let entry = state
            .execution
            .as_ref()
            .and_then(|execution| execution.admitted_call(occurrence));

        // Read the current referent through the descriptor admitted at input evaluation.
        for (subject, ty, _) in contracts.into_iter().flat_map(|call| call.storage().subjects()) {
            let Some(pointee) = crate::representation::borrow_target_type(self.request.semantic_values(), ty) else {
                continue;
            };

            let Some(observed) = self.invocation_logical_path(occurrence, subject) else {
                continue;
            };

            let Some(sources) = self.admitted_reference_sources(state, occurrence, entry, subject) else {
                continue;
            };

            let [source] = sources.as_slice() else {
                continue;
            };

            let Some(targets) = source.targets(&state.memory) else {
                continue;
            };

            let [target] = targets.as_slice() else {
                continue;
            };

            if !target.is_exact() {
                continue;
            }

            observations.insert(observed, StorageObservedTarget::borrowed(target.clone(), pointee));
        }

        if let Some(entry) = entry {
            for ordinal in entry.input_borrow_kinds.keys() {
                let Some(root) = entry
                    .argument_storage(*ordinal)
                    .and_then(bray_bound_tree::StorageCapturedValue::known_address)
                    .and_then(Target::storage_path)
                else {
                    continue;
                };

                self.complete_reference_footprint(state, root, &mut observations);
            }
        }

        if let Some(result) = self.invocation_result(occurrence) {
            self.complete_reference_footprint(state, &result, &mut observations);
        }

        Some(bray_bound_tree::StorageCompletion::new(observations))
    }
}
