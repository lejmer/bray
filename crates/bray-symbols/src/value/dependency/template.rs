use super::super::DependencyOwnedResult;
use crate::DependencyStorageEffect;
use std::sync::Arc;

use super::super::DependencyWitnessCarrier;

use bray_base::sorted_unique_shared_slice;

use crate::{SemanticIds, SymbolIds};

use super::reference::DependencyBorrowRelation;
use super::requirement::{DependencyCallOutput, DependencyRequirement};
use super::stored::DependencyStoredValue;
use super::subject::{DependencyProjection, DependencySubject};

impl DependencyContractTemplateData {
    /// Derives the ownership layout before selecting one normal exit.
    pub fn owned_result(&self) -> DependencyOwnedResult {
        super::super::CapturedValueOutcome::ownership_layout(&self.captured_values)
    }

    /// Guarantees supported by the same returned owner on every normal exit.
    pub fn common_carriers(&self) -> Arc<[DependencyWitnessCarrier]> {
        super::super::CapturedValueOutcome::common_carriers(&self.captured_values)
    }
}

/// A normalized source-independent dependency-contract template.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(family = Dependency, check = validate_envelope, finish = refresh_normal_effects)]
pub struct DependencyContractTemplateData<I: SemanticIds = SymbolIds> {
    #[semantic(set)]
    synchronous_cleanup: Arc<[DependencyRequirement<I>]>,
    normal_completion: bool,
    #[semantic(set)]
    requirements: Arc<[DependencyRequirement<I>]>,
    #[semantic(set)]
    failure_outcomes: Option<Arc<[super::super::FailureOutcome<I>]>>,
    #[semantic(set)]
    captured_values: Arc<[super::super::NormalOutcome<I>]>,
    effects: super::super::DependencyEffectOutcomes<super::super::StorageEffect<I>>,
}

impl<I: SemanticIds> DependencyContractTemplateData<I> {
    /// Records the actual whole-value expression produced by normal completion.
    pub fn with_captured_values(mut self, values: impl IntoIterator<Item = super::super::NormalOutcome<I>>) -> Self {
        self.captured_values = sorted_unique_shared_slice(values);

        self.refresh_normal_effects()
    }

    /// Returns the whole-value expression, with explicit unknown for lost precision.
    pub fn captured_values(&self) -> &[super::super::NormalOutcome<I>] {
        &self.captured_values
    }

    /// Derives possible stored-value dependencies across normal outcomes.
    pub fn stored_values(&self) -> Arc<[DependencyStoredValue<DependencySubject<I>>]> {
        super::super::CapturedValueOutcome::stored_dependencies(
            self.captured_values.iter(),
            DependencySubject::contains,
        )
    }

    /// Attaches dependencies of reports that can accompany normal completion.
    /// An empty set still records that an independently owned report can be produced.
    pub fn with_completion_reports(mut self, requirements: impl IntoIterator<Item = DependencyRequirement<I>>) -> Self {
        let report = sorted_unique_shared_slice(requirements);

        if self.captured_values.is_empty() {
            self.captured_values = [super::super::CapturedValueOutcome::new(None, [])
                .with_effects(self.normal_effects().iter().cloned())
                .with_report(Some(report))]
            .into();
        } else {
            self.captured_values = sorted_unique_shared_slice(
                self.captured_values
                    .iter()
                    .cloned()
                    .map(|row| row.with_report(Some(Arc::clone(&report)))),
            );
        }

        self
    }

    /// Returns report dependencies for normal completion, absent when no report is produced.
    pub fn completion_reports(&self) -> Option<Arc<[DependencyRequirement<I>]>> {
        super::super::CapturedValueOutcome::possible_report(self.captured_values.iter())
    }

