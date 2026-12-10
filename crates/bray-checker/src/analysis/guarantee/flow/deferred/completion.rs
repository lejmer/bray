use std::sync::Arc;

use bray_bound_tree::{BoundExecutionSite, BoundExpressionId, StorageDeferredProducer};

use super::super::ExecutionFlowDomain;
use crate::analysis::guarantee::{deferred, state::ExecutionState};
use crate::execution_guarantees::{ExecutionDeferredInvocation, ExecutionOutput};
use crate::{CheckerRequestContext, ExecutionCondition, ExecutionPlace};

/// A report of a call that a body formed, with the guard under which each of its items holds for the caller. None
/// stands for the report of an opaque producer.
pub(in crate::analysis) type FormedReport<'a> = Option<(
    BoundExecutionSite,
    &'a bray_bound_tree::BoundCallReport,
    &'a mut dyn FnMut(bray_symbols::ConstantTermId) -> Option<Option<bray_bound_tree::PathGuard>>,
)>;

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis) fn capture_deferred_outputs<E>(
        &self,
        state: &mut ExecutionState,
        expression: BoundExpressionId,
        completed: impl FnOnce() -> Result<std::collections::BTreeSet<bray_symbols::DependencyRequirement>, E>,
        mut report: impl FnMut(FormedReport<'_>) -> Result<bray_bound_tree::ReportDependencies, E>,
    ) -> Result<(), E> {
        let value = self.invocation_value(state, expression.into());

        let Some(frame) = value.deferred_value().cloned() else {
            return Ok(());
        };

        let source = BoundExecutionSite::from(expression);
        let key = source.into();

        let formed = frame.producers.get(&key).filter(|producer| producer.completed.is_none());

        let opaque = frame.unknown.as_ref().is_some_and(|producer| producer.reports.is_empty());

        if formed.is_none() && !opaque {
            return Ok(());
        }

        let mut deferred = frame.as_ref().clone();

        if let Some(producer) = deferred.producers.get_mut(&key)
            && formed.is_some()
        {
            producer.completed = Some(Arc::new(completed()?));

            self.bind_formed_reports(source, producer, &mut report)?;
        }

        if opaque {
            let producer = deferred.unknown.as_mut().expect("opaque frame retains its alternative");

            for output in [
                bray_bound_tree::CallReportOutput::DeferredCompleted,
                bray_bound_tree::CallReportOutput::DeferredAbnormal(None),
            ] {
                producer
                    .reports
                    .entry(crate::execution_guarantees::FrameReportOwner::Boundary(output))
                    .or_default()
                    .insert(None, Arc::new(report(None)?));
            }
        }

        state.replace_deferred_value(&frame, Some(Arc::new(deferred)));

        Ok(())
    }

    /// Binds the reports of a producer that this body formed, for the rows that its entry admits. An await binds them
    /// again once its facts have selected the entry's rows again.
    pub(in crate::analysis) fn bind_formed_reports<E>(
        &self,
        source: BoundExecutionSite,
        producer: &mut ExecutionDeferredInvocation,
        report: &mut impl FnMut(FormedReport<'_>) -> Result<bray_bound_tree::ReportDependencies, E>,
    ) -> Result<(), E> {
        use crate::execution_guarantees::FrameReportOwner;
        use bray_bound_tree::CallReportOutput;

        let call = &self.dependencies.calls()[&source];

        let reports = call
            .deferred_reports()
            .expect("formed frame retains its checked execution phase");

        let entry = Arc::make_mut(&mut producer.entry);

        entry.failure_rows =
            entry.select_failure_rows(self.request.semantic_values(), &self.proofs, reports.failures());

        // A report keeps only the dependencies whose path condition can hold on the row that produced it.
        let mut guard = self.call_guard(Some(entry), call.captured_values());

        let candidates = reports
            .completed()
            .map(|(row, report)| (CallReportOutput::DeferredCompleted, row, report))
            .chain(
                reports
                    .abnormal()
                    .map(|(row, kind, report)| (CallReportOutput::DeferredAbnormal(kind), row, report)),
            );

        for (output, row, contract) in candidates {
            let effect_row = match output {
                CallReportOutput::DeferredAbnormal(kind) => bray_bound_tree::StorageEffectRow::Abnormal(
                    kind.unwrap_or(bray_symbols::DependencyFailureKind::Panic),
                    row,
                ),
                _ => bray_bound_tree::StorageEffectRow::Normal(row),
            };

            let dependencies = report(Some((source, contract, &mut |term| guard(effect_row, None, term))))?;

            producer
                .reports
                .entry(FrameReportOwner::Boundary(output))
                .or_default()
                .insert(Some(row), Arc::new(dependencies));
        }

        for (row, destination, contract) in reports.payloads() {
            let effect_row = bray_bound_tree::StorageEffectRow::Normal(row);

            let dependencies =
                report(Some((source, contract, &mut |term| guard(effect_row, Some(destination), term))))?;

            producer
                .reports
                .entry(FrameReportOwner::Payload(destination.clone()))
                .or_default()
                .insert(Some(row), Arc::new(dependencies));
        }

        Ok(())
    }

    pub(in crate::analysis::guarantee::flow) fn capture_deferred(
        &self,
        state: &mut ExecutionState,
        invocation: BoundExecutionSite,
        result: ExecutionCondition,
    ) -> ExecutionCondition {
        let Some(entry) = state.entries.get_mut(&invocation).filter(|entry| entry.pending_execution) else {
            return result;
        };

        // The admitted inputs are already immutable evaluated values. Formation retains them directly.
        let captured = Arc::clone(entry);

        Arc::make_mut(entry).pending_execution = false;

        let callee = self
            .dependencies
            .calls()
            .get(&invocation)
            .and_then(|contract| contract.deferred_callee())
            .cloned();

        result.with_deferred_value(Arc::new(deferred::DeferredValue {
            producers: [(
                invocation.into(),
                deferred::DeferredInvocation {
                    callee,
                    transition: None,
                    entry: captured,
                    completed: None,
                    reports: Default::default(),
                    selection: deferred::selection(&state.assumptions),
                },
            )]
            .into(),
            unknown: None,
        }))
    }

    pub(in crate::analysis::guarantee::flow) fn remember_deferred_value(
        &self,
        state: &mut ExecutionState,
        expression: BoundExpressionId,
    ) {
        let Some(ty) = self.semantics.types().expression(expression) else {
            return;
        };

        if !matches!(
            crate::representation::type_representation(self.request, ty.ty()),
            Some(bray_compiler_known::RepresentationRole::Future | bray_compiler_known::RepresentationRole::Task)
        ) {
            return;
        }

        let value = self.value(state, expression);

        if !value.is_unknown() && value.deferred_value().is_none() {
            self.publish_expression(
                state,
                expression,
                value.with_deferred_value(Arc::new(deferred::DeferredValue::unknown(&state.assumptions))),
            );
        }
    }

    pub(in crate::analysis::guarantee::flow) fn complete_deferred(
        &self,
        state: &mut ExecutionState,
        expression: BoundExpressionId,
        observations: &bray_bound_tree::StorageCompletion,
    ) -> bool {
        let Some(bray_bound_tree::BoundExpression::Await(_)) = self.request.view().expression(expression) else {
            return false;
        };

        // Completion owns its producer alternatives while mutating the flow environment.
        let Some(deferred) = state.admitted_receiver(expression.into()).deferred_value().cloned() else {
            return false;
        };

        if deferred.producers.is_empty() {
            return false;
        }

        let root = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression));

        let value = self
            .complete_producers(
                state,
                &root,
                self.invocation_result_place(expression.into()).as_ref(),
                expression,
                &deferred,
                observations,
            )
            .expect("reachable deferred completion has a feasible producer");

        self.publish_captured_output(
            state,
            expression.into(),
            &bray_bound_tree::StorageValueDestination::Result,
            value,
        );

        true
    }

    fn complete_producers(
        &self,
        state: &mut ExecutionState,
        root: &ExecutionCondition,
        output: Option<&ExecutionPlace>,
        expression: BoundExpressionId,
        deferred: &deferred::DeferredValue,
        observations: &bray_bound_tree::StorageCompletion,
    ) -> Option<ExecutionCondition> {
        let proof = state.ordinary_proof();

        let opaque = deferred
            .unknown
            .as_ref()
            .filter(|guard| deferred::possible(&guard.selection, &proof));

        let feasible = |(_, producer): &(&StorageDeferredProducer, &ExecutionDeferredInvocation)| {
            deferred::possible(&producer.selection, &proof)
        };

        let mut producers = deferred.producers.iter();

        // Reserve the last viable candidate so it can reuse the incoming state.
        // The remaining candidates retain their forward merge order.
        let Some(last) = producers.rfind(&feasible) else {
            state.assumptions.extend(opaque?.selection.iter().cloned());

            return Some(root.clone());
        };

        // An opaque alternative contributes no producer-specific completion evidence.
        let mut completed = opaque.map(|guard| {
            let mut branch = state.clone();

            branch.assumptions.extend(guard.selection.iter().cloned());

            (branch, root.clone())
        });

        let complete =
            |branch: &mut ExecutionState,
             (source, candidate): (&StorageDeferredProducer, &ExecutionDeferredInvocation)| {
                let entry = &candidate.entry;

                branch.assumptions.extend(candidate.selection.iter().cloned());

                if !self.frame_normal_completion(&branch.assumptions, source, candidate, root) {
                    return None;
                }

                let result = if let Some(task) = self.task_observation_body(source, candidate) {
                    self.complete_task_observation(branch, task, root.clone(), output, expression, observations)
                } else {
                    root.clone()
                };

                let value = if let Some(source) = source.local() {
                    self.complete_trusted_call(
                        branch,
                        (source, expression.into()),
                        Some(entry),
                        output,
                        result,
                        observations,
                    )
                } else {
                    let checked = self.frame_storage_outcomes(source, candidate);

                    let ordinal =
                        |root: bray_symbols::DependencySubjectRoot| root.input_ordinal(candidate.has_receiver());

                    let selected = checked.map(|(storage, _)| (storage, ordinal));

                    self.complete_entry_outputs(
                        branch,
                        (None, expression.into()),
                        &result,
                        entry,
                        |branch, value, row| {
                            let references = checked.map_or_else(Vec::new, |(storage, rows)| {
                                ExecutionOutput::reference_relations(row, storage, rows)
                            });

                            let preserved = self.preserved_borrowed_inputs(&references, &entry.arguments, ordinal);

                            let empty_ownership = bray_symbols::DependencyOwnedResult::default();
                            let ownership = row.map_or(&empty_ownership, |row| &row.ownership);
                            let carriers = row.map_or(&[][..], |row| row.carriers.as_ref());

                            let value = self.complete_transferred_ownership(
                                branch,
                                expression.into(),
                                checked.map(|(storage, _)| storage),
                                entry,
                                value,
                                (ownership, preserved),
                            );

                            let mutation = bray_bound_tree::StorageMutation::Operation(expression.into());

                            let value = self.complete_returned_references(
                                branch,
                                mutation,
                                output,
                                (&result, value),
                                observations,
                            );

                            let instantiate = |formal: &ExecutionCondition| {
                                entry
                                    .bind_condition(formal, &value)
                                    .pointer_observations(&self.pointer_predicates)
                            };

                            // This carried frame has only its portable evidence at observation.
                            self.complete_returned_carriers(
                                branch,
                                entry,
                                &value,
                                carriers,
                                (selected, output),
                                (&instantiate, &|_| None),
                            );

                            value
                        },
                    )
                    .unwrap_or(result)
                };

                Some(branch.publish_frame_owners(value, root))
            };

        let merge_producer = |previous: &mut ExecutionState,
                              previous_value: &ExecutionCondition,
                              branch: &ExecutionState,
                              value: &ExecutionCondition| {
            super::super::merge_returned(previous, branch, previous_value, value, root, expression, None)
        };

        for producer in producers.filter(feasible) {
            // Each possible sibling starts with the same incoming observations.
            let mut branch = state.clone();

            let Some(value) = complete(&mut branch, producer) else {
                continue;
            };

            if let Some((previous, previous_value)) = &mut completed {
                *previous_value = merge_producer(previous, previous_value, &branch, &value);
            } else {
                completed = Some((branch, value));
            }
        }

        let result = complete(state, last);

        let Some((mut previous, mut value)) = completed else {
            return result;
        };

        if let Some(result) = result {
            value = merge_producer(&mut previous, &value, state, &result);
        }

        *state = previous;

        Some(value)
    }

    fn complete_task_observation(
        &self,
        state: &mut ExecutionState,
        deferred: &deferred::DeferredValue,
        root: ExecutionCondition,
        output: Option<&ExecutionPlace>,
        expression: BoundExpressionId,
        observations: &bray_bound_tree::StorageCompletion,
    ) -> ExecutionCondition {
        let projection = self.task_completed_payload();
        let variant = self.task_result_variant(None);

        // The nested completion owns its payload path while the outer observation keeps its root.
        let payload_output = output.and_then(|output| output.clone().project(&[projection]));

        let completed =
            ExecutionCondition::new(crate::ExecutionConditionKind::VariantTest(variant, Arc::new(root.clone())));

        match completed.prove_ordinary(&state.assumptions, Some(&state.proofs)) {
            Some(false) => {
                let proof = state.ordinary_proof();

                if let Some(variant) = bray_symbols::DependencyFailureKind::ALL
                    .into_iter()
                    .map(|kind| self.task_result_variant(Some(kind)))
                    .find(|variant| proof.decide(&root.clone().matches_variant(*variant)) == Some(true))
                {
                    return ExecutionCondition::new(crate::ExecutionConditionKind::Tagged(variant, Arc::new(root)));
                }

                return root;
            }
            Some(true) => {
                let payload = root.clone().project(projection);

                let value = self
                    .complete_producers(state, &payload, payload_output.as_ref(), expression, deferred, observations)
                    .unwrap_or_else(|| {
                        panic!(
                            "completed task observation has no feasible body producer: {expression:?}, producers={:?}",
                            deferred.producers.keys().collect::<Vec<_>>()
                        )
                    });

                let root = ExecutionCondition::new(crate::ExecutionConditionKind::Tagged(variant, Arc::new(root)));

                return ExecutionCondition::constructed(root, [(projection, value)].into());
            }
            None => {}
        }

        // Observation may also return a panic or cancellation. Only Completed owns the body's normal result.
        let mut normal = state.clone();

        completed.clone().assume(true, &mut normal.assumptions);

        let payload = root.clone().project(projection);

        completed.assume(false, &mut state.assumptions);

        let Some(value) = self.complete_producers(
            &mut normal,
            &payload,
            payload_output.as_ref(),
            expression,
            deferred,
            observations,
        ) else {
            return root;
        };

        let tagged = ExecutionCondition::new(crate::ExecutionConditionKind::Tagged(variant, Arc::new(root.clone())));

        let value = ExecutionCondition::constructed(tagged, [(projection, value)].into());

        let joined = super::super::merge_returned(&mut normal, state, &value, &root, &root, expression, None);

        *state = normal;

        joined
    }
}
