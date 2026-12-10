use std::sync::Arc;

use bray_bound_tree::{BoundExecutionSite, BoundExpressionId, StorageDeferredProducer};

use super::super::ExecutionFlowDomain;
use crate::analysis::guarantee::{deferred, state::ExecutionState};
use crate::execution_guarantees::{ExecutionDeferredInvocation, ExecutionFailureRow};
use crate::{CheckerRequestContext, ExecutionCondition, ValueName};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis) fn deferred_behavior(
        &self,
        source: &StorageDeferredProducer,
        candidate: &ExecutionDeferredInvocation,
        execution: BoundExecutionSite,
        phase: bray_bound_tree::BodyBehaviorPhase,
    ) -> Option<bray_bound_tree::BodyBehaviorCall> {
        use bray_bound_tree::{BodyBehaviorCall, BoundCallableTarget, SemanticSelection};

        let (target, anonymous, origin) = match source.local() {
            Some(site) => {
                let expression = site.expression()?;

                let SemanticSelection::Call(call) = self.semantics.selections().expression(expression)? else {
                    return None;
                };

                let anonymous = call.resolution().anonymous_body().map(|(unit, _)| unit);

                (call.target(), anonymous, expression)
            }
            None => {
                let callee = self.dependencies.frame_callees().get(candidate.callee.as_deref()?)?;

                (BoundCallableTarget::Declaration(callee.instance), None, execution.expression()?)
            }
        };

        let mut behavior = BodyBehaviorCall::new(target, phase);

        if let Some(unit) = anonymous {
            behavior = behavior.with_anonymous_unit(unit.clone());
        }

        // Lane requirements belong to the operation that drives the body, such as its await.
        if let Some(expression) = self.request.view().expression(execution.expression().unwrap_or(origin)) {
            behavior = behavior.with_source(expression.origin().source_anchor());
        }

        Some(behavior)
    }

    pub(in crate::analysis) fn select_frame_failures(
        &self,
        entry: &crate::ExecutionCallEvidence,
        rows: Option<&[bray_symbols::CapturedFailureOutcome]>,
    ) -> Option<Arc<[ExecutionFailureRow]>> {
        entry.select_failure_rows(self.request.semantic_values(), &self.proofs, rows)
    }

    pub(in crate::analysis::guarantee) fn awaited_entry(
        &self,
        state: &ExecutionState,
        invocation: BoundExecutionSite,
    ) -> Option<crate::ExecutionCallEvidence> {
        let expression = invocation.expression()?;

        if invocation != expression.into() {
            return None;
        }

        let Some(bray_bound_tree::BoundExpression::Await(awaited)) = self.request.view().expression(expression) else {
            return None;
        };

        let value = self.operand_value(state, awaited.operand());

        Some(crate::ExecutionCallEvidence {
            outputs: Default::default(),
            owned_inputs: [bray_symbols::SymbolOrdinal::new(0)].into(),
            trusted_assumptions: state.call_trusted_assumptions([value.clone()]),
            assumptions: state.assumptions.clone(),
            types: std::sync::Arc::clone(self.value_types),
            arguments: [(ValueName::argument(bray_symbols::SymbolOrdinal::new(0)), value)].into(),
            trusted_boundary: !state.trust_boundaries.is_empty(),
            ..Default::default()
        })
    }

    pub(in crate::analysis) fn direct_await_body<'state>(
        &self,
        state: &'state ExecutionState,
        invocation: BoundExecutionSite,
    ) -> Option<(
        &'state Arc<crate::ExecutionDeferredValue>,
        &'state StorageDeferredProducer,
        &'state ExecutionDeferredInvocation,
    )> {
        let expression = invocation.expression()?;

        if invocation != expression.into()
            || !matches!(
                self.request.view().expression(expression),
                Some(bray_bound_tree::BoundExpression::Await(_))
            )
        {
            return None;
        }

        let entry = state.admitted_call(invocation)?;

        let frame = entry
            .arguments
            .get(&ValueName::argument(bray_symbols::SymbolOrdinal::new(0)))?
            .deferred_value()?;

        let proof = state.ordinary_proof();

        if frame.unknown_possible(&proof) {
            return None;
        }

        let mut feasible = frame
            .producers
            .iter()
            .filter(|(_, producer)| deferred::possible(&producer.selection, &proof));

        let (source, producer) = feasible.next()?;

        (feasible.next().is_none() && !self.is_task_observation(source.clone())).then_some((frame, source, producer))
    }

    pub(in crate::analysis::guarantee::flow) fn activate_task(
        &self,
        state: &mut ExecutionState,
        expression: BoundExpressionId,
    ) {
        if self.started_future(state, expression).is_none() {
            return;
        }

        let task = self.value(state, expression);
        let mut carriers = std::collections::BTreeSet::new();
        let mut selected = Vec::new();

        // A joined future keeps each producer's owned inputs only where that producer formed it.
        if let Some(frame) = task.deferred_value() {
            let proof = state.ordinary_proof();

            for producer in frame
                .producers
                .values()
                .filter(|producer| deferred::possible(&producer.selection, &proof))
            {
                let inputs = producer
                    .entry
                    .owned_arguments()
                    .flat_map(|argument| {
                        producer
                            .entry
                            .frame_input_sources(argument.owner_identity())
                            .cloned()
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();

                let owners = state
                    .owned_witnesses(inputs)
                    .map(|(carrier, _)| carrier.clone())
                    .collect::<Vec<_>>();

                let open = producer
                    .selection
                    .iter()
                    .filter(|(condition, holds)| proof.decide(condition) != Some(*holds))
                    .map(|(condition, holds)| {
                        if *holds {
                            condition.clone()
                        } else {
                            ExecutionCondition::operation(
                                bray_bound_tree::BoundOperator::LogicalNot,
                                vec![condition.clone()],
                            )
                        }
                    })
                    .collect::<Vec<_>>();

                if open.is_empty() {
                    carriers.extend(owners);
                } else {
                    let selection = ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalAnd, open);

                    selected.extend(owners.into_iter().map(|owner| (owner, selection.clone())));
                }
            }
        }

        carriers.extend(state.owned_witnesses([task]).map(|(carrier, _)| carrier.clone()));
        selected.retain(|(owner, _)| !carriers.contains(owner));

        state.suspend_owned_witnesses(&carriers);
        state.suspend_selected_witnesses(selected);
    }

    pub(in crate::analysis) fn frame_execution_value(
        &self,
        state: &ExecutionState,
        operation: crate::analysis::AnalysisOperationKind,
    ) -> Option<ExecutionCondition> {
        if let Some(expression) = operation.awaited_expression() {
            return Some(state.admitted_receiver(expression.into()));
        }

        self.started_future(state, operation.explicit_attempt_expression()?)
    }

    pub(in crate::analysis) fn direct_await_outputs(
        &self,
        state: &ExecutionState,
        operation: crate::analysis::AnalysisOperationKind,
    ) -> Option<(Arc<crate::ExecutionDeferredValue>, StorageDeferredProducer, Vec<usize>)> {
        let (frame, source, producer) = self.direct_await_body(state, operation.awaited_expression()?.into())?;

        if producer.entry.outputs.0.len() <= 1 {
            return None;
        }

        let rows = self.feasible_entry_outputs(state, &producer.entry);

        Some((Arc::clone(frame), source.clone(), rows))
    }

    /// Bind the activation against the retained frame and publish its resolved output rows.
    pub(in crate::analysis) fn prepare_frame_execution(
        &self,
        state: &mut ExecutionState,
        point: &crate::analysis::model::AnalysisOperation,
        resolve: Option<(
            &super::super::captured::ResolveWrite<'_>,
            &super::super::captured::CaptureFrameInputs<'_>,
            &[bray_bound_tree::StorageValueCapture],
        )>,
        mut record: impl FnMut(
            &StorageDeferredProducer,
            Vec<bray_bound_tree::StorageValueCapture>,
            Vec<bray_bound_tree::StorageValueTransition>,
        ),
    ) {
        let operation = point.kind();

        if let Some(expression) = operation.awaited_expression() {
            let inputs = if let Some(body) = self.checked_body {
                body.storage_flow().input_captures(point.id(), None).unwrap_or_default()
            } else {
                resolve.expect("physical await supplies its evaluated input").2
            };

            self.admit_inline_invocation(state, expression, inputs);
        }

        let Some(value) = self.frame_execution_value(state, operation) else {
            return;
        };

        let Some(frame) = value.deferred_value() else {
            return;
        };

        let mut reached = self.bind_frame_entry(
            state,
            frame,
            point,
            resolve.map(|(writes, inputs, _)| (writes, inputs)),
            &mut record,
        );

        // Await and start both begin the body, so its admission is no longer an inactive
        // frame's. Later effects, including the started task's own, keep its entry evidence.
        if reached.producers.values().any(|candidate| candidate.entry.pending_execution) {
            for candidate in Arc::make_mut(&mut reached)
                .producers
                .values_mut()
                .filter(|candidate| candidate.entry.pending_execution)
            {
                Arc::make_mut(&mut candidate.entry).pending_execution = false;
            }
        }

        if !Arc::ptr_eq(frame, &reached) {
            state.replace_deferred_value(frame, Some(reached));
        }
    }

    fn bind_frame_entry(
        &self,
        state: &ExecutionState,
        frame: &Arc<crate::ExecutionDeferredValue>,
        point: &crate::analysis::model::AnalysisOperation,
        resolve: Option<(
            &super::super::captured::ResolveWrite<'_>,
            &super::super::captured::CaptureFrameInputs<'_>,
        )>,
        record: &mut impl FnMut(
            &StorageDeferredProducer,
            Vec<bray_bound_tree::StorageValueCapture>,
            Vec<bray_bound_tree::StorageValueTransition>,
        ),
    ) -> Arc<crate::ExecutionDeferredValue> {
        use std::borrow::Cow;

        let execution = point.kind().occurrence();
        let mut started = Arc::clone(frame);
        let mut reached = std::collections::HashMap::new();

        for (source, producer) in &frame.producers {
            // The body runs from here, so the caller's facts here hold for it, as a synchronous call's entry holds the
            // caller's facts at the call.
            if !state.assumptions.iter().all(|fact| producer.entry.assumptions.contains(fact)) {
                let entry = &mut Arc::make_mut(&mut started)
                    .producers
                    .get_mut(source)
                    .expect("activation retains its selected producer")
                    .entry;

                Arc::make_mut(entry).assumptions.extend(state.assumptions.iter().cloned());
            }

            let inputs: Cow<'_, [bray_bound_tree::StorageValueCapture]> = if !producer.entry.pending_execution {
                Cow::Borrowed(&[])
            } else if let Some(body) = self.checked_body {
                Cow::Borrowed(
                    body.storage_flow()
                        .input_captures(point.id(), Some(source.clone()))
                        .unwrap_or_default(),
                )
            } else {
                Cow::Owned(
                    resolve.expect("physical frame activation supplies the reached input capture").1(&producer.entry),
                )
            };

            if !inputs.is_empty() {
                let producer = Arc::make_mut(&mut started)
                    .producers
                    .get_mut(source)
                    .expect("starting preserves the actual selected producer");

                let entry = Arc::make_mut(&mut producer.entry);

                for capture in inputs.iter() {
                    if let Some(kind) = capture.borrow_kind {
                        entry.retain_argument_borrow_kind(capture.input, kind);
                    }
                }
            }

            let paired = inputs
                .iter()
                .filter_map(|capture| {
                    let value = producer.entry.arguments.get(&ValueName::argument(capture.input))?;

                    let target = value.inline_captured_storage()?.known_address()?;

                    (capture.value.known_address() == Some(target))
                        .then_some((std::ptr::from_ref(value.kind()), capture))
                })
                .collect::<std::collections::HashMap<_, _>>();

            for (slot, value) in &producer.entry.arguments {
                let identity = std::ptr::from_ref(value.kind());

                let current = if let Some(capture) = paired.get(&identity) {
                    self.bind_captured_input(state, value.clone(), capture)
                } else {
                    reached
                        .entry(identity)
                        .or_insert_with(|| self.refresh_captured_references(state, value.clone(), None))
                        .clone()
                };

                if current != *value {
                    let producer = Arc::make_mut(&mut started)
                        .producers
                        .get_mut(source)
                        .expect("starting preserves the actual selected producer");

                    Arc::make_mut(&mut producer.entry).arguments.insert(slot.clone(), current);
                }
            }

            let checked = producer
                .callee
                .as_deref()
                .and_then(|callee| self.dependencies.frame_callees().get(callee));

            let local = source.local().and_then(|source| self.dependencies.calls().get(&source));

            let entry = &started.producers[source].entry;

            let (bindings, storage, failures) = match (local, checked) {
                (Some(call), _) => {
                    let reports = call.deferred_reports().and_then(|reports| reports.failures());

                    let failures = entry.select_failure_rows(self.request.semantic_values(), &self.proofs, reports);

                    (call.captured_values(), call.storage(), failures)
                }
                (_, Some(body)) => (
                    body.summary.captured_values(),
                    &body.storage,
                    self.select_frame_failures(entry, body.summary.failure_outcomes()),
                ),
                _ => continue,
            };

            if entry.pending_execution {
                let extracted = self.extracted_input_values(storage, bindings, entry);

                if extracted != entry.extracted_values {
                    let reached = Arc::make_mut(&mut started)
                        .producers
                        .get_mut(source)
                        .expect("activation retains its selected body");

                    state.capture_frame_extractions(Arc::make_mut(&mut reached.entry), extracted);
                }
            }

            let entry = &started.producers[source].entry;

            let transitions = if let Some(body) = self.checked_body {
                Cow::Borrowed(
                    body.storage_flow()
                        .attempt_values(point.id(), Some(source.clone()))
                        .unwrap_or_default(),
                )
            } else {
                Cow::Owned(
                    self.entry_value_transitions(
                        Some(entry),
                        bindings,
                        Some(storage),
                        |root| root.input_ordinal(producer.has_receiver()),
                        resolve
                            .expect("physical frame activation supplies its reached write operands")
                            .0,
                    ),
                )
            };

            let count = entry.positional_arguments().count();

            let outputs = self.bind_entry_outputs(
                state,
                entry,
                bray_bound_tree::StorageMutation::Operation(execution),
                count,
                ExecutionCondition::unknown(),
                transitions.iter(),
            );

            if let Cow::Owned(transitions) = transitions {
                record(source, inputs.into_owned(), transitions);
            }

            if entry.outputs != outputs || entry.failure_rows != failures {
                let producer = Arc::make_mut(&mut started)
                    .producers
                    .get_mut(source)
                    .expect("selected body retains its entry");

                let entry = Arc::make_mut(&mut producer.entry);

                entry.outputs = outputs;
                entry.failure_rows = failures;
            }
        }

        started
    }

    pub(in crate::analysis) fn suspend_awaited_execution(
        &self,
        state: &mut ExecutionState,
        expression: BoundExpressionId,
    ) {
        let value = state.admitted_receiver(expression.into());

        if let Some(frame) = value.deferred_value()
            && frame.producers.values().any(|candidate| !candidate.entry.pending_execution)
        {
            let mut entries = Arc::clone(frame);

            for candidate in Arc::make_mut(&mut entries)
                .producers
                .values_mut()
                .filter(|candidate| !candidate.entry.pending_execution)
            {
                Arc::make_mut(&mut candidate.entry).pending_execution = true;
            }

            state.replace_deferred_value(frame, Some(entries));
        }
    }
}

impl ExecutionState {
    pub(in crate::analysis) fn select_frame_output(
        &mut self,
        frame: &Arc<crate::ExecutionDeferredValue>,
        source: &StorageDeferredProducer,
        row: usize,
    ) {
        let mut selected = frame.as_ref().clone();

        let producer = selected
            .producers
            .get_mut(source)
            .expect("selected output belongs to the reached frame");

        Arc::make_mut(&mut producer.entry).select_output(row);
        self.replace_deferred_value(frame, Some(Arc::new(selected)));
    }
}
