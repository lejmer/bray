use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;
use bray_symbols::{DependencyProjection, DependencyRequirement, DependencySubject};

use super::{InterfaceConstantTermId, InterfaceIds};

/// Selected callable, signature and witnesses in the package interface.
pub type InterfaceCapturedCallable = bray_symbols::CapturedCallable<crate::InterfaceCallableInstanceId, crate::InterfaceTypeId,
    (crate::InterfaceTypeId, crate::InterfaceTraitApplicationId), crate::InterfaceImplementationInstanceId>;

/// Portable effect with interface-local subject, projection and type identities.
pub type InterfaceStorageEffect = bray_symbols::DependencyStorageEffect<
    DependencySubject<InterfaceIds>, DependencyProjection<InterfaceIds>, crate::InterfaceTypeId,
    super::InterfaceCallableInstanceId, (crate::InterfaceTypeId, super::InterfaceTraitApplicationId),
>;

/// Guarded normal values and ownership using interface-local identities.
pub type InterfaceNormalOutcome = bray_symbols::CapturedValueOutcome<DependencySubject<InterfaceIds>, InterfaceConstantTermId,
    DependencyProjection<InterfaceIds>, super::InterfaceStaticReference, InterfaceConstantTermId, super::InterfaceConstantProjection, InterfaceCapturedCallable, crate::InterfaceSymbolReference, DependencyRequirement<InterfaceIds>, InterfaceStorageEffect, DependencySubject<InterfaceIds>>;

/// An evaluated value bound to its caller-visible storage destination.
pub type InterfaceCapturedBinding = (DependencySubject<InterfaceIds>, bray_symbols::CapturedValueTemplate<InterfaceConstantTermId,
    DependencyProjection<InterfaceIds>, super::InterfaceStaticReference, InterfaceCapturedCallable, crate::InterfaceSymbolReference>);

/// One abnormal outcome using interface-local identities.
pub type InterfaceFailureOutcome = bray_symbols::CapturedFailureOutcome<InterfaceConstantTermId,
    Arc<[DependencyRequirement<InterfaceIds>]>, InterfaceStorageEffect, InterfaceCapturedBinding,
    DependencySubject<InterfaceIds>, DependencyProjection<InterfaceIds>>;

/// One normalized portable dependency contract.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceDependencyContract {
    pub(crate) captured_values: Arc<[InterfaceNormalOutcome]>,
    pub(crate) synchronous_cleanup: Arc<[DependencyRequirement<InterfaceIds>]>,
    pub(crate) normal_completion: bool,
    pub(crate) requirements: Arc<[DependencyRequirement<InterfaceIds>]>,
    pub(crate) failure_outcomes: Option<Arc<[InterfaceFailureOutcome]>>,
    pub(crate) effects: Arc<[InterfaceStorageEffect]>,
}

impl InterfaceDependencyContract {
    /// Records actual whole-value bindings produced by normal completion.
    pub fn with_captured_values(mut self, values: impl IntoIterator<Item = InterfaceNormalOutcome>) -> Self {
        self.captured_values = sorted_unique_shared_slice(values);

        self
    }

    /// Creates a dependency contract in canonical requirement order.
    pub fn new(requirements: impl IntoIterator<Item = DependencyRequirement<InterfaceIds>>) -> Self {
        Self {
            requirements: sorted_unique_shared_slice(requirements),
            captured_values: Arc::from([]),
            failure_outcomes: None,
            synchronous_cleanup: Arc::new([]),
            normal_completion: true,
            effects: sorted_unique_shared_slice(InterfaceStorageEffect::opaque_call()),
        }
    }

    /// Records dependencies of reports accompanying normal completion.
    /// Presence with no dependencies still denotes a possible report.
    pub fn with_completion_reports(
        mut self,
        requirements: impl IntoIterator<Item = DependencyRequirement<InterfaceIds>>,
    ) -> Self {
        let report = sorted_unique_shared_slice(requirements);

        if self.captured_values.is_empty() {
            self.captured_values = [InterfaceNormalOutcome::new(None, [])
                .with_effects(self.effects.iter().cloned()).with_report(Some(report))].into();
        } else {
            self.captured_values = sorted_unique_shared_slice(self.captured_values.iter().cloned()
                .map(|row| row.with_report(Some(Arc::clone(&report)))));
        }

        self
    }

