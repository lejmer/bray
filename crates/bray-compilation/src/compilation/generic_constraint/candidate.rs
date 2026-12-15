use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    GenericConstraintObligationKey, GenericConstraintTemplate, ImplementationCandidate, ImplementationRequirementKey,
    ImplementationSelection, ProofOutcome, TraitApplicationId, TypeId,
};

use super::super::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

/// The trait constraints that a search for an implementation can rely on.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::compilation) struct ConstraintEvidence<'search> {
    /// The constraints of the generic declarations around the place that needs the implementation.
    declared: &'search [(TypeId, TraitApplicationId)],
    /// The requirements that the search already tries to satisfy.
    pending: &'search [ImplementationRequirementKey],
}

impl<'search> ConstraintEvidence<'search> {
    pub(in crate::compilation) const fn new(declared: &'search [(TypeId, TraitApplicationId)]) -> Self {
        Self { declared, pending: &[] }
    }
}

impl Compilation {
    pub(in crate::compilation) fn implementation_candidate_constraint_outcome_with_evidence(
        &self,
        candidate: &ImplementationCandidate,
        evidence: ConstraintEvidence<'_>,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<ProofOutcome, FactQueryError> {
        if self.implementation_candidate_constraints_are_established(candidate, evidence, cancellation)? {
            return Ok(ProofOutcome::Proven);
        }

        let values = self.semantic_value_store()?;

        let substitution = values.generic_substitution_data(candidate.substitution());

        let obligation = GenericConstraintObligationKey::new(substitution.owner(), candidate.substitution());

        match self.generic_constraint_satisfaction_with_cancellation(obligation, cancellation) {
            Ok(result) => {
                diagnostics.add_range(result.diagnostics().clone());

                Ok(*result.value())
            }
            Err(FactQueryError::Cycle(_)) => Ok(ProofOutcome::Unknown),
            Err(error) => Err(error),
        }
    }

    fn implementation_candidate_constraints_are_established(
        &self,
        candidate: &ImplementationCandidate,
        evidence: ConstraintEvidence<'_>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        if candidate.constraints().is_empty() {
            return Ok(true);
        }

        let values = self.semantic_value_store()?;

        for constraint in candidate.constraints() {
            let (subject, application) = match constraint {
                GenericConstraintTemplate::Resolved(constraint) => {
                    let bray_symbols::CheckedConstraintKind::TraitSatisfaction { subject, application } =
                        constraint.kind()
                    else {
                        return Ok(false);
                    };

                    let subject = values
                        .substitute_type(subject, candidate.substitution())
                        .map_err(FactQueryError::SemanticValueStore)?;

                    let application = values
                        .substitute_trait_application(application, candidate.substitution())
                        .map_err(FactQueryError::SemanticValueStore)?;

                    (subject, application)
                }
                GenericConstraintTemplate::TraitSatisfaction { subject, application, .. } => {
                    let resolved = self.resolve_trait_satisfaction_constraint(
                        subject,
                        application,
                        candidate.substitution(),
                        cancellation,
                    )?;

                    let Some(resolved) = resolved.value() else {
                        return Ok(false);
                    };

                    *resolved
                }
                GenericConstraintTemplate::Source { .. }
                | GenericConstraintTemplate::TypeEquality { .. }
                | GenericConstraintTemplate::Condition { .. } => {
                    return Ok(false);
                }
            };

            if !evidence.declared.contains(&(subject, application))
                && !self.evidence_selects_implementation(subject, application, evidence, cancellation)?
            {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Whether an implementation exists for a type that is still open because the declared constraints say enough about
    /// its parts.
    fn evidence_selects_implementation(
        &self,
        subject: TypeId,
        application: TraitApplicationId,
        evidence: ConstraintEvidence<'_>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let requirement = ImplementationRequirementKey::new(subject, application);

        if evidence.declared.is_empty()
            || evidence.pending.contains(&requirement)
            || self.requirement_is_concrete(requirement)?
        {
            return Ok(false);
        }

        let pending = [evidence.pending, &[requirement]].concat();

        let nested = ConstraintEvidence { declared: evidence.declared, pending: &pending };

        let selection = self.compute_implementation_selection(requirement, nested, cancellation)?;

        Ok(matches!(selection.value(), ImplementationSelection::Selected(_)))
    }
}
