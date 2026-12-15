use bray_symbols::{PredicateDefinitionSymbolId, SemanticValueStoreError};

use super::kept::body_name;
use super::model::{Goal, TrustedConditions};
use crate::body::dataflow::BodyLocation;
use crate::body::known::find::{BodyPremises, KnownFacts};
use crate::{ExecutionCondition, ExecutionConditionKind};

impl BodyPremises<'_> {
    /// Whether trusted evidence that holds before `location` says that `value` was a part of `owner`. The evidence is a
    /// `part_of` condition that the body establishes somewhere, and it must still hold at `location`.
    pub(in crate::body) fn vouches_part(
        &self,
        known: &KnownFacts,
        location: BodyLocation,
        value: &bray_ir::MirPlace,
        owner: &bray_ir::MirPlace,
        part_of: PredicateDefinitionSymbolId,
    ) -> Result<bool, SemanticValueStoreError> {
        let owners = self.terms.of_owners();
        let mut conditions = TrustedConditions::find(self, known, &owners)?;
        let value = owners.at(location, |terms| terms.place(value));
        let owner = owners.at(location, |terms| terms.place(owner));

        let candidates = conditions
            .evidence
            .iter()
            .filter(|evidence| speaks_of_part(&evidence.condition, part_of, &value, &owner))
            .map(|evidence| evidence.condition.clone())
            .collect::<Vec<_>>();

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

/// Whether a trusted condition says that `value` was a part of `owner`.
fn speaks_of_part(
    condition: &ExecutionCondition,
    part_of: PredicateDefinitionSymbolId,
    value: &ExecutionCondition,
    owner: &ExecutionCondition,
) -> bool {
    let ExecutionConditionKind::Trusted(claimed) = condition.kind() else {
        return false;
    };

    let ExecutionConditionKind::Predicate(predicate, _, arguments) = claimed.kind() else {
        return false;
    };

    *predicate == part_of && arguments.len() == 2 && names(&arguments[0], value) && names(&arguments[1], owner)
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
