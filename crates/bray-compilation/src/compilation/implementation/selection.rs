use std::sync::Arc;

use bray_diagnostics::DiagnosticResult;
use bray_symbols::{
    CheckedConstraintKind, ImplementationInstanceData, ImplementationRequirementKey, ImplementationSelection,
    ImplementationSelectionCandidate, ImplementationSelectionQuery, ProofOutcome,
};

use super::super::Compilation;
use super::super::generic_constraint::ConstraintEvidence;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

impl Compilation {
    /// Returns the selected implementation witness for one exact requirement.
    pub fn implementation_selection_result(
        &self,
        key: ImplementationRequirementKey,
    ) -> Result<
        Arc<
            bray_diagnostics::DiagnosticResult<
                <ImplementationSelectionQuery as bray_symbols::SemanticQueryContract>::Value,
            >,
        >,
        FactQueryError,
    > {
        self.implementation_selection_result_with_cancellation(key, &self.state.cancellation)
    }

    pub(in crate::compilation) fn implementation_selection_result_with_cancellation(
        &self,
        key: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<
        Arc<
            bray_diagnostics::DiagnosticResult<
                <ImplementationSelectionQuery as bray_symbols::SemanticQueryContract>::Value,
            >,
        >,
        FactQueryError,
    > {
        let cell = self.state.implementation_selections.cell(key)?;

        let result = cell.get_or_compute(
            &self.state.fact_runtime,
            CompilationFactKey::ImplementationSelection(key),
            cancellation,
            || {
                self.compute_implementation_selection(key, ConstraintEvidence::default(), cancellation)
                    .map(Arc::new)
            },
        )?;

        Ok(Arc::clone(result))
    }

    /// Returns the implementation that a requirement selects where the `evidence` constraints hold.
    pub(in crate::compilation) fn implementation_selection_with_constraint_evidence(
        &self,
        key: ImplementationRequirementKey,
        evidence: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<Arc<DiagnosticResult<ImplementationSelection>>, FactQueryError> {
        // Nothing declared adds anything to what closed types say themselves.
        if evidence.is_empty() || self.requirement_is_concrete(key)? {
            return self.implementation_selection_result_with_cancellation(key, cancellation);
        }

        self.compute_implementation_selection(key, ConstraintEvidence::new(evidence), cancellation)
            .map(Arc::new)
    }

    pub(in crate::compilation) fn requirement_is_concrete(
        &self,
        requirement: ImplementationRequirementKey,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let application = values.trait_application_data(requirement.trait_application());

        Ok(values.type_is_concrete(requirement.subject())
            && values.substitution_is_concrete(application.substitution()))
    }

    /// Returns the implementation that a requirement selects where the `declared` constraints hold, or `None` when its
    /// type doesn't tell yet.
    pub(in crate::compilation) fn selected_implementation(
        &self,
        requirement: ImplementationRequirementKey,
        declared: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<Option<bray_symbols::ImplementationInstanceId>, FactQueryError> {
        // The caller chooses the implementation that satisfies a declared constraint.
        if declared.contains(&CheckedConstraintKind::TraitSatisfaction {
            subject: requirement.subject(),
            application: requirement.trait_application(),
        }) {
            return Ok(None);
        }

        let selection = self.implementation_selection_with_constraint_evidence(requirement, declared, cancellation)?;

        Ok(match selection.value() {
            ImplementationSelection::Selected(implementation) => Some(*implementation),
            _ => None,
        })
    }

    pub(in crate::compilation) fn compute_implementation_selection(
        &self,
        key: ImplementationRequirementKey,
        evidence: ConstraintEvidence<'_>,
        cancellation: &CancellationToken,
    ) -> Result<
        bray_diagnostics::DiagnosticResult<
            <ImplementationSelectionQuery as bray_symbols::SemanticQueryContract>::Value,
        >,
        FactQueryError,
    > {
        let candidates = self.implementation_candidate_set_result_with_cancellation(key, cancellation)?;

        let values = self.semantic_value_store()?;

        let mut applicable = Vec::new();
        let mut has_unknown = false;
        let mut diagnostics = candidates.diagnostics().clone();

        for candidate in candidates.value().candidates() {
            cancellation.check()?;

            // A search that needs the implementation for ever larger types never decides it.
            if self.implementation_search_grows(candidate.substitution())? {
                diagnostics.add(self.growing_implementation_diagnostic(
                    key,
                    candidate.implementation(),
                    cancellation,
                )?);

                has_unknown = true;

                continue;
            }

            let outcome = self.implementation_candidate_constraint_outcome_with_evidence(
                candidate,
                evidence,
                cancellation,
                &mut diagnostics,
            )?;

            match outcome {
                ProofOutcome::Proven => {}
                ProofOutcome::Unknown => {
                    has_unknown = true;

                    continue;
                }
                ProofOutcome::Disproven | ProofOutcome::Recovered => continue,
            }

            let instance = values
                .intern_implementation_instance(ImplementationInstanceData::new(
                    candidate.implementation(),
                    candidate.substitution(),
                ))
                .map_err(FactQueryError::SemanticValueStore)?;

            applicable.push(ImplementationSelectionCandidate::new(candidate.key().clone(), instance));
        }

        let selection = match (has_unknown, applicable.as_slice()) {
            (true, _) => ImplementationSelection::Deferred,
            (false, []) => ImplementationSelection::Unavailable,
            (false, [candidate]) => ImplementationSelection::Selected(candidate.instance()),
            (false, _) => ImplementationSelection::ambiguous(applicable).unwrap_or_else(|cause| {
                panic!(
                    "semantic ImplementationAmbiguity construction failed: requirement={:?}, cause={:?}",
                    key, cause
                )
            }),
        };

        Ok(DiagnosticResult::new(selection, diagnostics))
    }
}
