use std::collections::BTreeMap;

use bray_bound_tree::{StorageEffectRow, StorageInvalidation, StorageObservedTarget, StoragePath};
use bray_symbols::{DependencyFailureKind, DependencyMutationKind, DependencyStorageEffect, DependencySubject};

use super::super::core::StorageFlowCollector;
use super::super::effect_rows::{EffectRows, SelectedEffectRows};
use crate::CheckerRequestContext;
use crate::analysis::model::AnalysisOperationKind;
use crate::analysis::storage_flow::memory::{Effect, EffectOutcomes, Target};
use crate::analysis::storage_flow::model::StorageFlowState;

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn record_operation_effects(
        &mut self,
        state: &mut StorageFlowState,
        kind: AnalysisOperationKind,
        call_effects: Option<&[Effect]>,
        local: &[Effect],
    ) {
        self.record_resolved_effects(&state.memory, local, Some(&mut state.effect_prefix));

        if let Some(effects) = call_effects {
            self.record_resolved_effects(&state.memory, effects, Some(&mut state.effect_prefix));
        } else if self.call_attempt(kind).is_some()
            || kind
                .explicit_attempt_expression()
                .is_some_and(|expression| self.memory.operation(expression).is_some())
        {
            self.record_effect(DependencyStorageEffect::Unknown, Some(&mut state.effect_prefix));
        }
    }

    #[expect(clippy::too_many_arguments, reason = "call observations use the reached referents and effects")]
    pub(in crate::analysis::storage_flow::check::analysis) fn operation_observations(
        &self,
        state: &StorageFlowState,
        kind: AnalysisOperationKind,
        returned_referents: BTreeMap<StoragePath, StorageObservedTarget>,
        local: &[Effect],
        effects: Option<&[Effect]>,
        roots: Option<&[Target]>,
        escaped: &std::collections::BTreeSet<Target>,
    ) -> Option<StorageInvalidation> {
        let mut observed = effects
            .map(|effects| {
                let mut invalidation =
                    self.resolved_observations(&state.memory, effects, roots.into_iter().flatten().cloned(), escaped);

                if invalidation.observation_transition() != bray_bound_tree::StorageObservationTransition::Unchanged
                    && let StorageInvalidation::Observed { snapshots, .. } = &mut invalidation
                {
                    // An unchanged descriptor exposes the new contents of exactly its reached referent.
                    snapshots.extend(returned_referents.into_iter().filter(|(_, observed)| {
                        effects
                            .iter()
                            .filter_map(Effect::mutation)
                            .any(|(changed, _)| observed.target.contains(changed))
                    }));
                }

                invalidation
            })
            .or_else(|| {
                roots.map(|roots| {
                    self.opaque_observations_with_escapes(
                        &state.memory,
                        (roots.iter().cloned(), false),
                        escaped,
                        &[],
                        false,
                    )
                })
            })
            .or_else(|| {
                kind.explicit_attempt_expression()
                    .is_some_and(|expression| self.memory.operation(expression).is_some())
                    .then(StorageInvalidation::unknown)
            });

        if local.is_empty() {
            return observed;
        }

        let local_observations = if local.iter().any(Effect::may_reach_all_inputs) {
            StorageInvalidation::unknown()
        } else {
            let transition = if local
                .iter()
                .all(|effect| matches!(effect.mutation(), Some((_, DependencyMutationKind::Consume))))
            {
                bray_bound_tree::StorageObservationTransition::Transfer
            } else {
                bray_bound_tree::StorageObservationTransition::Unknown
            };

            let targets = local.iter().filter_map(Effect::mutation).map(|(target, _)| target);

            self.target_observations(&state.memory, targets)
                .with_observation_transition(transition)
        };

        if let Some(observed) = &mut observed {
            observed.merge(&local_observations);
        } else {
            observed = Some(local_observations);
        }

        observed
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn apply_call_effects(
        &mut self,
        state: &mut StorageFlowState,
        kind: AnalysisOperationKind,
        call_effects: Option<&[Effect]>,
        invalidation: Option<&StorageInvalidation>,
    ) {
        if self.call_attempt(kind).is_some()
            && kind.occurrence().expression().is_some_and(|expression| {
                !matches!(kind.occurrence(), bray_bound_tree::BoundExecutionSite::Node(_))
                    || self
                        .memory
                        .operation(expression)
                        .is_none_or(|operation| crate::memory::execution::commits_buffer_cleanup(operation.kind()))
            })
        {
            let occurrence = kind.occurrence();

            if let Some(effects) = call_effects {
                self.check_raw_retirements(state, occurrence, effects);
            }

            if let Some(invalidation) = invalidation {
                state.memory.apply_effects(call_effects, invalidation, occurrence);
            }
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn call_effects(
        &self,
        state: &crate::analysis::storage_flow::model::StorageFlowState,
        execution: &crate::analysis::guarantee::ExecutionState,
        occurrence: bray_bound_tree::BoundExecutionSite,
        effects: &[DependencyStorageEffect],
    ) -> Vec<Effect> {
        let contract = &self.dependencies.calls()[&occurrence];
        let storage = contract.storage();
        let entry = execution.admitted_call(occurrence);
        let result = self.invocation_result(occurrence).map(Target::storage);

        self.resolve_effects(
            &state.memory,
            storage,
            (effects, entry, result.as_ref().map(|result| (occurrence, result))),
            || entry?.argument_regions(contract.input_count()),
            |subject, path, indirect| {
                let values = self.request.semantic_values();
                let root = subject.subject_root();

                if root.is_static() {
                    let start = path.map_or_else(
                        || self.static_location(subject),
                        |_| self.static_location(&DependencySubject::root(root)),
                    )?;

                    return state.memory.reference_effect_targets(values, start, path, indirect);
                }

                if root == bray_symbols::DependencySubjectRoot::Result {
                    return None;
                }

                let path = self.invocation_reference_path(occurrence, root, path?)?;

                if indirect || !path.steps().is_empty() {
                    let captured = self.execution.invocation_capture(entry?, occurrence, root)?;

                    return state.memory.captured_effect_targets(values, captured, &path, indirect);
                }

                let slot = self.invocation_place(occurrence, root)?;
                let target = Target::storage(slot).project(path.projections());

                Some(vec![bray_bound_tree::StorageMutationTarget::location(target)])
            },
            |subject, path, ty, include_inline| {
                let root = subject.subject_root();
                let path = self.invocation_reference_path(occurrence, root, path)?;
                let captured = self.execution.invocation_capture(entry?, occurrence, root)?;

                state.memory.captured_cleanup_effects(
                    self.request.semantic_values(),
                    captured,
                    &path,
                    ty,
                    include_inline,
                )
            },
        )
    }

    pub(super) fn call_effect_outcomes<'outcome>(
        &self,
        state: &mut StorageFlowState,
        execution: &crate::analysis::guarantee::ExecutionState,
        occurrence: bray_bound_tree::BoundExecutionSite,
        contracts: &'outcome bray_bound_tree::BoundCallDependencyContracts,
        (admitted, pure): (&[(usize, &'outcome bray_symbols::CapturedValueOutcome)], bool),
        failure_prefixes: &mut EffectRows,
    ) -> EffectOutcomes {
        let mut selection = SelectedEffectRows::new(
            contracts.deferred_effect_outcomes().is_none() && admitted.len() != contracts.captured_values().len(),
        );

        selection.apply_pure_normal_bound(pure);

        let entry = execution.admitted_call(occurrence);
        let mut guard = self.execution.call_guard(entry, contracts.captured_values());
        let mut possible = |row, term| guard(row, None, term).is_some();

        for &(index, row) in admitted {
            selection.select_normal(index, row, false, &mut possible);
        }

        let failures = contracts.reports().failures();

        if failures.is_some() {
            let retained = DependencyFailureKind::ALL
                .into_iter()
                .flat_map(|kind| {
                    self.execution
                        .invocation_failure_rows(execution, occurrence, kind)
                        .flatten()
                        .map(move |row| StorageEffectRow::Abnormal(kind, row))
                })
                .collect::<std::collections::BTreeSet<_>>();

            selection.select_failures(
                failures,
                |row| entry.is_none_or(|entry| entry.admits_failure(row)),
                |row| retained.contains(&row),
                &mut possible,
            );
        }

        let (effects, mut prefixes) = selection.bind(contracts.effect_outcomes(), |effect| {
            self.call_effects(state, execution, occurrence, std::slice::from_ref(effect))
        });

        let cells = bray_symbols::common_cell_changes(
            admitted
                .iter()
                .map(|(index, _)| prefixes.get(&StorageEffectRow::NormalCells(*index))),
        );

        if let Some(cells) = cells {
            state.memory.stage_cell_changes(occurrence, &cells);
        }

        prefixes.retain(|row, _| !matches!(row, StorageEffectRow::NormalCells(_)));
        failure_prefixes.extend(prefixes);

        effects
    }
}
