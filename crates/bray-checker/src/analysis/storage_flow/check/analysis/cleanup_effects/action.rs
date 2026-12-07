use std::borrow::Cow;

use bray_bound_tree::{StorageEffectRow, StorageInvalidation, StorageMutation, StoragePath};

use super::super::cleanup::CleanupOperands;
use super::super::core::StorageFlowCollector;
use super::super::effect_rows::EffectRows;
use crate::CheckerRequestContext;
use crate::analysis::guarantee::{CleanupMutation, ExecutionState};
use crate::analysis::model::AnalysisOperationKind;
use crate::analysis::storage_flow::memory::{Effect, State, Target};
use crate::analysis::storage_flow::model::StorageFlowState;

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn apply_cleanup_action(
        &mut self,
        state: &mut StorageFlowState,
        execution: &mut ExecutionState,
        operation: AnalysisOperationKind,
        identity: StorageMutation,
        mutation: &CleanupMutation<'_>,
        operands: &CleanupOperands<'_>,
    ) -> bray_bound_tree::StorageCompletion {
        let domain = self.execution;
        let publish = self.publish;

        let failure = match identity {
            StorageMutation::CleanupFailure { kind, row, .. } => Some((kind, row)),
            _ => None,
        };

        let normal = match identity {
            StorageMutation::CleanupOutcome { row, .. } => Some(row),
            _ => None,
        };

        let receiver = operands.receiver.as_ref();

        self.record_capture_retirements(
            execution,
            identity,
            bray_bound_tree::StorageValueBoundary::Execution,
            state.memory.take_retirements(),
        );

        if let CleanupMutation::Lifecycle(call) = mutation {
            self.collect_lifecycle_reports(state, operation, call, normal, failure);
        }

        let lifecycle_call = match mutation {
            CleanupMutation::Lifecycle(call) => Some(call),
            _ => None,
        };

        let invocation = match mutation {
            CleanupMutation::Lifecycle(call) if failure.is_none() => Some(call),
            _ => None,
        };

        let mut publication = match mutation {
            CleanupMutation::Lifecycle(call) => receiver
                .and_then(|receiver| self.bind_receiver_writes(&state.memory, execution, identity, call, receiver)),
            _ => None,
        };

        let (broadcasts, inactive_broadcast, broadcast_frames) =
            self.broadcast_cleanup_frames(&state.memory, execution, identity, operands);

        let mut effects = self.selected_cleanup_effects(&state.memory, execution, identity, mutation, operands);

        let input = self.received_input(execution, mutation, operands);

        let inherited_tail = self.record_cleanup_obligations(
            operation,
            execution,
            mutation,
            operands,
            input.as_ref(),
            effects.as_deref(),
        );

        self.retain_inactive_part_report(state, operation, mutation, operands, input.is_some());

        if !broadcasts {
            self.retain_frame_reports(state, execution, operation, operands, failure);
        }

        if inherited_tail
            && matches!(
                operation,
                AnalysisOperationKind::ScopeExit {
                    phase: crate::analysis::model::AnalysisScopeExitPhase::TaskCancellationBroadcast,
                    ..
                }
            )
        {
            // Broadcast work can affect external state without invoking the receiver's destructor.
            effects = Some(Cow::Owned(vec![Effect::Unknown, Effect::Escape(None)]));
        }

        self.escape_cleanup_effects(state, operation, effects.as_deref(), receiver, inherited_tail);

        let mut invalidation = self.cleanup_invalidation(&state.memory, effects.as_deref(), receiver);

        preserve_cleanup_run_descriptors(
            &state.memory,
            operands,
            inactive_broadcast,
            effects.as_deref(),
            &broadcast_frames,
            &mut invalidation,
        );

        self.preserve_storage_values(
            (state, &state.definitely_active_borrows),
            (operation.occurrence(), None),
            effects.as_deref(),
            &mut invalidation,
        );

        let lifecycle_staged = lifecycle_call.is_some_and(|call| call.completes);

        let references = lifecycle_call.map_or_else(Vec::new, |call| {
            self.stage_lifecycle_outputs(state, operation, call, receiver, failure, normal)
        });

        let performed = effects.as_deref().unwrap_or(&[Effect::Unknown]);

        self.check_raw_retirements(state, operation.occurrence(), performed);
        self.record_resolved_effects(&state.memory, performed, Some(&mut state.effect_prefix));

        state
            .memory
            .apply_effects(Some(performed), &invalidation, operation.occurrence());

        if let Some((_, rows)) = &operands.lifecycle_effects {
            apply_lifecycle_cell_changes(&mut state.memory, identity, rows, lifecycle_staged);
        }

        let retirements = state.memory.take_retirements();

        if !retirements.is_empty()
            && let Some(writes) = &mut publication
        {
            let mut retire = crate::ExecutionCondition::retiring_storage(&retirements);

            for value in writes.values.values_mut() {
                *value = retire(value);
            }
        }

        self.record_capture_retirements(
            execution,
            identity,
            bray_bound_tree::StorageValueBoundary::Execution,
            retirements,
        );

        let mut completion = if let (Some(call), Some(effects)) = (&invocation, &effects) {
            self.cleanup_observations(state, receiver, call, &references, effects, &mut invalidation)
        } else {
            bray_bound_tree::StorageCompletion::default()
        };

        state.invalidate_observed_absence(&invalidation, &self.input.footprint.discriminants);
        domain.invalidate_observations(execution, identity, &invalidation);
        self.record_outcome_mutation(identity, Cow::Owned(invalidation));

        if let Some(writes) = publication {
            self.publish_receiver_writes(state, execution, identity, writes, &mut completion);
        }

        // References observe the final current tree, including every direct
        // receiver write from this outcome. Refreshing before publication
        // would leave aliases bound to the preceding contents.
        domain.refresh_storage_observations(execution, completion.references());

        self.record_capture_retirements(
            execution,
            identity,
            bray_bound_tree::StorageValueBoundary::Retirement,
            state.memory.take_retirements(),
        );

        if publish && (invocation.is_some() || completion.lifecycle_receiver().is_some()) {
            self.completions.record(self.block(), identity, completion.clone());
        }

        completion
    }

    /// Retain the inactive cleanup report of an opaque part.
    fn retain_inactive_part_report(
        &mut self,
        state: &mut StorageFlowState,
        operation: AnalysisOperationKind,
        mutation: &CleanupMutation<'_>,
        operands: &CleanupOperands<'_>,
        received_input: bool,
    ) {
        // The report names the ended part as the access names it. A replacement's task path can
        // name the same element through another index form.
        if let CleanupMutation::Opaque { ty, access, path, .. } = mutation
            && let Some((requirements, pending)) =
                self.inactive_cleanup_report(operation, *ty, operands.inactive_captures.as_deref(), received_input)
            && let Some(report) = self.cleanup_report_snapshot(state, *access, *path, &requirements)
        {
            state.retain_reports(self.report_boundary, report, pending);
        }
    }

    /// Retain the reports of the captured task frame that a cleanup outside a broadcast completes or abandons.
    fn retain_frame_reports(
        &mut self,
        state: &mut StorageFlowState,
        execution: &ExecutionState,
        operation: AnalysisOperationKind,
        operands: &CleanupOperands<'_>,
        failure: Option<(bray_symbols::DependencyFailureKind, Option<usize>)>,
    ) {
        if let Some(frame) = operands.frame.as_deref()
            && !operands.inactive
        {
            let (output, row) = failure
                .map_or((bray_bound_tree::CallReportOutput::DeferredCompleted, None), |(kind, row)| {
                    (bray_bound_tree::CallReportOutput::DeferredAbnormal(Some(kind)), row)
                });

            if let Some(report) = self.execution.captured_frame_reports(execution, frame, output, row) {
                state.retain_reports(self.report_boundary, report, failure.is_none() && operation.is_normal_cleanup());
            }
        }
    }

    /// Escape the regions that cleanup effects reach from the receiver. Unless the cleanup inherits the tail
    /// disposition, the remaining receiver parts are checked against the terminal effects first.
    fn escape_cleanup_effects(
        &mut self,
        state: &mut StorageFlowState,
        operation: AnalysisOperationKind,
        effects: Option<&[Effect]>,
        receiver: Option<&Target>,
        inherited_tail: bool,
    ) {
        let roots = super::super::references::ReachedReferenceRegions::borrowed(receiver.into_iter().cloned());

        let escaped = self.escape_effects(
            &state.memory,
            effects,
            &roots,
            false,
            (operation.occurrence(), Some(&mut state.effect_prefix)),
        );

        // Remaining receiver parts use the selected tail disposition. Their
        // ordinary finalizers execute after the body, while abandonment omits them.
        if !inherited_tail {
            self.check_terminal_effects(state, operation, effects, receiver.into_iter().cloned(), &escaped.reached);
        }

        state.memory.escape_regions(escaped.published, Some(operation.occurrence()));

        state
            .memory
            .escape_borrowed_regions(escaped.borrowed, Some(operation.occurrence()));
    }
}

