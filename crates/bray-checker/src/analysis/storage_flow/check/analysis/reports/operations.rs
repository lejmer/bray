use std::sync::Arc;

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::model::{AnalysisCallPhase, AnalysisOperation, AnalysisOperationKind};
use crate::analysis::storage_flow::model::StorageFlowState;
use bray_bound_tree::ReportDependencies;
use bray_bound_tree::{BoundDependencySubject, BoundExecutionSite, CallReportOutput, SemanticSelection};

impl<'analysis, C: CheckerRequestContext + ?Sized> StorageFlowCollector<'analysis, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn retain_operation_reports(
        &mut self,
        state: &mut StorageFlowState,
        operation: AnalysisOperation,
        execution: &crate::analysis::guarantee::ExecutionState,
        task_outcome: Option<bray_bound_tree::StorageTaskOutcome>,
    ) {
        if let AnalysisOperationKind::Suspension {
            occurrence,
            kind: crate::analysis::model::AnalysisSuspensionKind::Await,
        } = operation.kind()
        {
            self.prepare_await_reports(state, execution, occurrence);
            return;
        }

        let (invocation, phase) = match operation.kind() {
            AnalysisOperationKind::Call { invocation, phase } => (invocation, phase),
            AnalysisOperationKind::Bound(bray_bound_tree::AnyBoundNodeId::Expression(expression))
                if matches!(
                    self.execution.semantics.selections().expression(expression),
                    Some(SemanticSelection::Call(_))
                ) || self.dependencies.calls().contains_key(&expression.into()) =>
            {
                self.prepare_call_reports(state, execution, expression.into());

                (expression.into(), AnalysisCallPhase::Completion)
            }
            AnalysisOperationKind::Bound(bray_bound_tree::AnyBoundNodeId::Expression(expression))
                if matches!(
                    self.request.view().expression(expression),
                    Some(bray_bound_tree::BoundExpression::Await(_))
                ) =>
            {
                (expression.into(), AnalysisCallPhase::Completion)
            }
            _ => return,
        };

        if phase == AnalysisCallPhase::Input {
            return;
        }

        if phase == AnalysisCallPhase::Attempt {
            self.prepare_call_reports(state, execution, invocation);
            return;
        }

        let pending = !matches!(invocation, BoundExecutionSite::ScopedExit(_)) || operation.is_normal_cleanup();

        let acquired = invocation.expression().and_then(|expression| match task_outcome {
            Some(bray_bound_tree::StorageTaskOutcome::Abnormal {
                kind: bray_symbols::DependencyFailureKind::Panic,
                ..
            }) => None,
            Some(outcome) => self.execution.observed_task_reports(execution, expression, outcome),
            None => {
                self.execution
                    .awaited_report_dependencies(execution, expression, CallReportOutput::Completed, None)
            }
        });

        if let Some(dependencies) = acquired {
            state
                .result_dependencies
                .prepare_reports(invocation, CallReportOutput::Completed, None, dependencies);
        }

        let outputs = execution.admitted_call(invocation).map(|entry| &entry.outputs);

        self.retain_selected_reports(state, invocation, CallReportOutput::Completed, pending, |row| {
            outputs.is_none_or(|outputs| outputs.is_admitted(row))
        });
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn retain_scoped_result_incident(
        &mut self,
        state: &mut StorageFlowState,
        transfer: crate::analysis::model::ScopedResultTransfer,
        pending: bool,
    ) {
        let contract = self.dependencies.calls()[&transfer.invocation].result();
        let requirements = state.result_dependencies.take_value(transfer.invocation);
        let mut dependencies = self.bind_report_dependencies(contract, requirements);

        if let Some(source) = transfer.source {
            let ty = self.storage.identity_type(source).expect("scoped exit retains its result type");

            for (slot, target) in state.memory.reference_targets(source) {
                if slot.projections.first() != Some(&transfer.projection) {
                    continue;
                }

                let (origins, _) = state.memory.effect_origins(target);

                for target in origins {
                    match self.retained_borrow_access(slot, &target.origin, ty) {
                        Ok(Some(access)) => {
                            dependencies.storage.insert(access);
                            dependencies.subjects.insert(BoundDependencySubject::StorageAccess(access));

                            dependencies
                                .subjects
                                .extend(self.storage.root_identity(access).map(BoundDependencySubject::Storage));
                        }
                        Ok(None) => {}
                        Err(error) => {
                            self.fail_query(error);
                            return;
                        }
                    }
                }
            }
        }

        state.retain_reports(self.report_boundary, Arc::new(dependencies), pending);
    }

    pub(in crate::analysis::storage_flow) fn propagate_run_report(
        &self,
        state: &mut StorageFlowState,
        expression: bray_bound_tree::BoundExpressionId,
    ) {
        let Some(bray_bound_tree::BoundExpression::Structured(operation)) = self.request.view().expression(expression)
        else {
            unreachable!("run propagation retains its checked expression");
        };

        let Some(SemanticSelection::Propagation(bray_bound_tree::SelectedPropagation::CurrentRun {
            panicked: (variant, field),
            ..
        })) = self.execution.semantics.selections().expression(expression)
        else {
            unreachable!("run propagation retains the checked panic payload");
        };

        let operand = *operation
            .operands()
            .first()
            .expect("run propagation retains its evaluated operand");

        let projection =
            bray_bound_tree::StorageProjection::ActiveUnionPayloadField { variant: *variant, field: *field };

        let actual = match self.expression_reference(state, operand) {
            Some(crate::analysis::storage_flow::memory::Source::Value(value)) => state
                .memory
                .report_dependencies(&value.project(&[projection]))
                .map(|(dependencies, complete)| (Arc::clone(dependencies), complete)),
            _ => None,
        };

        let requirements = state.result_dependencies.take_value(operand.into());

        let dependencies = match actual {
            Some((dependencies, true)) => dependencies,
            possible => {
                let mut dependencies = Arc::new(ReportDependencies {
                    subjects: self.liveness.retained_by(operand).collect(),
                    requirements: requirements.into_iter().collect(),
                    ..Default::default()
                });

                if let Some((possible, _)) = possible {
                    dependencies.merge(&possible, None);
                }

                dependencies
            }
        };

        state.retain_reports(self.report_boundary, dependencies, false);
    }

    pub(in crate::analysis::storage_flow) fn publish_caught_value(
        &self,
        state: &mut StorageFlowState,
        expression: bray_bound_tree::BoundExpressionId,
        outcome: crate::analysis::model::AnalysisCaughtResult,
        report: Option<Arc<ReportDependencies>>,
    ) {
        use crate::analysis::model::AnalysisCaughtResult;
        use crate::analysis::storage_flow::memory::Target;
        use bray_bound_tree::StorageProjection::ActiveUnionPayloadField;

        if let Some(report) = &report {
            state
                .result_dependencies
                .publish_catch_value(expression, report.requirements.items().cloned().collect());
        }

        let Some(place) = self.expression_result_storage(expression) else {
            return;
        };

        let representation = self
            .request
            .available_compiler_known_symbols()
            .result_representation()
            .expect("catch retains its checked Result representation");

        let success = ActiveUnionPayloadField {
            variant: representation.success_variant(),
            field: representation.success_field(),
        };

        let error = ActiveUnionPayloadField {
            variant: representation.error_variant(),
            field: representation.error_field(),
        };

        state.initialization.initialize(&place);
        state.memory.clear(&place);

        let root = Target::storage(place);
        let invocation = expression.into();

        let absent = match outcome {
            AnalysisCaughtResult::Completed(_) => error,
            AnalysisCaughtResult::Panicked => success,
        };

        state.memory.stage_no_payload_alternative(invocation, root.project(&[absent]));

        match outcome {
            AnalysisCaughtResult::Completed(Some(operand)) => {
                let requirements = state.result_dependencies.take_value(operand.into());

                state.result_dependencies.publish_catch_value(expression, requirements);

                if let Some(source) = self.expression_reference(state, operand) {
                    source.stage(&mut state.memory, invocation, root.project(&[success]));
                }
            }
            AnalysisCaughtResult::Panicked => {
                if let Some(report) = report {
                    let payload = root.project(&[error]);

                    state.memory.stage_report(invocation, root, payload, report, true);
                }
            }
            AnalysisCaughtResult::Completed(None) => {}
        }

        state.memory.complete_transition(invocation);
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn retain_failed_invocation_report(
        &mut self,
        state: &mut StorageFlowState,
        occurrence: BoundExecutionSite,
        kind: bray_symbols::DependencyFailureKind,
        accepts: impl Fn(usize) -> bool,
    ) {
        self.retain_selected_reports(state, occurrence, CallReportOutput::Abnormal(Some(kind)), false, accepts);
    }

    fn retain_selected_reports(
        &mut self,
        state: &mut StorageFlowState,
        occurrence: BoundExecutionSite,
        output: CallReportOutput,
        pending: bool,
        accepts: impl Fn(usize) -> bool,
    ) {
        let candidates = state.result_dependencies.take_report_candidates(occurrence, output);

        let Some(dependencies) = candidates.admitted(accepts) else {
            return;
        };

        // Scope checking and exported summaries consume the same formation snapshot.
        state.retain_reports(self.report_boundary, dependencies, pending);

        if !output.is_abnormal() {
            self.reporting_completions.insert(occurrence);
        }
    }

    fn prepare_await_reports(
        &mut self,
        state: &mut StorageFlowState,
        execution: &crate::analysis::guarantee::ExecutionState,
        occurrence: BoundExecutionSite,
    ) {
        let expression = occurrence.expression().expect("await has its source expression");

        let Some(bray_bound_tree::BoundExpression::Await(_)) = self.request.view().expression(expression) else {
            panic!("await suspension retains its consumed Future")
        };

        for kind in bray_symbols::DependencyFailureKind::ALL {
            let output = CallReportOutput::Abnormal(Some(kind));

            for row in self.execution.invocation_failure_rows(execution, occurrence, kind) {
                if let Some(dependencies) =
                    self.execution.awaited_report_dependencies(execution, expression, output, row)
                {
                    state.result_dependencies.prepare_reports(occurrence, output, row, dependencies);
                }
            }
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn deferred_report_dependencies(
        &self,
        transfer: &crate::dependency::ResultTransfer<'_, '_, C>,
        expression: bray_bound_tree::BoundExpressionId,
        source: Option<(
            BoundExecutionSite,
            &bray_bound_tree::BoundCallReport,
            &mut dyn FnMut(bray_symbols::ConstantTermId) -> Option<Option<bray_bound_tree::PathGuard>>,
        )>,
    ) -> Result<bray_bound_tree::ReportDependencies, crate::CheckerQueryError<C::UpstreamError>> {
        let Some((source, report, guard)) = source else {
            return Ok(bray_bound_tree::ReportDependencies {
                subjects: self.liveness.retained_by(expression).collect(),
                requirements: transfer.operand_dependencies(expression).cloned().collect(),
                ..Default::default()
            });
        };

        self.report_snapshot(transfer, source, report, guard)
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn stage_call_report_payloads(
        &mut self,
        state: &mut StorageFlowState,
        occurrence: BoundExecutionSite,
        call: &bray_bound_tree::BoundCallDependencyContracts,
        entry: Option<&crate::ExecutionCallEvidence>,
        admitted: &[(usize, &bray_symbols::CapturedValueOutcome)],
    ) {
        use crate::analysis::storage_flow::memory::Target;
        use bray_symbols::DependencySubject;

        if admitted.iter().all(|(_, outcome)| outcome.report_payloads.is_empty()) {
            return;
        }

        let Some(root) = self.invocation_result(occurrence).map(Target::storage) else {
            return;
        };

        let reports = call.reports();

        let transfer = crate::dependency::ResultTransfer::new(
            self.request,
            self.execution.semantics.types(),
            self.execution.semantics.selections(),
            self.patterns,
            self.values,
            self.storage,
            &mut state.result_dependencies,
        );

        let mut supports = std::collections::BTreeMap::<_, Arc<ReportDependencies>>::new();

        let mut guard = self.execution.call_guard(entry, call.captured_values());

        for (index, destination, report) in reports
            .payloads()
            .filter(|(index, _, _)| admitted.binary_search_by_key(index, |(index, _)| *index).is_ok())
        {
            let row = bray_bound_tree::StorageEffectRow::Normal(index);

            match self.report_snapshot(&transfer, occurrence, report, |term| guard(row, Some(destination), term)) {
                Ok(snapshot) => {
                    supports
                        .entry(destination)
                        .and_modify(|support| {
                            support.merge(&snapshot, None);
                        })
                        .or_insert_with(|| Arc::new(snapshot));
                }
                Err(error) => {
                    self.fail_query(error);
                    return;
                }
            }
        }

        for (destination, support) in supports {
            let Some(path) = self.invocation_logical_path(occurrence, destination) else {
                continue;
            };

            let complete = admitted
                .iter()
                .all(|(_, outcome)| outcome.accounts_for_report_payload(destination, DependencySubject::contains));

            state
                .memory
                .stage_report(occurrence, root.clone(), Target::storage(path), support, complete);
        }
    }

    fn prepare_call_reports(
        &mut self,
        state: &mut StorageFlowState,
        execution: &crate::analysis::guarantee::ExecutionState,
        occurrence: BoundExecutionSite,
    ) {
        let Some(call) = self.dependencies.calls().get(&occurrence) else {
            return;
        };

        let reports = call.reports();

        let candidates = reports
            .completed()
            .map(|(row, report)| (CallReportOutput::Completed, Some(row), report))
            .chain(
                reports
                    .abnormal()
                    .map(|(row, kind, report)| (CallReportOutput::Abnormal(kind), Some(row), report)),
            );

        let mut guard = self.execution.call_guard(execution.admitted_call(occurrence), call.captured_values());

        for (output, row, report) in candidates {
            let transfer = crate::dependency::ResultTransfer::new(
                self.request,
                self.execution.semantics.types(),
                self.execution.semantics.selections(),
                self.patterns,
                self.values,
                self.storage,
                &mut state.result_dependencies,
            );

            // The guard of an abnormal row depends only on its index.
            let effect_row = match (output, row) {
                (CallReportOutput::Abnormal(kind), Some(row)) => bray_bound_tree::StorageEffectRow::Abnormal(
                    kind.unwrap_or(bray_symbols::DependencyFailureKind::Panic),
                    row,
                ),
                (_, row) => bray_bound_tree::StorageEffectRow::Normal(row.unwrap_or_default()),
            };

            match self.report_snapshot(&transfer, occurrence, report, |term| guard(effect_row, None, term)) {
                Ok(snapshot) => {
                    state
                        .result_dependencies
                        .prepare_reports(occurrence, output, row, std::sync::Arc::new(snapshot))
                }
                Err(error) => self.fail_query(error),
            }
        }
    }
}
