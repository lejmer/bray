use std::collections::BTreeMap;

use bray_bound_tree::{StorageEffectRow, StorageObservedTarget, StoragePath, StorageProjection};
use bray_symbols::{DependencyFailureKind, DependencyMutationKind, TypeData};

use super::super::core::StorageFlowCollector;
use super::super::effect_rows::EffectRows;
use crate::CheckerRequestContext;
use crate::analysis::model::{AnalysisCallPhase, AnalysisOperation, AnalysisOperationKind};
use crate::analysis::storage_flow::memory::{Effect, EffectOutcomes, Target};
use crate::analysis::storage_flow::model::StorageFlowState;

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn begin_transition(
        &mut self,
        state: &mut StorageFlowState,
        point: &AnalysisOperation,
        execution: &crate::analysis::guarantee::ExecutionState,
        roots: Option<&[Target]>,
        started: Option<&crate::ExecutionCondition>,
        (failure_prefixes, returned_referents): (&mut EffectRows, &mut BTreeMap<StoragePath, StorageObservedTarget>),
    ) -> Option<EffectOutcomes> {
        let operation = point.kind();

        if let bray_bound_tree::BoundExecutionSite::Node(bray_bound_tree::AnyBoundNodeId::Expression(expression)) =
            operation.occurrence()
            && self.memory.operation(expression).is_some()
        {
            if matches!(
                operation,
                AnalysisOperationKind::Call {
                    phase: AnalysisCallPhase::Input | AnalysisCallPhase::Completion,
                    ..
                }
            ) {
                return Some(EffectOutcomes::new([]));
            }

            return self.memory_effects(state, expression, execution).map(EffectOutcomes::new);
        }

        let roots = roots?;
        let invocation = operation.occurrence();

        let entry = execution.admitted_call(invocation);

        if self.stage_inline_input(state, invocation, entry) {
            return Some(EffectOutcomes::new([]));
        }

        if operation.awaited_expression().is_some() {
            return self.begin_await_transition(state, execution, operation, failure_prefixes);
        }

        if !self.dependencies.calls().contains_key(&invocation)
            && invocation.expression().is_some_and(|expression| {
                matches!(
                    self.execution.semantics.selections().expression(expression),
                    Some(bray_bound_tree::SemanticSelection::Operation(_))
                ) || self.request.view().expression(expression).is_some_and(|bound| {
                    !matches!(
                        bound,
                        bray_bound_tree::BoundExpression::Call(_) | bray_bound_tree::BoundExpression::Await(_)
                    )
                })
            })
        {
            // Intrinsic operations and ownership admission checks have invocation
            // edges without calling source code. Their checked moves and writes
            // remain separate storage transitions.
            return Some(EffectOutcomes::new([]));
        }

        let contracts = self.dependencies.calls().get(&invocation)?;
        let proof = execution.ordinary_proof();

        let executes_body = contracts.deferred_effect_outcomes().is_none();

        let admitted = contracts
            .captured_values()
            .iter()
            .enumerate()
            .filter(|(index, _)| executes_body && entry.is_none_or(|entry| entry.outputs.is_admitted(*index)))
            .collect::<Vec<_>>();

        let admitted_values = admitted.iter().map(|(_, row)| *row);

        if executes_body {
            let mut references = contracts.storage().reference_outputs(admitted_values.clone());

            self.stage_invocation_outputs(
                state,
                invocation,
                super::super::references::InvocationOutputs::Call { contracts, entry, roots },
                &mut references,
                admitted_values.clone(),
                Some(returned_referents),
            );

            self.stage_call_report_payloads(state, invocation, contracts, entry, &admitted);
        } else {
            state.memory.begin_transition(invocation);
        }

        if self.publish {
            for requirement in contracts.synchronous_cleanup() {
                match self.call_cleanup(execution, invocation, entry, requirement) {
                    Ok(cleanup) => self.synchronous_cleanup.extend(cleanup),
                    Err(error) => self.fail_query(error),
                }
            }
        }

        if let Some(started) = started {
            let frame = started.deferred_value();
            let body = frame.and_then(|frame| frame.effects(&proof));
            let scheduled = body.as_ref().map_or(&[Effect::Unknown][..], EffectOutcomes::possible);

            let abandoned = frame
                .and_then(|frame| frame.cleanup_effects(false, &proof))
                .unwrap_or_else(|| vec![Effect::Unknown]);

            let failed = bray_base::sorted_unique_shared_slice(abandoned.into_iter().chain([Effect::Ambient]));

            // The scheduler must allow interference after publication. Before
            // publication fails, only the inactive capture environment runs cleanup.
            return Some(
                EffectOutcomes::new(scheduled.iter().cloned().chain([Effect::Ambient]))
                    .with_failure_prefixes([failed.clone(), failed]),
            );
        }

        let pure = contracts.has_pure_normal_effect_bound()
            && entry.is_some_and(|entry| self.execution.admits_normal_effect_bound(invocation, entry));

        if pure && self.publish {
            self.pure_effect_premises.insert(point.id());
        }

        Some(self.call_effect_outcomes(state, execution, invocation, contracts, (&admitted, pure), failure_prefixes))
    }

    /// Checks a callee's synchronous input cleanup against the argument that supplies it.
    fn call_cleanup(
        &self,
        execution: &crate::analysis::guarantee::ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
        entry: Option<&crate::ExecutionCallEvidence>,
        requirement: &bray_symbols::DependencyRequirement,
    ) -> crate::CheckerQueryResult<Vec<bray_symbols::DependencyRequirement>, C::UpstreamError> {
        let bray_symbols::DependencyRequirement::SynchronousInputCleanup { subject, ty } = requirement else {
            return Ok(vec![requirement.clone()]);
        };

        let value = (|| {
            let ordinal = self
                .execution
                .semantics
                .selections()
                .expression(invocation.expression()?)?
                .input_ordinal(subject.subject_root())?;

            crate::ValueName::argument(ordinal).value_in(&entry?.arguments)
        })();

        self.input_cleanup(execution, value, subject.projections(), *ty)
    }

    fn begin_await_transition(
        &mut self,
        state: &mut StorageFlowState,
        execution: &crate::analysis::guarantee::ExecutionState,
        operation: AnalysisOperationKind,
        failure_prefixes: &mut EffectRows,
    ) -> Option<EffectOutcomes> {
        let invocation = operation.occurrence();
        let expression = invocation.expression().expect("await transition retains its expression");
        let value = execution.admitted_receiver(invocation);
        let proof = execution.ordinary_proof();

        let Some(frame) = value.deferred_value().filter(|frame| !frame.unknown_possible(&proof)) else {
            state.memory.begin_transition(invocation);

            return None;
        };

        if let Some(task) = self.execution.observed_task_frame(execution, &value) {
            state.memory.begin_transition(invocation);

            // The suspended observer has yet to acquire a child result. If its
            // own run ends here, the child could already have executed any prefix.
            let envelope = task
                .cleanup_effects(false, &proof)
                .and_then(|cleanup| task_effects(task.effects(&proof), cleanup))
                .unwrap_or_else(|| EffectOutcomes::new([Effect::Unknown]));

            let performed = bray_base::sorted_unique_shared_slice(envelope.possible().iter().cloned());

            return Some(envelope.with_failure_prefixes([performed.clone(), performed]).with_normal([]));
        }

        let panic = DependencyFailureKind::Panic;

        for row in self.execution.invocation_failure_rows(execution, invocation, panic).flatten() {
            if let Some(effects) = frame.failure_effects(&proof, panic, Some(row)) {
                failure_prefixes.insert(StorageEffectRow::Abnormal(panic, row), effects.into());
            }

            if let Some(cells) = frame.cell_changes(&proof, Some((panic, Some(row)))) {
                failure_prefixes.insert(StorageEffectRow::AbnormalCells(panic, row), cells);
            }
        }

        self.prepare_deferred_result(state, expression, frame, &proof, 0);

        let effects = frame.effects(&proof)?;
        let cancellation = DependencyFailureKind::Cancellation;
        let capture_cleanup = frame.cleanup_effects(false, &proof).unwrap_or_else(|| vec![Effect::Unknown]);

        let cancelled =
            bray_base::sorted_unique_shared_slice(effects.failure(cancellation).iter().cloned().chain(capture_cleanup));

        let panicked = bray_base::sorted_unique_shared_slice(effects.failure(panic).iter().cloned());

        Some(effects.with_failure_prefixes([panicked, cancelled]))
    }

    fn prepare_deferred_result(
        &self,
        state: &mut StorageFlowState,
        expression: bray_bound_tree::BoundExpressionId,
        frame: &crate::ExecutionDeferredValue,
        proof: &crate::execution_guarantees::ExecutionProof<'_>,
        depth: usize,
    ) {
        let mut result = self
            .expression_result_storage(expression)
            .expect("await retains its checked result storage");

        if depth > 0 {
            result.projections = result
                .projections
                .iter()
                .copied()
                .chain(std::iter::repeat_n(self.execution.task_completed_payload(), depth))
                .collect();
        }

        self.stage_frame_storage_outputs(state, expression.into(), &result, frame, proof);

        if let Some(cells) = frame.cell_changes(proof, None) {
            state.memory.stage_cell_changes(expression.into(), &cells);
        }

        self.stage_deferred_report_payloads(state, expression.into(), result, frame, proof);
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn apply_task_observation(
        &mut self,
        state: &mut StorageFlowState,
        point: &crate::analysis::model::AnalysisOperation,
        selection: &crate::analysis::guarantee::TaskSelection,
    ) -> Option<std::sync::Arc<bray_bound_tree::ReportDependencies>> {
        use bray_bound_tree::{StorageMutation, StorageTaskOutcome};

        let execution = state.execution.as_ref().expect("reached completion retains execution facts");

        let outcome = selection.outcome;
        let operation = point.kind();
        let occurrence = operation.occurrence();
        let expression = occurrence.expression().expect("task observation retains its await expression");
        let proof = execution.ordinary_proof();

        let mut panic_report = match outcome {
            StorageTaskOutcome::Abnormal { kind: DependencyFailureKind::Panic, .. } => {
                self.execution.observed_task_reports(execution, expression, outcome)
            }
            _ => None,
        };

        let widened_panics = if outcome == StorageTaskOutcome::Widened {
            self.execution.widened_task_panics(execution, expression)
        } else {
            Vec::new()
        };

        let body = if matches!(outcome, StorageTaskOutcome::Abnormal { .. }) {
            None
        } else {
            self.execution.deferred_body(execution, execution.admitted_receiver(occurrence))
        };

        let resolved = match outcome {
            StorageTaskOutcome::Completed { .. } => body
                .as_ref()
                .and_then(|(_, _, frame)| frame.effects(&proof).map(|effects| effects.normal().to_vec())),
            StorageTaskOutcome::Abnormal { depth, kind, row } => self
                .execution
                .observed_task_at(execution, expression, depth)
                .and_then(|frame| frame.failure_effects(&proof, kind, row)),
            StorageTaskOutcome::Widened => self
                .execution
                .awaited_task_frame(execution, expression)
                .and_then(|frame| frame.effects(&proof))
                .map(|effects| effects.possible().to_vec()),
        };

        let mut resolved = resolved.unwrap_or_else(|| vec![Effect::Unknown]);

        resolved.push(Effect::Ambient);

        let roots = self.invocation_roots(&state.memory, execution.admitted_call(occurrence));

        let cells = if let StorageTaskOutcome::Abnormal { depth, kind, row } = outcome {
            self.execution
                .observed_task_at(execution, expression, depth)
                .and_then(|frame| frame.cell_changes(&proof, Some((kind, row))))
        } else {
            None
        };

        let effects = self
            .resolve_effect_prefix(state, operation, execution, Some(resolved.into()), cells, &roots)
            .expect("observing a running task has at least its scheduling effects");

        if let Some((_, depth, body)) = &body {
            // Stage the actual selected body's value on its guarded payload path.
            let execution = state.execution.take().expect("task completion retains execution facts");

            self.prepare_deferred_result(state, expression, body, &execution.ordinary_proof(), *depth);
            state.execution = Some(execution);
        }

        let mutation = StorageMutation::TaskObservation { occurrence, operation: point.id(), outcome };

        let (_, retirements) = self.apply_effect_prefix(state, mutation, &effects);

        if self.publish {
            let guard = selection.guard();

            self.publish_operation_retirements(
                (point.id(), Some(&guard)),
                bray_bound_tree::StorageValueBoundary::Execution,
                retirements,
            );

            self.record_operation_invalidation(point.id(), guard, effects.invalidation);
        }

        let completed_depth = match outcome {
            StorageTaskOutcome::Abnormal { depth, .. } => Some(depth),
            StorageTaskOutcome::Completed { .. } => body.as_ref().map(|(_, depth, _)| *depth),
            StorageTaskOutcome::Widened => None,
        };

        if completed_depth.is_some() || !widened_panics.is_empty() {
            let root = Target::storage(
                self.expression_result_storage(expression)
                    .expect("task observation retains its checked output"),
            );

            let representation = self
                .request
                .available_compiler_known_symbols()
                .run_result_representation()
                .expect("task observation retains the checked RunResult representation");

            let panic_payload = StorageProjection::ActiveUnionPayloadField {
                variant: representation.panicked_variant(),
                field: representation.panicked_field(),
            };

            let completed = self.execution.task_completed_payload();

            if let Some(depth) = completed_depth {
                let mut selected = root.clone();

                for _ in 0..depth {
                    state
                        .memory
                        .stage_no_payload_alternative(occurrence, selected.project(&[panic_payload]));

                    selected = selected.project(&[completed]);
                }

                match outcome {
                    StorageTaskOutcome::Abnormal { kind: DependencyFailureKind::Cancellation, .. } => {
                        state
                            .memory
                            .stage_no_payload_alternative(occurrence, selected.project(&[panic_payload]));
                    }
                    StorageTaskOutcome::Abnormal { kind: DependencyFailureKind::Panic, .. } => {
                        if let Some(report) = &panic_report {
                            state.memory.stage_report(
                                occurrence,
                                root,
                                selected.project(&[panic_payload]),
                                std::sync::Arc::clone(report),
                                true,
                            );
                        }
                    }
                    _ => {}
                }
            } else {
                for (depth, report) in widened_panics {
                    let route = std::iter::repeat_n(completed, depth).chain([panic_payload]).collect::<Vec<_>>();

                    state.memory.stage_report(
                        occurrence,
                        root.clone(),
                        root.project(&route),
                        std::sync::Arc::clone(&report),
                        true,
                    );

                    if let Some(previous) = &mut panic_report {
                        previous.merge(&report, None);
                    } else {
                        panic_report = Some(report);
                    }
                }
            }
        }

        panic_report
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn call_attempt(
        &self,
        operation: AnalysisOperationKind,
    ) -> Option<bray_bound_tree::BoundExecutionSite> {
        match operation {
            AnalysisOperationKind::Suspension {
                occurrence,
                kind:
                    crate::analysis::model::AnalysisSuspensionKind::Await
                    | crate::analysis::model::AnalysisSuspensionKind::Yield,
            } => Some(occurrence),
            AnalysisOperationKind::Call { invocation, phase: AnalysisCallPhase::Attempt } => Some(invocation),
            AnalysisOperationKind::Bound(bray_bound_tree::AnyBoundNodeId::Expression(expression)) => {
                // Calls without an abnormal edge complete in one graph operation.
                let occurrence = expression.into();

                self.dependencies.calls().contains_key(&occurrence).then_some(occurrence)
            }
            _ => None,
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn assignment_mutation(
        &self,
        operation: AnalysisOperationKind,
        plan: bray_bound_tree::StorageAccessPlan,
        execution: &crate::analysis::guarantee::ExecutionState,
    ) -> DependencyMutationKind {
        let ty = self
            .storage
            .access(plan.access())
            .expect("assignment retains its checked access")
            .reached_type();

        if matches!(operation, AnalysisOperationKind::AssignmentInstall(_))
            && matches!(self.request.semantic_values().type_data(ty), TypeData::Nullable(_))
            && self
                .execution
                .invocation_value(execution, operation.occurrence())
                .known_presence()
                == Some(false)
        {
            return DependencyMutationKind::Clear;
        }

        if let bray_bound_tree::AnyBoundNodeId::Expression(expression) = operation.node()
            && let Some(bray_bound_tree::BoundExpression::Assignment(assignment)) =
                self.request.view().expression(expression)
            && assignment.operator() == bray_bound_tree::BoundAssignmentOperator::Assign
            && let [_, source] = assignment.operands()
            && self.nullable_is_absent(execution, *source, ty)
        {
            return DependencyMutationKind::Clear;
        }

        DependencyMutationKind::Replace(ty)
    }
}

pub(in crate::analysis::storage_flow::check::analysis) fn task_effects(
    effects: Option<EffectOutcomes>,
    cleanup: impl IntoIterator<Item = Effect>,
) -> Option<EffectOutcomes> {
    let effects = effects?;
    let cleanup = cleanup.into_iter().chain([Effect::Ambient]).collect::<Vec<_>>();

    let failed = bray_symbols::DependencyFailureKind::ALL
        .map(|kind| bray_base::sorted_unique_shared_slice(effects.failure(kind).iter().chain(&cleanup).cloned()));

    // Task scheduling and cleanup use the same captured descriptors on each outcome.
    Some(
        EffectOutcomes::new(effects.possible().iter().chain(&cleanup).cloned())
            .with_normal(effects.normal().iter().chain(&cleanup).cloned())
            .with_failure_prefixes(failed),
    )
}
