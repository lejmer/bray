use bray_symbols::SemanticValueStoreError;

use super::model::{Assumptions, TrustedConditions};
use crate::body::known::find::{BodyPremises, KnownFacts};
use crate::body::obligations::UnprovenRequirement;

impl BodyPremises<'_> {
    /// Returns the trusted requirements of the body's calls that no evidence establishes.
    ///
    /// Evidence comes from the body's own `requires` and from what its calls promise. Only evidence proves a trusted
    /// condition, and it ends where an operation can change what it speaks of or where the value that carries it is
    /// gone. An acknowledgement doesn't establish anything, so it makes no difference here.
    pub(in crate::body) fn unproven_trusted_requirements(
        &self,
        known: &KnownFacts,
    ) -> Result<Vec<UnprovenRequirement>, SemanticValueStoreError> {
        let owners = self.terms.of_owners();
        let mut conditions = TrustedConditions::find(self, known, &owners)?;

        let (found, assumptions, unproven) = conditions.prove_goals();

        let mut reported = unproven.clone();

        // A call that needs what an earlier one lacked already says nothing new.
        if unproven.len() > 1 {
            let assumptions = Assumptions {
                kept: assumptions.kept.clone(),
                goals: unproven.iter().copied().collect(),
            };

            let found = conditions.find_evidence(&assumptions);

            reported = conditions.unproven(&found, &assumptions, conditions.numbered(&unproven));
        }

        let flow = found.flow(&conditions, &assumptions);

        Ok(reported
            .into_iter()
            .map(|goal| UnprovenRequirement {
                evidence_ends: flow.evidence_ends(&found, &conditions.goals[goal], &owners),
                ..conditions.requirements[goal].clone()
            })
            .collect())
    }
}