    /// Describes a possible report from a callable whose failure prefix is opaque.
    pub fn with_abnormal_reports(
        self,
        requirements: impl IntoIterator<Item = DependencyRequirement<InterfaceIds>>,
    ) -> Self {
        self.with_failure_outcomes(Some([InterfaceFailureOutcome {
            kind: None,
            guard: None,
            report: Some(sorted_unique_shared_slice(requirements)),
            effects: None,
            cell_changes: None,
            writes: Arc::new([]),
            references: Arc::new([]),
            stored_values: Arc::new([]),
        }]))
    }

    /// Attaches the alternatives that can reach abnormal completion.
    pub fn with_failure_outcomes(mut self, outcomes: Option<impl IntoIterator<Item = InterfaceFailureOutcome>>) -> Self {
        self.failure_outcomes = outcomes.map(sorted_unique_shared_slice);

        self
    }

    pub(crate) fn all_requirements(&self) -> impl Iterator<Item = &DependencyRequirement<InterfaceIds>> {
        self.output_requirements().chain(self.synchronous_cleanup.iter())
    }

    pub(crate) fn output_requirements(&self) -> impl Iterator<Item = &DependencyRequirement<InterfaceIds>> {
        self.requirements
            .iter()
            .chain(
                self.captured_values.iter().flat_map(|row| row.report.iter().flat_map(|requirements| requirements.iter())),
            )
            .chain(self.captured_values.iter().flat_map(|row| row.report_payloads.iter())
                .flat_map(|payload| payload.requirements.iter()))
            .chain(
                self.failure_reports().flatten(),
            )
    }

    pub(crate) fn failure_reports(&self) -> impl Iterator<Item = &[DependencyRequirement<InterfaceIds>]> {
        self.failure_outcomes.as_deref().into_iter().flatten().filter_map(|row| row.report.as_deref())
    }

    /// Records whether execution can complete normally.
    pub fn with_normal_completion(mut self, possible: bool) -> Self {
        self.normal_completion = possible;

        self
    }

    pub(crate) fn cell_changes(&self) -> impl Iterator<Item = &InterfaceStorageEffect> {
        self.captured_values.iter().flat_map(|row| row.cell_changes.as_deref().into_iter().flatten())
            .chain(self.failure_outcomes.as_deref().into_iter().flatten()
                .flat_map(|row| row.cell_changes.as_deref().into_iter().flatten()))
    }

    /// Records cleanup that must be synchronous after generic substitution.
    pub fn with_synchronous_cleanup(
        mut self,
        requirements: impl IntoIterator<Item = DependencyRequirement<InterfaceIds>>,
    ) -> Self {
        self.synchronous_cleanup = sorted_unique_shared_slice(requirements);

        self
    }

    /// Returns deferred synchronous cleanup obligations.
    pub fn synchronous_cleanup(&self) -> &[DependencyRequirement<InterfaceIds>] {
        &self.synchronous_cleanup
    }

    /// Attaches the conservative transition envelope across all outcomes.
    pub fn with_effects(mut self, effects: impl IntoIterator<Item = InterfaceStorageEffect>) -> Self {
        self.effects = sorted_unique_shared_slice(effects);

        self
    }

}

#[cfg(test)]
mod tests {
    use bray_symbols::{
        DependencyRequirement, DependencyRequirementKind, DependencySubject, DependencySubjectRoot,
        SymbolOrdinal,
    };

    use super::{InterfaceDependencyContract, InterfaceIds};

    fn requirement(ordinal: u32, kind: DependencyRequirementKind) -> DependencyRequirement<InterfaceIds> {
        DependencyRequirement::direct(
            DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(ordinal))),
            kind,
        )
    }

    #[test]
    fn dependency_contract_canonicalizes_requirements() {
        let first = requirement(0, DependencyRequirementKind::StorageAlive);
        let second = requirement(1, DependencyRequirementKind::StorageInitialized);
        let contract = InterfaceDependencyContract::new([second.clone(), first.clone(), second.clone()]);

        assert_eq!(&*contract.requirements, &[first, second]);
    }
}
