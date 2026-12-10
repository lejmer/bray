use bray_bound_tree::{
    BoundExecutionSite, StorageCapturedValue, StorageMutation, StorageMutationTarget, StorageReferencePath,
    StorageValueDestination,
};

use super::super::super::state::ExecutionState;
use super::super::model::ExecutionFlowDomain;
use crate::{CheckerRequestContext, ExecutionCondition};

pub(in crate::analysis) type ResolveWrite<'a> =
    dyn Fn(&StorageCapturedValue, &StorageReferencePath) -> Option<Vec<StorageMutationTarget>> + 'a;

pub(in crate::analysis) type CaptureFrameInputs<'a> =
    dyn Fn(&crate::ExecutionCallEvidence) -> Vec<bray_bound_tree::StorageValueCapture> + 'a;

struct ResolvedFailureValues {
    values: std::sync::Arc<[bray_bound_tree::StorageValueTransition]>,
    references: std::sync::Arc<[bray_symbols::DependencyBorrowRelation]>,
    stored_values: std::sync::Arc<[bray_symbols::DependencyStoredValue]>,
}

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis) fn resolve_failure_writes<'state>(
        &self,
        state: &'state ExecutionState,
        mutation: StorageMutation,
        resolve: &ResolveWrite<'_>,
    ) -> Option<(&'state crate::ExecutionCallEvidence, bray_bound_tree::StorageFailureWrites)> {
        use bray_bound_tree::StorageFailureWrites;

        let StorageMutation::InvocationFailure { occurrence, kind, row, .. } = mutation else {
            unreachable!("failure writes belong to an invocation failure edge");
        };

        if kind == bray_symbols::DependencyFailureKind::Panic
            && let Some((_, source, frame)) = self.direct_await_body(state, occurrence)
        {
            let ordinal = |root: bray_symbols::DependencySubjectRoot| root.input_ordinal(frame.has_receiver());

            let resolved = if let Some(site) = source.local() {
                let call = self.dependencies.calls().get(&site)?;
                let environment = (&*frame.entry, call.storage(), ordinal);

                let rows = call.deferred_reports().and_then(|reports| reports.failures());

                self.resolve_abnormal_values(state, (kind, row), environment, rows, resolve)
            } else {
                let body = self.dependencies.frame_callees().get(frame.callee.as_deref()?)?;

                let environment = (&*frame.entry, &body.storage, ordinal);

                self.resolve_abnormal_values(state, (kind, row), environment, body.summary.failure_outcomes(), resolve)
            }?;

            return Some((
                frame.entry.as_ref(),
                StorageFailureWrites::Bound {
                    producer: Some(source.clone()),
                    input_count: frame.entry.positional_arguments().count(),
                    values: resolved.values,
                    references: resolved.references,
                    stored_values: resolved.stored_values,
                },
            ));
        }

        let entry = state.admitted_call(occurrence)?;

        if matches!(occurrence, BoundExecutionSite::Node(_))
            && occurrence
                .expression()
                .and_then(|expression| self.memory.operation(expression))
                .is_some_and(|operation| crate::memory::execution::commits_buffer_cleanup(operation.kind()))
        {
            return Some((entry, StorageFailureWrites::AdmittedOutputs));
        }

        let call = self.dependencies.calls().get(&occurrence)?;

        let selection = occurrence
            .expression()
            .and_then(|expression| self.semantics.selections().expression(expression));

        let environment = (entry, call.storage(), |root| {
            selection?.invocation_input_ordinal(occurrence, root)
        });

        let resolved =
            self.resolve_abnormal_values(state, (kind, row), environment, call.reports().failures(), resolve)?;

        Some((
            entry,
            StorageFailureWrites::Bound {
                producer: None,
                input_count: call.input_count(),
                values: resolved.values,
                references: resolved.references,
                stored_values: resolved.stored_values,
            },
        ))
    }

    fn resolve_abnormal_values<Report>(
        &self,
        state: &ExecutionState,
        (kind, selected): (bray_symbols::DependencyFailureKind, Option<usize>),
        (entry, storage, ordinal): (
            &crate::ExecutionCallEvidence,
            &bray_bound_tree::BoundCallStorage,
            impl Fn(bray_symbols::DependencySubjectRoot) -> Option<bray_symbols::SymbolOrdinal>,
        ),
        rows: Option<&[bray_symbols::CapturedFailureOutcome<bray_symbols::ConstantTermId, Report>]>,
        resolve: &ResolveWrite<'_>,
    ) -> Option<ResolvedFailureValues> {
        let proof = state.ordinary_proof();

        let rows = rows?
            .iter()
            .enumerate()
            .filter(|(index, outcome)| {
                outcome.covers(kind)
                    && selected.map_or_else(
                        || {
                            entry.admits_failure(*index)
                                && entry.failure_guard(*index).is_none_or(|guard| proof.can_assume(guard, true))
                        },
                        |selected| *index == selected,
                    )
            })
            .collect::<Vec<_>>();

        if rows.is_empty() {
            return None;
        }

        let values = rows
            .iter()
            .map(|(index, row)| {
                // The row's facts describe the values that it writes.
                let mut transition =
                    self.entry_value_transition(Some(entry), row.guard, &row.writes, Some(storage), &ordinal, resolve);

                transition.source_row = Some(*index);

                transition
            })
            .collect::<Vec<_>>();

        let selected = rows.iter().map(|(_, row)| *row).collect::<Vec<_>>();

        let references = bray_symbols::CapturedFailureOutcome::reference_origins(
            selected.iter().copied(),
            bray_symbols::DependencySubject::contains,
        );

        let stored_values = bray_symbols::CapturedFailureOutcome::stored_dependencies(
            selected.iter().copied(),
            bray_symbols::DependencySubject::contains,
        );

        (values.iter().any(|row| !row.outcome.bindings.is_empty())
            || !references.is_empty()
            || !stored_values.is_empty())
        .then(|| ResolvedFailureValues { values: values.into(), references, stored_values })
    }

    pub(in crate::analysis) fn bind_failure_writes(
        &self,
        state: &ExecutionState,
        entry: &crate::ExecutionCallEvidence,
        mutation: StorageMutation,
        writes: &bray_bound_tree::StorageFailureWrites,
        narrow: bool,
    ) -> crate::execution_guarantees::ExecutionOutputs {
        let bray_bound_tree::StorageFailureWrites::Bound { input_count, values, .. } = writes else {
            return entry.outputs.clone();
        };

        let proof = (narrow && matches!(mutation, StorageMutation::InvocationFailure { row: None, .. }))
            .then(|| state.ordinary_proof());

        let values = values.iter().filter(|value| {
            proof.as_ref().is_none_or(|proof| {
                value.source_row.is_none_or(|row| {
                    entry.admits_failure(row)
                        && entry.failure_guard(row).is_none_or(|guard| proof.can_assume(guard, true))
                })
            })
        });

        self.bind_entry_outputs(state, entry, mutation, *input_count, ExecutionCondition::unknown(), values)
    }

    pub(in crate::analysis::guarantee::flow) fn replay_failure_writes(
        &self,
        state: &ExecutionState,
        mutation: StorageMutation,
        writes: &[bray_bound_tree::StorageFailureWrites],
    ) -> Option<crate::execution_guarantees::ExecutionOutputs> {
        use crate::execution_guarantees::ExecutionOutputs;
        use bray_bound_tree::StorageFailureWrites;

        let StorageMutation::InvocationFailure { occurrence, kind, .. } = mutation else {
            unreachable!("failure writes belong to an invocation failure edge");
        };

        let frame = (kind == bray_symbols::DependencyFailureKind::Panic)
            .then(|| self.direct_await_body(state, occurrence))
            .flatten();

        let (entry, producer) = if let Some((_, producer, frame)) = frame {
            (frame.entry.as_ref(), Some(producer))
        } else {
            (state.admitted_call(occurrence)?, None)
        };

        let mut reached = writes
            .iter()
            .filter(|writes| match writes {
                StorageFailureWrites::Bound { producer: source, .. } => source.as_ref() == producer,
                StorageFailureWrites::AdmittedOutputs => producer.is_none(),
            })
            .map(|writes| self.bind_failure_writes(state, entry, mutation, writes, true));

        let first = reached.next()?;

        let Some(second) = reached.next() else {
            return Some(first);
        };

        let mut rows = first.0.iter().cloned().collect::<Vec<_>>();

        for output in std::iter::once(second).chain(reached) {
            rows.extend(output.0.iter().cloned());
        }

        Some(ExecutionOutputs(rows.into()))
    }

    pub(in crate::analysis) fn complete_failed_writes(
        &self,
        state: &mut ExecutionState,
        mutation: StorageMutation,
        writes: &crate::execution_guarantees::ExecutionOutputs,
        completion: &bray_bound_tree::StorageCompletion,
    ) {
        for (destination, snapshot) in completion.publications() {
            let StorageValueDestination::Current { target, ty, .. } = destination else {
                unreachable!("a failed cleanup publishes only its committed current writes");
            };

            let Some(value) = writes.common_value(destination).cloned() else {
                continue;
            };

            let value = self
                .complete_captured_references(state, mutation, value)
                .captured_value(snapshot.clone());

            self.publish_current_value(state, target, *ty, value);
        }

        // The facts of the failure describe the values that it wrote.
        if let Some(guard) = writes.only_guard().cloned() {
            guard.assume(true, &mut state.assumptions);
        }
    }

    pub(in crate::analysis) fn prepare_failure_rows(
        &self,
        state: &mut ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
    ) {
        let Some(rows) = self
            .dependencies
            .calls()
            .get(&invocation)
            .and_then(|call| call.reports().failures())
        else {
            return;
        };

        let Some(entry) = state.admitted_call(invocation) else {
            return;
        };

        let selected = entry.select_failure_rows(self.request.semantic_values(), &self.proofs, Some(rows));

        if entry.failure_rows != selected {
            state
                .admitted_call_mut(invocation)
                .expect("the selected failure rows belong to the admitted call")
                .failure_rows = selected;
        }
    }
}
