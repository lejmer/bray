use bray_bound_tree::BoundOperator;
use bray_symbols::{GenericSubstitutionId, PredicateDefinitionSymbolId};

use super::model::{Available, EvidenceFlow};
use crate::body::dense::DenseIndex;
use crate::execution_guarantees::Facts;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What a condition says about a number of values from a pointer on.
pub(super) type CountedClaim = (PredicateDefinitionSymbolId, GenericSubstitutionId);

impl EvidenceFlow<'_, '_> {
    pub(super) fn is_available(&self, condition: &ExecutionCondition, available: &Available) -> bool {
        self.ids.get(condition).is_some_and(|id| available.evidence.contains(*id))
    }

    /// Whether evidence proves a trusted condition, together with what else holds.
    pub(super) fn proves(&self, facts: &mut Facts, available: &Available, condition: &ExecutionCondition) -> bool {
        if let ExecutionConditionKind::Operation(BoundOperator::LogicalAnd, parts) = condition.kind() {
            return parts.iter().all(|part| self.proves(facts, available, part));
        }

        self.premises.decide(facts, condition) == Some(true) || self.covers(facts, available, condition)
    }

    /// Splits a condition about a number of values from a pointer on into what it says of them, and the pointer and the
    /// number.
    pub(super) fn counted<'a>(
        &self,
        condition: &'a ExecutionCondition,
    ) -> Option<(CountedClaim, &'a [ExecutionCondition; 2])> {
        let ExecutionConditionKind::Trusted(claimed) = condition.kind() else {
            return None;
        };

        let ExecutionConditionKind::Predicate(predicate, substitution, arguments) = claimed.kind() else {
            return None;
        };

        let known = self.premises.groups.types().memory_predicate(*predicate)?;

        known
            .has_count
            .then(|| arguments.as_ref().try_into().ok())
            .flatten()
            .map(|arguments| ((*predicate, *substitution), arguments))
    }

    /// Adds what the evidence says to the facts of a proof.
    pub(super) fn add_to(&self, facts: &mut Facts, available: &Available) {
        for id in available.evidence.iter() {
            self.premises.add(facts, &(self.evidence[id.index()].condition.clone(), true));
        }
    }

    /// Whether evidence about a number of values shows a condition about as many of them or fewer.
    fn covers(&self, facts: &mut Facts, available: &Available, condition: &ExecutionCondition) -> bool {
        let Some((claim, [pointer, count])) = self.counted(condition) else {
            return false;
        };

        let mut parts = Vec::new();

        for id in available.evidence.iter() {
            add_trusted_parts(&self.evidence[id.index()].condition, &mut parts);
        }

        parts.into_iter().any(|part| {
            let Some((known, [start, extent])) = self.counted(part) else {
                return false;
            };

            let mut holds = |condition| self.premises.decide(facts, &condition) == Some(true);

            known == claim
                && (start == pointer || holds(ExecutionCondition::value_alias(start.clone(), pointer.clone())))
                && holds(ExecutionCondition::operation(
                    BoundOperator::LessEqual,
                    vec![count.clone(), extent.clone()],
                ))
                && holds(part.clone())
        })
    }
}

/// Adds the trusted conditions that a condition is made of.
pub(super) fn add_trusted_parts<'a>(condition: &'a ExecutionCondition, into: &mut Vec<&'a ExecutionCondition>) {
    match condition.kind() {
        ExecutionConditionKind::Trusted(_) => into.push(condition),
        ExecutionConditionKind::Operation(..) => {
            condition.children().for_each(|part| add_trusted_parts(part, into));
        }
        _ => {}
    }
}
