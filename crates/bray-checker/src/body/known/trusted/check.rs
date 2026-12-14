use bray_symbols::SemanticValueStoreError;

use super::completions::Completions;
use super::model::{Assumptions, TrustedConditions};
use crate::body::accesses::source;
use crate::body::known::find::{BodyPremises, KnownFacts};
use crate::body::obligations::{UnprovenClauses, UnprovenPostcondition, UnprovenRequirement};

impl BodyPremises<'_> {
    /// Returns the trusted requirements of the body's calls and the trusted promises of its own declaration that no
    /// evidence establishes.
    ///
    /// Evidence comes from the body's own `requires` and from what its calls promise. Only evidence proves a trusted
    /// condition, and it ends where an operation can change what it speaks of or where the value that carries it is
    /// gone. An acknowledgement doesn't establish anything, so it makes no difference here.
    pub(in crate::body) fn unproven_trusted_clauses(
        &self,
        known: &KnownFacts,
    ) -> Result<UnprovenClauses, SemanticValueStoreError> {
        let owners = self.terms.of_owners();
        let mut conditions = TrustedConditions::find(self, known, &owners)?;
        let calls = conditions.goals.len();

        let promises = (0..)
            .zip(self.clauses.ensures)
            .filter(|(_, promise)| promise.trusted)
            .collect::<Vec<_>>();

        if !promises.is_empty() {
            let required = promises.iter().map(|(_, promise)| promise.condition).collect::<Vec<_>>();
            let goals = Completions::of(self, &owners).goals(&conditions, &required)?;

            conditions.goals.extend(goals);
        }

        let (found, assumptions, unproven) = conditions.prove_goals();

        let mut reported = unproven.clone();

        // A call or a completion that needs what an earlier call lacked already says nothing new.
        if unproven.len() > 1 {
            let assumptions = Assumptions {
                kept: assumptions.kept.clone(),
                goals: unproven.iter().copied().collect(),
            };

            let found = conditions.find_evidence(&assumptions);

            reported = conditions.unproven(&found, &assumptions, conditions.numbered(&unproven));
        }

        let flow = found.flow(&conditions, &assumptions);
        let mut clauses = UnprovenClauses::default();

        for number in reported {
            let goal = &conditions.goals[number];
            let evidence_ends = flow.evidence_ends(&found, goal, &owners);

            match number.checked_sub(calls) {
                None => clauses.requirements.push(UnprovenRequirement {
                    evidence_ends,
                    ..conditions.requirements[number].clone()
                }),
                Some(promise) => clauses.postconditions.push(UnprovenPostcondition {
                    clause: promises[promise % promises.len()].0,
                    source: source(self.unit, goal.location),
                    evidence_ends,
                }),
            }
        }

        Ok(clauses)
    }
}
