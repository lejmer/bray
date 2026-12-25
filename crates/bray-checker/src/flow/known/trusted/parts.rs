use std::collections::HashSet;

use bray_symbols::{PredicateDefinitionSymbolId, SemanticValueStoreError};

use super::kept::body_name;
use super::model::{Goal, TrustedConditions};
use crate::flow::callees::visit_parts;
use crate::flow::dataflow::BodyLocation;
use crate::flow::known::find::{BodyPremises, KnownFacts};
use crate::{ExecutionCondition, ExecutionConditionKind};

impl BodyPremises<'_> {
    /// Whether trusted evidence that holds before `location` applies `predicate` to the values in `places`, such as
    /// `part_of` saying that a value was a part of another. The body establishes the evidence somewhere, as a whole or
    /// as a part of a condition such as one that holds only after some result, and it must still hold at `location`.
    pub(in crate::flow) fn vouches(
        &self,
        known: &KnownFacts,
        vouched: &[ExecutionCondition],
        location: BodyLocation,
        predicate: PredicateDefinitionSymbolId,
        places: &[&bray_ir::MirPlace],
    ) -> Result<bool, SemanticValueStoreError> {
        let owners = self.terms.of_owners();

        let values = places
            .iter()
            .map(|place| owners.at(location, |terms| terms.place(place)))
            .collect::<Vec<_>>();

        // Most values have no evidence at all, which takes no proof.
        let candidates = vouched
            .iter()
            .filter(|part| applies(part, predicate, &values))
            .cloned()
            .collect::<Vec<_>>();

        if candidates.is_empty() {
            return Ok(false);
        }

        let mut conditions = TrustedConditions::find(self, known, &owners)?;
        let first = conditions.goals.len();

        conditions.goals.extend(candidates.into_iter().map(|condition| Goal {
            location,
            required: vec![condition],
            evidence: Vec::new(),
            value: None,
            assumed: None,
        }));

        conditions.rely_on_types()?;

        let (_, _, unproven) = conditions.prove_goals();

        Ok((first..conditions.goals.len()).any(|goal| !unproven.contains(&goal)))
    }

    /// Returns each trusted predicate that evidence applies to values, anywhere in the body.
    pub(in crate::flow) fn vouched(
        &self,
        known: &KnownFacts,
    ) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError> {
        let owners = self.terms.of_owners();
        let mut vouched = Vec::new();
        let mut seen = HashSet::new();

        let (conditions, _) = TrustedConditions::collect(self, known, &owners)?;

        for evidence in &conditions.evidence {
            visit_parts(&evidence.condition, &mut |part| {
                if matches!(part.kind(), ExecutionConditionKind::Trusted(_)) && seen.insert(part.clone()) {
                    vouched.push(part.clone());
                }
            });
        }

        Ok(vouched)
    }
}

/// Whether a trusted condition applies `predicate` to the values of `terms`.
fn applies(
    condition: &ExecutionCondition,
    predicate: PredicateDefinitionSymbolId,
    terms: &[ExecutionCondition],
) -> bool {
    let ExecutionConditionKind::Trusted(claimed) = condition.kind() else {
        return false;
    };

    let ExecutionConditionKind::Predicate(claimed, arguments) = claimed.kind() else {
        return false;
    };

    claimed.definition() == predicate
        && arguments.len() == terms.len()
        && arguments.iter().zip(terms).all(|(argument, term)| names(argument, term))
}

/// Whether an argument of evidence names the value of a term. Evidence speaks of the owners of the values that the body
/// names, and of the same parts of them. A value whose field the body wrote is the value it was with that field
/// replaced.
fn names(argument: &ExecutionCondition, term: &ExecutionCondition) -> bool {
    match (argument.kind(), term.kind()) {
        (ExecutionConditionKind::Projection(part, argument), ExecutionConditionKind::Projection(term_part, term)) => {
            part == term_part && names(argument, term)
        }
        (
            ExecutionConditionKind::Constructed(argument, fields),
            ExecutionConditionKind::Constructed(term, term_fields),
        ) => {
            names(argument, term)
                && fields.len() == term_fields.len()
                && fields
                    .iter()
                    .zip(term_fields.iter())
                    .all(|((field, value), (term_field, term_value))| field == term_field && names(value, term_value))
        }
        _ => body_name(argument).is_some_and(|name| body_name(term) == Some(name)),
    }
}