fn apply_lifecycle_cell_changes(memory: &mut State, mutation: StorageMutation, rows: &EffectRows, completes: bool) {
    let occurrence = mutation.occurrence();

    match mutation {
        StorageMutation::CleanupFailure { kind, row: Some(row), .. } => {
            if let Some(cells) = rows.get(&StorageEffectRow::AbnormalCells(kind, row)) {
                let cells = memory.checked_cell_changes(cells);

                memory.apply_cell_changes(cells, occurrence);
            }

            if completes {
                memory.complete_transition(occurrence);
            }
        }
        StorageMutation::CleanupFailure { .. } if completes => memory.complete_transition(occurrence),
        StorageMutation::CleanupOutcome { row, .. } if completes => {
            if let Some(cells) = rows.get(&StorageEffectRow::NormalCells(row)) {
                memory.stage_cell_changes(occurrence, cells);
            }

            memory.complete_transition(occurrence);
        }
        StorageMutation::Cleanup(_) if completes => memory.complete_transition(occurrence),
        _ => {}
    }
}

fn preserve_cleanup_run_descriptors(
    memory: &State,
    operands: &CleanupOperands<'_>,
    inactive_broadcast: bool,
    effects: Option<&[Effect]>,
    broadcast_frames: &[StoragePath],
    invalidation: &mut StorageInvalidation,
) {
    if (operands.frame.is_some() || inactive_broadcast)
        && let Some(path) = operands.task_path.as_deref()
        && let Some(effects) = effects
    {
        preserve_run_descriptor(memory, path, effects, inactive_broadcast, invalidation);
    }

    // Broadcast exposes captures, not the previously unexposed run handles.
    for frame in broadcast_frames {
        preserve_run_descriptor(memory, frame, &[], true, invalidation);
    }
}

