use std::collections::BTreeSet;

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::liveness::dependency_subjects;
use crate::analysis::storage_flow::model::StorageFlowInput;
use bray_bound_tree::ReportDependencies;
use bray_bound_tree::{BoundDependencyContract, BoundDependencySubject, BoundExecutionSite};

impl StorageFlowInput {
    pub(in crate::analysis::storage_flow) fn prepare_report_dependencies<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: crate::CheckerUnitView<'_, C>,
        storage: &bray_bound_tree::StoragePlan,
        effects: &crate::analysis::liveness::OperationEffects,
        dependencies: &bray_bound_tree::CheckedDependencyContracts,
        cleanup: &crate::analysis::guarantee::CleanupPlan,
        selections: &bray_bound_tree::CheckedSemanticSelections,
    ) {
        let subjects = dependencies
            .calls()
            .iter()
            .flat_map(|(occurrence, call)| {
                call.report_contracts()
                    .chain(matches!(occurrence, BoundExecutionSite::ScopedExit(_)).then_some(call.result()))
            })
            .flat_map(|contract| {
                dependency_subjects(request, contract.requirements(), storage, effects.value_inputs(), selections)
                    .into_iter()
                    .chain(contract.required_subjects())
            })
            .collect::<BTreeSet<_>>();

        let mut roots = subjects
            .iter()
            .filter_map(|subject| match subject {
                BoundDependencySubject::Storage(root) => Some(*root),
                BoundDependencySubject::StorageAccess(access) => storage.root_identity(*access),
                BoundDependencySubject::BorrowCapability(borrow) => storage
                    .borrow_capability(*borrow)
                    .and_then(|borrow| storage.root_identity(borrow.access())),
                _ => None,
            })
            .collect::<BTreeSet<_>>();

        if dependencies.lifecycle_dependencies().values().any(|contract| {
            contract
                .captured_values()
                .iter()
                .filter_map(|outcome| outcome.report.as_deref())
                .chain(
                    contract
                        .failure_outcomes()
                        .into_iter()
                        .flatten()
                        .filter_map(|row| row.report.as_deref()),
                )
                .any(|requirements| !requirements.is_empty())
        }) {
            roots.extend(cleanup.requirements.entries().iter().map(|requirement| requirement.identity()));
        }

        roots.retain(|root| {
            !matches!(
                storage.identity(*root),
                Some(bray_bound_tree::StorageIdentity::InvocationInput { .. })
            )
        });

        if roots.is_empty() {
            return;
        }

        // A borrow occurrence produces a reference to the storage. What that reference
        // retains belongs to the borrowing value, not to the borrowed storage's value.
        let borrows = storage
            .access_plans()
            .iter()
            .filter(|plan| matches!(plan.purpose(), bray_bound_tree::StorageAccessPurpose::Borrow(_)))
            .map(|plan| plan.occurrence())
            .collect::<std::collections::BTreeSet<_>>();

        for plan in storage.access_plans() {
            if let Some(root) = storage.root_identity(plan.access())
                && roots.contains(&root)
                && !borrows.contains(&plan.occurrence())
            {
                let mut retained = effects.retained_by(plan.occurrence()).peekable();

                if retained.peek().is_some() {
                    self.value_dependencies.entry(root).or_default().extend(retained);
                }
            }
        }
    }
}

impl<'analysis, C: CheckerRequestContext + ?Sized> StorageFlowCollector<'analysis, C> {
    /// The dependencies of a callee report in this body, from the parts whose path condition can hold.
    pub(super) fn report_snapshot(
        &self,
        transfer: &crate::dependency::ResultTransfer<'_, '_, C>,
        occurrence: BoundExecutionSite,
        report: &bray_bound_tree::BoundCallReport,
        mut guard: impl FnMut(bray_symbols::ConstantTermId) -> Option<Option<bray_bound_tree::PathGuard>>,
    ) -> Result<bray_bound_tree::ReportDependencies, crate::CheckerQueryError<C::UpstreamError>> {
        let mut snapshot = ReportDependencies::default();

        for part in report.parts() {
            let Some(guard) = part.guard.map_or(Some(None), &mut guard) else {
                continue;
            };

            let requirements = transfer.report_values(occurrence, &part.requirements)?;

            snapshot.include_guarded(self.bind_report_dependencies(&part.storage, requirements), guard.as_ref());
        }

        Ok(snapshot)
    }

    pub(super) fn bind_report_dependencies(
        &self,
        contract: &BoundDependencyContract,
        requirements: BTreeSet<bray_symbols::DependencyRequirement>,
    ) -> ReportDependencies {
        let mut dependencies = ReportDependencies {
            requirements: requirements.into_iter().collect(),
            ..Default::default()
        };

        let subjects = &mut dependencies.subjects;
        let mut pending = contract.requirements().iter().collect::<Vec<_>>();

        while let Some(requirement) = pending.pop() {
            dependencies.storage.extend(requirement.retained_storage_access());

            match requirement {
                bray_bound_tree::BoundDependencyRequirement::Direct {
                    subject,
                    kind: bray_bound_tree::BoundDependencyRequirementKind::ValueDependencies,
                } => {
                    let root = match subject {
                        BoundDependencySubject::Storage(root) => Some(*root),
                        BoundDependencySubject::StorageAccess(access) => self.storage.root_identity(*access),
                        _ => None,
                    };

                    if let Some(root) = root {
                        subjects.extend(self.report_value_subjects(root));
                    } else {
                        subjects.extend(dependency_subjects(
                            self.request,
                            std::slice::from_ref(requirement),
                            self.storage,
                            self.values,
                            self.execution.semantics.selections(),
                        ));
                    }
                }
                bray_bound_tree::BoundDependencyRequirement::Value { source, path, ty } => {
                    let borrow_free = self.values.value_carries_no_borrows(*ty);

                    if let Some(value) = self.values.copied_value_source(
                        self.request,
                        self.storage,
                        self.execution.semantics.selections(),
                        *source,
                        path,
                        *ty,
                    ) {
                        subjects.extend(
                            self.liveness
                                .retained_by(value)
                                .filter(|subject| !borrow_free || !subject.is_storage_dependency()),
                        );

                        continue;
                    }

                    if let Some(root) = self.storage.root_identity(*source) {
                        subjects.extend(
                            self.report_value_subjects(root)
                                .filter(|subject| !borrow_free || !subject.is_storage_dependency()),
                        );
                    }
                }
                bray_bound_tree::BoundDependencyRequirement::Direct { .. } => {
                    subjects.extend(dependency_subjects(
                        self.request,
                        std::slice::from_ref(requirement),
                        self.storage,
                        self.values,
                        self.execution.semantics.selections(),
                    ));
                }
                bray_bound_tree::BoundDependencyRequirement::Guarded(guarded) => pending.extend(guarded.requirements()),
            }
        }

        dependencies
    }

    fn report_value_subjects(
        &self,
        root: bray_bound_tree::StorageIdentityId,
    ) -> impl Iterator<Item = BoundDependencySubject> + '_ {
        let input = match self.storage.identity(root) {
            Some(identity @ bray_bound_tree::StorageIdentity::InvocationInput { .. }) => {
                identity.definition_occurrence()
            }
            _ => None,
        };

        // The argument's evaluated value carries its own loans. Later uses of
        // its slot include the whole invocation and can include sibling inputs.
        input
            .into_iter()
            .flat_map(|site| self.liveness.retained_by(site))
            .chain(self.input.value_dependencies.get(&root).into_iter().flatten().copied())
    }
}
