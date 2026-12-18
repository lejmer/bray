use bray_symbols::{PredicateDomain, SemanticValueStoreError};

use super::completions::Completions;
use super::model::{Assumptions, TrustedConditions};
use crate::body::accesses::source;
use crate::body::known::find::{BodyPremises, KnownFacts};
use crate::body::obligations::{UnprovenClauses, UnprovenPostcondition, UnprovenRequirement, UnprovenValue};

impl BodyPremises<'_> {
    /// Returns the trusted requirements of the body's calls, the trusted promises of its own declaration and the trusted
    /// requirements of the types of values that the body changes that no evidence establishes.
    ///
    /// Evidence comes from the body's own `requires`, from what its calls promise and from what the types of the values
    /// that it names require. Only evidence proves a trusted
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

        let promised_values = !self.clauses.vouched.is_empty() && self.requires_of_values(PredicateDomain::Trusted);

        if !promises.is_empty() || promised_values {
            let completions = Completions::of(self, &owners);
            let required = promises.iter().map(|(_, promise)| promise.condition).collect::<Vec<_>>();

            conditions.goals.extend(completions.goals(&conditions, &required)?);

            if promised_values {
                conditions.vouched = completions.vouched(&conditions, self.clauses.vouched)?;
            }
        }

        let promised = conditions.goals.len();
        let values = conditions.add_value_goals(&owners)?;

        conditions.rely_on_types()?;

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

        let mut clauses = UnprovenClauses {
            transferred_witnesses: conditions.transferred_witnesses(&found, &flow, &owners),
            ..UnprovenClauses::default()
        };

        let mut reported_values = Vec::new();

        for number in reported {
            let goal = &conditions.goals[number];

            if let Some(value) = number.checked_sub(promised).map(|value| &values[value]) {
                let unproven = UnprovenValue {
                    source: source(self.unit, goal.location),
                    declaration: value.declaration,
                    condition: value.condition,
                    trusted: true,
                };

                // The first place where a value lacks what its type requires says all there is to say.
                let owner = &goal.value.as_ref().expect("a goal about a value names it").owner;

                if !reported_values.contains(&(owner, value.condition)) {
                    reported_values.push((owner, value.condition));
                    clauses.values.push(unproven);
                }

                continue;
            }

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