    /// Describes a possible report from a callable whose failure prefix is opaque.
    pub fn with_abnormal_reports(self, requirements: impl IntoIterator<Item = DependencyRequirement<I>>) -> Self {
        self.with_failure_outcomes(Some([super::super::CapturedFailureOutcome {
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

    /// Records checked failure prefixes. An empty list proves no abnormal exit.
    pub fn with_failure_outcomes(
        mut self,
        outcomes: Option<impl IntoIterator<Item = super::super::FailureOutcome<I>>>,
    ) -> Self {
        self.failure_outcomes = outcomes.map(sorted_unique_shared_slice);

        self.refresh_normal_effects()
    }

    /// Returns reached failure rows, absent when the body's failure path is opaque.
    pub fn failure_outcomes(&self) -> Option<&[super::super::FailureOutcome<I>]> {
        self.failure_outcomes.as_deref()
    }

    /// Derives possible report dependencies across failure outcomes.
    pub fn abnormal_reports(&self) -> Option<Arc<[DependencyRequirement<I>]>> {
        let mut reports = self.failure_outcomes.as_deref()?.iter().filter_map(|row| row.report.as_ref());
        let first = reports.next()?;

        Some(sorted_unique_shared_slice(
            first.iter().chain(reports.flat_map(|report| report.iter())).cloned(),
        ))
    }

    /// Transforms requirements in every output while preserving report presence.
    pub fn try_map_requirements<E>(
        &self,
        mut map: impl FnMut(DependencyCallOutput, &[DependencyRequirement<I>]) -> Result<Vec<DependencyRequirement<I>>, E>,
    ) -> Result<Self, E> {
        let mut result = self.with_requirements(map(DependencyCallOutput::Value, self.requirements())?);

        if self
            .captured_values
            .iter()
            .any(|row| row.report.is_some() || !row.report_payloads.is_empty())
        {
            let rows = self
                .captured_values
                .iter()
                .cloned()
                .map(|row| {
                    let report = row
                        .report
                        .as_deref()
                        .map(|requirements| {
                            map(DependencyCallOutput::CompletionReport, requirements).map(sorted_unique_shared_slice)
                        })
                        .transpose()?;

                    let payloads = row
                        .report_payloads
                        .iter()
                        .map(|payload| {
                            Ok(super::super::CapturedReportPayload {
                                destination: payload.destination.clone(),
                                requirements: sorted_unique_shared_slice(map(
                                    DependencyCallOutput::Value,
                                    &payload.requirements,
                                )?),
                                complete: payload.complete,
                            })
                        })
                        .collect::<Result<Vec<_>, E>>()?;

                    Ok(row.with_report(report).with_report_payloads(payloads))
                })
                .collect::<Result<Vec<_>, E>>()?;

            result = result.with_captured_values(rows);
        }

        if let Some(rows) = self.failure_outcomes() {
            let rows = rows
                .iter()
                .cloned()
                .map(|row| {
                    let report = row
                        .report
                        .as_deref()
                        .map(|requirements| {
                            map(DependencyCallOutput::AbnormalReport, requirements).map(sorted_unique_shared_slice)
                        })
                        .transpose()?;

                    Ok(super::super::CapturedFailureOutcome { report, ..row })
                })
                .collect::<Result<Vec<_>, E>>()?;

            result = result.with_failure_outcomes(Some(rows));
        }

        result =
            result.with_synchronous_cleanup(map(DependencyCallOutput::SynchronousCleanup, self.synchronous_cleanup())?);

        Ok(result)
    }

    /// Enumerates the lifetime requirements of the result and of every report.
    pub fn lifetime_requirements(&self) -> impl Iterator<Item = &DependencyRequirement<I>> {
        self.requirements
            .iter()
            .chain(
                self.captured_values
                    .iter()
                    .flat_map(|row| row.report.iter().flat_map(|requirements| requirements.iter())),
            )
            .chain(
                self.captured_values
                    .iter()
                    .flat_map(|row| row.report_payloads.iter())
                    .flat_map(|payload| payload.requirements.iter()),
            )
            .chain(
                self.failure_outcomes()
                    .into_iter()
                    .flatten()
                    .filter_map(|row| row.report.as_deref())
                    .flatten(),
            )
    }

    /// Visits the exact cell changes present in a guarded normal or abnormal outcome.
    pub fn cell_changes(&self) -> impl Iterator<Item = &super::super::StorageEffect<I>> {
        self.captured_values()
            .iter()
            .flat_map(|row| row.cell_changes.as_deref().into_iter().flatten())
            .chain(
                self.failure_outcomes()
                    .into_iter()
                    .flatten()
                    .flat_map(|row| row.cell_changes.as_deref().into_iter().flatten()),
            )
    }

    /// Creates a template after deterministic sorting and deduplication.
    pub fn new(requirements: impl IntoIterator<Item = DependencyRequirement<I>>) -> Self {
        Self {
            requirements: sorted_unique_shared_slice(requirements),
            failure_outcomes: None,
            captured_values: Arc::new([]),
            effects: super::super::DependencyEffectOutcomes::new(DependencyStorageEffect::opaque_call()),
            synchronous_cleanup: Arc::new([]),
            normal_completion: true,
        }
    }

    /// Replaces requirements while retaining the checked reference, effect and completion summary.
    pub fn with_requirements(&self, requirements: impl IntoIterator<Item = DependencyRequirement<I>>) -> Self {
        Self {
            requirements: sorted_unique_shared_slice(requirements),
            failure_outcomes: self.failure_outcomes.as_ref().map(Arc::clone),
            // Transformations own a new contract while retaining the immutable checked summary.
            captured_values: Arc::clone(&self.captured_values),
            effects: self.effects.clone(),
            synchronous_cleanup: Arc::clone(&self.synchronous_cleanup),
            normal_completion: self.normal_completion,
        }
    }

    /// Records whether the checked body can produce a normal result.
    pub fn with_normal_completion(mut self, possible: bool) -> Self {
        self.normal_completion = possible;

        self.refresh_normal_effects()
    }

    /// False proves that execution has no normal result. Unknown callees default to true.
    pub const fn normal_completion(&self) -> bool {
        self.normal_completion
    }

    /// Restores the canonical form after a mapping that can merge distinct values, such as a
    /// substitution.
    pub fn canonical(self) -> Self {
        let values = self
            .captured_values
            .iter()
            .cloned()
            .map(super::super::CapturedValueOutcome::canonical);

        let captured_values = sorted_unique_shared_slice(values);

        let failure_outcomes = self.failure_outcomes.as_deref().map(|rows| {
            sorted_unique_shared_slice(rows.iter().cloned().map(super::super::CapturedFailureOutcome::canonical))
        });

        let possible = self.effects().to_vec();

        Self { captured_values, failure_outcomes, ..self }.with_possible_effects(possible)
    }

    /// Checks that the possible effects are exactly the effects of the outcomes.
    fn validate_envelope(&self) -> Result<(), bray_diagnostics::DiagnosticSemanticValueDefect> {
        if self.clone().refresh_normal_effects().effects() != self.effects() {
            return Err(bray_diagnostics::DiagnosticSemanticValueDefect::EffectEnvelope);
        }

        Ok(())
    }

    /// Derives the effects of each completion channel from the outcomes.
    fn refresh_normal_effects(mut self) -> Self {
        let mut effects = self.effects.with_unselected_outcomes();

        if !self.normal_completion {
            effects = effects.with_normal([]);
        } else if !self.captured_values.is_empty() {
            effects = effects.with_normal(self.captured_values.iter().flat_map(|row| row.effects.iter().cloned()));
        }

        if let Some(rows) = self.failure_outcomes()
            && rows.iter().all(|row| row.effects.is_some())
        {
            effects = effects.with_abnormal(rows.iter().filter_map(|row| row.effects.as_deref()).flatten().cloned());
        }

        self.effects = effects;

        self
    }

    /// Whether normal return preserves storage, independently of input ownership transfers.
    pub fn preserves_storage_on_normal_return(&self) -> bool {
        self.effects.preserves_storage_on_normal_return()
    }

    /// Derives established origins before selecting a normal outcome.
    pub fn borrows(&self) -> Arc<[DependencyBorrowRelation<DependencySubject<I>, DependencyProjection<I>>]> {
        super::super::CapturedValueOutcome::reference_origins(self.captured_values.iter(), DependencySubject::contains)
    }

    /// Attaches the conservative transition envelope, retaining every normal row.
    pub fn with_possible_effects(mut self, effects: impl IntoIterator<Item = super::super::StorageEffect<I>>) -> Self {
        self.effects =
            super::super::DependencyEffectOutcomes::new(DependencyStorageEffect::normalize(effects).iter().cloned());

        self.refresh_normal_effects()
    }

    /// Records remaining cleanup that must be admissible in a synchronous callee.
    /// These obligations survive forwarding through asynchronous callers.
    pub fn with_synchronous_cleanup(
        mut self,
        requirements: impl IntoIterator<Item = DependencyRequirement<I>>,
    ) -> Self {
        self.synchronous_cleanup = sorted_unique_shared_slice(requirements);

        self
    }

    /// Returns cleanup obligations to discharge after generic substitution.
    pub fn synchronous_cleanup(&self) -> &[DependencyRequirement<I>] {
        &self.synchronous_cleanup
    }

    /// Checks that outcomes record only exact typed cell changes, that possible effects
    /// establish no definite discharge, and that every effect route is valid. A failure names
    /// the defect and the effect that has it.
    pub fn check_storage_effects(
        &self,
    ) -> Result<(), (bray_diagnostics::DiagnosticSemanticValueDefect, &super::super::StorageEffect<I>)> {
        use bray_diagnostics::DiagnosticSemanticValueDefect as Defect;

        if let Some(effect) = self.cell_changes().find(|effect| !effect.is_cell_change()) {
            return Err((Defect::CellChangeKind, effect));
        }

        if let Some(effect) = self.effects().iter().find(|effect| effect.is_discharge()) {
            return Err((Defect::PossibleEffectDischarge, effect));
        }

        self.effects()
            .iter()
            .chain(self.cell_changes())
            .try_for_each(|effect| effect.check_route().map_err(|defect| (defect, effect)))
    }

    /// Returns possible mutations. An empty slice proves storage is unchanged.
    pub fn effects(&self) -> &[super::super::StorageEffect<I>] {
        self.effects.possible()
    }

    /// Returns possible transitions on normal completion.
    pub fn normal_effects(&self) -> &[super::super::StorageEffect<I>] {
        self.effects.normal()
    }

    /// Returns the normalized requirements.
    pub fn requirements(&self) -> &[DependencyRequirement<I>] {
        &self.requirements
    }
}

#[cfg(test)]
mod tests {
    use crate::SymbolOrdinal;

    use crate::{
        DependencyContractTemplateData, DependencyRequirement, DependencyRequirementKind, DependencySubject,
        DependencySubjectRoot,
    };

    #[test]
    fn storage_effect_checks_name_misplaced_cell_changes_and_discharges() {
        use bray_diagnostics::DiagnosticSemanticValueDefect as Defect;

        let effect = |kind| crate::DependencyStorageEffect::Direct {
            addressed: true,
            subject: DependencySubject::root(DependencySubjectRoot::Receiver),
            access_type: None,
            kind,
        };

        let write = effect(crate::DependencyMutationKind::Write);
        let store = crate::SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let ty = store
            .intern_type(crate::TypeData::tuple([]))
            .expect("fixture type must be interned");

        let discharge = effect(crate::DependencyMutationKind::Discharge(ty));

        let outcome = |cell_change| {
            <DependencyContractTemplateData>::new([]).with_captured_values([
                crate::NormalOutcome::new(None, []).with_cell_changes(Some([cell_change].into()))
            ])
        };

        assert_eq!(outcome(discharge.clone()).check_storage_effects(), Ok(()));

        assert_eq!(
            outcome(write.clone()).check_storage_effects(),
            Err((Defect::CellChangeKind, &write))
        );

        assert_eq!(
            <DependencyContractTemplateData>::new([])
                .with_possible_effects([discharge.clone()])
                .check_storage_effects(),
            Err((Defect::PossibleEffectDischarge, &discharge)),
        );
    }

    #[test]
    fn output_mapping_preserves_absence_and_normalizes_every_owned_output() {
        let input: DependencyRequirement = DependencyRequirement::direct(
            DependencySubject::root(DependencySubjectRoot::Receiver),
            DependencyRequirementKind::StorageAlive,
        );

        let template = DependencyContractTemplateData::new([])
            .with_completion_reports([input.clone()])
            .with_abnormal_reports([]);

        let mapped = template
            .try_map_requirements::<std::convert::Infallible>(|_, requirements| {
                Ok(requirements.iter().chain(requirements).cloned().collect())
            })
            .expect("fixture map requirements must succeed");

        assert_eq!(mapped, template);
        assert_eq!(mapped.lifetime_requirements().collect::<Vec<_>>(), [&input]);

        assert_ne!(
            <DependencyContractTemplateData>::new([]),
            DependencyContractTemplateData::new([]).with_completion_reports([])
        );

        assert!(
            <DependencyContractTemplateData>::new([])
                .try_map_requirements::<()>(|_, _| Ok(Vec::new()))
                .expect("fixture map requirements must succeed")
                .completion_reports()
                .is_none()
        );
    }

    #[test]
    fn dependency_templates_are_normalized() {
        let subject: DependencySubject =
            DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)));

        let requirement = DependencyRequirement::direct(subject, DependencyRequirementKind::StorageAlive);

        let template = DependencyContractTemplateData::new([requirement.clone(), requirement.clone()]);

        assert_eq!(template.requirements(), &[requirement]);
    }
    #[test]
    fn replacing_requirements_retains_the_checked_summary() {
        let subject: DependencySubject = DependencySubject::root(DependencySubjectRoot::Receiver);

        let relation = crate::DependencyBorrowRelation::new(
            Some(subject.clone()),
            DependencySubject::root(DependencySubjectRoot::Result),
            crate::DependencyReferenceKind::Borrow,
        );

        let write = crate::DependencyStorageEffect::Direct {
            addressed: true,
            subject: subject.clone(),
            kind: crate::DependencyMutationKind::Write,
            access_type: None,
        };

        let template = DependencyContractTemplateData::new([])
            .with_possible_effects([write.clone()])
            .with_captured_values([crate::CapturedValueOutcome::new(None, [])
                .with_effects([write])
                .with_storage([relation], [])])
            .with_completion_reports([])
            .with_abnormal_reports([DependencyRequirement::direct(
                subject.clone(),
                DependencyRequirementKind::StorageAlive,
            )]);

        let requirement = DependencyRequirement::direct(subject, DependencyRequirementKind::StorageAlive);

        let changed = template.with_requirements([requirement.clone(), requirement.clone()]);

        assert_eq!(changed.requirements(), &[requirement]);
        assert_eq!(changed.borrows(), template.borrows());
        assert_eq!(changed.effects(), template.effects());
        assert_eq!(changed.completion_reports().as_deref(), Some([].as_slice()));
        assert_eq!(changed.abnormal_reports(), template.abnormal_reports());
        assert!(changed.normal_completion());
        assert!(template.requirements().is_empty());
    }
}
