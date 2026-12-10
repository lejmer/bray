use std::sync::Arc;

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::model::AnalysisOperationKind;
use crate::analysis::storage_flow::model::StorageFlowState;
use bray_bound_tree::ReportDependencies;

impl<'analysis, C: CheckerRequestContext + ?Sized> StorageFlowCollector<'analysis, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn collect_lifecycle_reports(
        &mut self,
        state: &mut StorageFlowState,
        operation: AnalysisOperationKind,
        call: &crate::analysis::guarantee::LifecycleInvocation<'_>,
        normal: Option<usize>,
        failure: Option<(bray_symbols::DependencyFailureKind, Option<usize>)>,
    ) {
        let request = self.request;
        let execution = self.execution;

        // A report keeps only the dependencies whose path condition can hold on the row that produced it.
        let mut guard = execution.call_guard(Some(call.entry), call.contract.captured_values());

        let mut on_row = |row, report: &[bray_symbols::ReportRequirement]| {
            report
                .iter()
                .filter(|item| item.guard.is_none_or(|term| guard(row, None, term).is_some()))
                .map(|item| item.requirement.clone())
                .collect::<Vec<_>>()
        };

        let mut emit = |requirements: &[bray_symbols::DependencyRequirement], pending| {
            if let Some(report) = self.cleanup_report_snapshot(state, call.access, call.path, requirements) {
                state.retain_reports(self.report_boundary, report, pending);
            }
        };

        if let Some((kind, row)) = failure {
            let reports = call
                .contract
                .failure_outcomes()
                .into_iter()
                .flatten()
                .enumerate()
                .filter(|(index, outcome)| {
                    outcome.covers(kind)
                        && row.map_or_else(|| call.entry.admits_failure(*index), |selected| selected == *index)
                })
                .filter_map(|(index, outcome)| Some((index, outcome.report.as_deref()?)))
                .collect::<Vec<_>>();

            if !reports.is_empty() {
                let requirements = reports
                    .into_iter()
                    .flat_map(|(index, report)| {
                        on_row(bray_bound_tree::StorageEffectRow::Abnormal(kind, index), report)
                    })
                    .collect::<Vec<_>>();

                emit(&requirements, false);
            }

            return;
        }

        let reports = call
            .outcomes
            .iter()
            .filter(|(index, _, _)| normal.is_none_or(|selected| *index == selected))
            .filter_map(|(index, row, _)| Some((*index, row.report.as_deref()?)))
            .collect::<Vec<_>>();

        if !reports.is_empty() {
            let requirements = reports
                .into_iter()
                .flat_map(|(index, report)| on_row(bray_bound_tree::StorageEffectRow::Normal(index), report))
                .collect::<Vec<_>>();

            emit(&requirements, operation.is_normal_cleanup());
        }

        if !operation.is_normal_cleanup()
            && call.lifecycle.call.callable.definition().callable_symbol().kind() == bray_symbols::SymbolKind::Finalizer
            && crate::representation::type_representation(request, call.lifecycle.call.result.completion_type())
                == Some(bray_compiler_known::RepresentationRole::Result)
        {
            let representation = request
                .available_compiler_known_symbols()
                .result_representation()
                .expect("a fallible finalizer retains its checked Result representation");

            let returned = normal.and_then(|row| call.contract.captured_values()[row].result_variant());

            if returned != Some(representation.success_variant()) {
                emit(call.contract.requirements(), false);
            }
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn inactive_cleanup_report(
        &self,
        operation: AnalysisOperationKind,
        ty: bray_symbols::TypeId,
        captures: Option<&[bray_symbols::TypeId]>,
        received: bool,
    ) -> Option<(Vec<bray_symbols::DependencyRequirement>, bool)> {
        // A received open value may be an inactive future selected by its caller.
        let open = received && !self.request.semantic_values().type_is_concrete(ty);

        if !open
            && crate::representation::type_representation(self.request, ty)
                != Some(bray_compiler_known::RepresentationRole::Future)
            || matches!(
                operation,
                AnalysisOperationKind::ScopeExit {
                    phase: crate::analysis::model::AnalysisScopeExitPhase::TaskCancellationBroadcast,
                    ..
                }
            )
        {
            return None;
        }

        let dependencies = bray_symbols::DependencyRequirement::direct(
            bray_symbols::DependencySubject::root(bray_symbols::DependencySubjectRoot::Receiver),
            bray_symbols::DependencyRequirementKind::ValueDependencies,
        );

        let requirements = match captures {
            Some(captures) => captures
                .iter()
                .map(|capture| {
                    // Each capture shares the same immutable owner-dependency path.
                    bray_symbols::DependencyRequirement::cleanup_dependencies(*capture, [dependencies.clone()])
                })
                .collect(),
            // A received open value carries these reports only when it is selected as a future.
            None if open => vec![bray_symbols::DependencyRequirement::cleanup_dependencies(
                ty,
                [dependencies],
            )],
            None => vec![dependencies],
        };

        // A receiver tail resolves its inactive futures in the source continuation.
        // Its normal incidents return through the body's pending collection.
        Some((requirements, operation.is_normal_cleanup()))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn cleanup_report_snapshot(
        &mut self,
        state: &StorageFlowState,
        access: bray_bound_tree::StorageAccessId,
        receiver: Option<&bray_bound_tree::StoragePath>,
        requirements: &[bray_symbols::DependencyRequirement],
    ) -> Option<Arc<ReportDependencies>> {
        if requirements.is_empty() {
            return Some(Arc::new(ReportDependencies::default()));
        }

        let contract = match crate::dependency::cleanup_report_contract(
            self.request,
            self.storage,
            access,
            receiver,
            requirements,
        ) {
            Ok(contract) => contract,
            Err(error) => {
                self.fail_query(error);

                return None;
            }
        };

        let root = self
            .storage
            .root_identity(access)
            .expect("cleanup report has its original receiver storage");

        let inputs = state
            .result_dependencies
            .owner_requirements(self.storage, root, self.formal_root(root));

        let portable =
            crate::dependency::map_requirements::<std::convert::Infallible>(requirements, &mut |subject, kind, _| {
                if subject.subject_root() != bray_symbols::DependencySubjectRoot::Receiver {
                    return Ok(vec![bray_symbols::DependencyRequirement::direct(
                        subject.clone(),
                        kind,
                    )]);
                }

                if kind == bray_symbols::DependencyRequirementKind::ValueDependencies {
                    return Ok(inputs.iter().cloned().collect());
                }

                Ok(vec![bray_symbols::DependencyRequirement::direct(
                    bray_symbols::DependencySubject::root(bray_symbols::DependencySubjectRoot::EvaluationStorage),
                    kind,
                )])
            })
            .expect("cleanup report requirements preserve checked variable bindings");

        Some(Arc::new(
            self.bind_report_dependencies(&contract, portable.into_iter().collect()),
        ))
    }
}
