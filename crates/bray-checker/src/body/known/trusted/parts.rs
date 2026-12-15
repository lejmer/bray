use bray_symbols::{PredicateDefinitionSymbolId, SemanticValueStoreError};

use super::kept::body_name;
use super::model::{Goal, TrustedConditions};
use crate::body::callees::visit_parts;
use crate::body::dataflow::BodyLocation;
use crate::body::known::find::{BodyPremises, KnownFacts};
use crate::{ExecutionCondition, ExecutionConditionKind};

impl BodyPremises<'_> {
    /// Whether trusted evidence that holds before `location` applies `predicate` to the values in `places`, such as
    /// `part_of` saying that a value was a part of another. The body establishes the evidence somewhere, as a whole or
    /// as a part of a condition such as one that holds only after some result, and it must still hold at `location`.
    pub(in crate::body) fn vouches(
        &self,
        known: &KnownFacts,
        location: BodyLocation,
        predicate: PredicateDefinitionSymbolId,
        places: &[&bray_ir::MirPlace],
    ) -> Result<bool, SemanticValueStoreError> {
        let owners = self.terms.of_owners();
        let mut conditions = TrustedConditions::find(self, known, &owners)?;

        let values = places
            .iter()
            .map(|place| owners.at(location, |terms| terms.place(place)))
            .collect::<Vec<_>>();

        let mut candidates = Vec::new();

        for evidence in &conditions.evidence {
            visit_parts(&evidence.condition, &mut |part| {
                if applies(part, predicate, &values) && !candidates.contains(part) {
                    candidates.push(part.clone());
                }
            });
        }

        if candidates.is_empty() {
            return Ok(false);
        }

        let first = conditions.goals.len();

        conditions.goals.extend(candidates.into_iter().map(|condition| Goal {
            location,
            required: vec![condition],
            evidence: Vec::new(),
            value: None,
        }));

        conditions.rely_on_types()?;

        let (_, _, unproven) = conditions.prove_goals();

        Ok((first..conditions.goals.len()).any(|goal| !unproven.contains(&goal)))
    }
}

/// Whether a trusted condition applies `predicate` to the values of `terms`.
fn applies(condition: &ExecutionCondition, predicate: PredicateDefinitionSymbolId, terms: &[ExecutionCondition]) -> bool {
    let ExecutionConditionKind::Trusted(claimed) = condition.kind() else {
        return false;
    };

    let ExecutionConditionKind::Predicate(claimed, _, arguments) = claimed.kind() else {
        return false;
    };

    *claimed == predicate
        && arguments.len() == terms.len()
        && arguments.iter().zip(terms).all(|(argument, term)| names(argument, term))
}

/// Whether an argument of evidence names the value of a term. Evidence speaks of the owners of the values that the body
/// names, and of the same parts of them.
fn names(argument: &ExecutionCondition, term: &ExecutionCondition) -> bool {
    match (argument.kind(), term.kind()) {
        (ExecutionConditionKind::Projection(part, argument), ExecutionConditionKind::Projection(term_part, term)) => {
            part == term_part && names(argument, term)
        }
        _ => body_name(argument).is_some_and(|name| body_name(term) == Some(name)),
    }
}