fn preserve_run_descriptor(
    memory: &State,
    path: &StoragePath,
    effects: &[Effect],
    inactive: bool,
    invalidation: &mut StorageInvalidation,
) {
    let StorageInvalidation::All { stable_descriptors, stable_values, .. } = invalidation else {
        return;
    };

    if inactive {
        // The owner token was unexposed before capture effects were applied.
        // Broadcasting passes only captures to user code, never this token.
        stable_descriptors.insert(path.clone());
        stable_values.insert(path.clone(), bray_bound_tree::StorageObservationKind::Value);
        return;
    }

    if effects.iter().any(|effect| {
        matches!(effect, Effect::Escape(None))
            || matches!(effect, Effect::UnboundedMutation { kind, .. } if kind.cleanup_type().is_some())
    }) {
        return;
    }

    if memory
        .unexposed_storage(
            std::slice::from_ref(path),
            effects
                .iter()
                .filter_map(Effect::mutation)
                .map(|(target, _)| target)
                .chain(effects.iter().flat_map(Effect::escape_regions))
                .cloned(),
        )
        .next()
        .is_some()
    {
        // Cancellation changes the task's frame, not its unexposed handle.
        // The lifecycle phase must retain the same computation identity.
        stable_descriptors.insert(path.clone());
        stable_values.insert(path.clone(), bray_bound_tree::StorageObservationKind::Value);
    }
}
