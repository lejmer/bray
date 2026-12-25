use bray_symbols::{PredicateDomain, SemanticValueStoreError};

use super::completions::Completions;
use super::model::{Assumptions, TrustedConditions};
use crate::flow::accesses::source;
use crate::flow::known::find::{BodyPremises, KnownFacts};
use crate::flow::known::requirements::EarlierValue;
use crate::flow::unproven::{
    EndedRequirement, UnprovenClauses, UnprovenPostcondition, UnprovenRequirement, UnprovenValue,
};

impl BodyPremises<'_> {
    /// Returns the trusted requirements of the body's calls, the trusted promises of its own declaration and the trusted
    /// requirements of the types of values that the body changes that no evidence establishes.
    ///
    /// Evidence comes from the body's own `requires`, from what its calls promise and from what the types of the values
    /// that it names require. Only evidence proves a trusted
    /// condition, and it ends where an operation can change what it speaks of or where the value that carries it is
    /// gone. An acknowledgement doesn't establish anything, so it makes no difference here.
    pub(in crate::flow) fn unproven_trusted_clauses(
        &self,
        known: &KnownFacts,
    ) -> Result<UnprovenClauses, SemanticValueStoreError> {
        let owners = self.terms.of_owners();
        let mut conditions = TrustedConditions::find(self, known, &owners)?;
        let calls = conditions.goals.len();

        let promises = (0..)
            .zip(self.clauses.ensures)
            .filter(|(_, promise)| promise.domain == PredicateDomain::Trusted)
            .collect::<Vec<_>>();

        if !promises.is_empty() || !self.clauses.vouched.is_empty() {
            let completions = Completions::of(self, &owners);
            let required = promises.iter().map(|(_, promise)| promise.condition).collect::<Vec<_>>();

            conditions.goals.extend(completions.goals(&conditions, &required)?);

            conditions.vouched = completions.vouched(&conditions, &owners, self.clauses.vouched)?;
        }

        let promised = conditions.goals.len();
        let values = conditions.add_value_goals(&owners)?;

        let before_kept = conditions.goals.len();
        let kept = conditions.add_kept_goals(&owners)?;

        let stored = conditions.stored_in_own_memory()?;

        // The body has nothing to prove, and nothing that it copies or moves takes a guarantee along.
        if conditions.goals.is_empty() && !conditions.have_witnesses() {
            return Ok(UnprovenClauses { values: stored, ..UnprovenClauses::default() });
        }

        conditions.rely_on_types()?;

        let (found, assumptions, unproven) = conditions.prove_goals();

        // A call or a completion that needs what an earlier call lacked already says nothing new.
        let reported = if unproven.len() > 1 {
            let assumptions = Assumptions {
                kept: assumptions.kept.clone(),
                goals: unproven.iter().copied().collect(),
            };

            let found = conditions.find_evidence(&assumptions);

            conditions.unproven_parts(&found, &assumptions, conditions.numbered(&unproven))
        } else {
            conditions.unproven_parts(&found, &assumptions, conditions.numbered(&unproven))
        };

        let flow = found.flow(&conditions, &assumptions);

        let mut clauses = UnprovenClauses {
            transferred_witnesses: conditions.transferred_witnesses(&found, &flow, &owners),
            values: stored,
            ..UnprovenClauses::default()
        };

        let is_shown = |point, value: &EarlierValue| flow.shows(&found, point, value);
        let mut reported_values = Vec::new();

        for (number, part) in reported {
            let goal = &conditions.goals[number];

            let ends = flow.evidence_ends(&found, goal, &owners);

            if let Some(position) = number.checked_sub(before_kept).map(|kept_goal| kept[kept_goal]) {
                let last = ends.last().copied().unwrap_or(goal.location);

                clauses.ended_requirements.push(EndedRequirement {
                    clause: position,
                    at: self.requirement_point(last, goal.location),
                    evidence_ends: ends.into_iter().filter_map(|location| source(self.unit, location)).collect(),
                });

                continue;
            }

            if let Some(value) = number.checked_sub(promised).map(|value| &values[value]) {
                // The first change that breaks what a value has to satisfy says all there is to say, and so does one of
                // several values of a type at the same place.
                let contents = &goal.value.as_ref().expect("a goal about a value names it").contents;

                let unproven = UnprovenValue {
                    is_only_reached: goal.assumed.is_some(),
                    ..self.unproven_value(value, Some(ends), is_shown)?
                };

                if !unproven.adds_to(&mut clauses.values) && !reported_values.contains(&(contents, value.condition)) {
                    clauses.values.push(unproven);
                }

                reported_values.push((contents, value.condition));

                continue;
            }

            let evidence_ends = ends.into_iter().filter_map(|location| source(self.unit, location)).collect();

            match number.checked_sub(calls) {
                None => {
                    let requirement = &conditions.requirements[number];

                    // Naming the part that nothing proves tells more than naming all of a condition with several.
                    let missing = requirement.condition.and_then(|condition| {
                        let parts = self.evident_parts(condition).collect::<Vec<_>>();

                        (parts.len() > 1).then(|| parts[part])
                    });

                    clauses
                        .requirements
                        .push(UnprovenRequirement { missing, evidence_ends, ..requirement.clone() });
                }
                Some(promise) => clauses.postconditions.push(UnprovenPostcondition {
                    clause: promises[promise % promises.len()].0,
                    source: source(self.unit, goal.location),
                    evidence_ends,
                }),
            }
        }

        // What says nothing new can still name a better place where a value has to satisfy its type.
        for (number, goal) in conditions.numbered(&unproven).filter(|(number, _)| *number < before_kept) {
            if let Some(value) = number.checked_sub(promised).map(|value| &values[value]) {
                let ends = flow.evidence_ends(&found, goal, &owners);

                self.unproven_value(value, Some(ends), is_shown)?.adds_to(&mut clauses.values);
            }
        }

        Ok(clauses)
    }
}
