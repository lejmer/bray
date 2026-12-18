use std::borrow::Cow;

use bray_bound_tree::BoundOperator;
use bray_symbols::{GenericSubstitutionId, PredicateDefinitionSymbolId};

use super::flow::EvidenceFlow;
use super::model::{Assumptions, ByType, EvidenceId, FoundEvidence, Goal, Standing, TrustedConditions, TrustedFact};
use crate::body::dataflow::BodyLocation;
use crate::body::dense::DenseIndex;
use crate::execution_guarantees::{Facts, Reach};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What a condition says about a number of values from a pointer on.
pub(super) type CountedClaim = (PredicateDefinitionSymbolId, GenericSubstitutionId);

impl TrustedConditions<'_, '_> {
    /// Finds the evidence of the body, with what its merges have to keep for the goals, and the goals that it doesn't
    /// establish.
    pub(super) fn prove_goals(&mut self) -> (FoundEvidence, Assumptions, Vec<usize>) {
        let goals = (0..self.goals.len()).collect::<Vec<_>>();

        loop {
            let assumptions = Assumptions::default();
            let found = self.find_evidence(&assumptions);

            // A promise can be what the guard of another one needs.
            if self.grant_promises(&found, &assumptions) {
                continue;
            }

            let unproven = self.unproven(&found, &assumptions, self.numbered(&goals));

            if unproven.is_empty() {
                return (found, assumptions, unproven);
            }

            let (found, assumptions) = self.find_with_merges(found, &unproven);

            if !self.grant_promises(&found, &assumptions) {
                let unproven = self.unproven(&found, &assumptions, self.numbered(&unproven));

                return (found, assumptions, unproven);
            }
        }
    }

    pub(super) fn numbered<'a>(&'a self, goals: &'a [usize]) -> impl Iterator<Item = (usize, &'a Goal)> {
        goals.iter().map(|goal| (*goal, &self.goals[*goal]))
    }

    /// Returns the numbers of those goals that no evidence establishes where they have to hold.
    pub(super) fn unproven<'a>(
        &self,
        found: &FoundEvidence,
        assumptions: &Assumptions,
        goals: impl IntoIterator<Item = (usize, &'a Goal)>,
    ) -> Vec<usize> {
        self.unproven_parts(found, assumptions, goals)
            .into_iter()
            .map(|(number, _)| number)
            .collect()
    }

    /// Returns the numbers of those goals that no evidence establishes where they have to hold, each with the position
    /// of the first of its parts that nothing proves.
    pub(super) fn unproven_parts<'a>(
        &self,
        found: &FoundEvidence,
        assumptions: &Assumptions,
        goals: impl IntoIterator<Item = (usize, &'a Goal)>,
    ) -> Vec<(usize, usize)> {
        let flow = found.flow(self, assumptions);
        let mut unproven = Vec::new();
        let mut goals = goals.into_iter().peekable();

        while let Some(first) = goals.next() {
            let location = first.1.location;
            let mut together = vec![first];

            while let Some(goal) = goals.next_if(|(_, goal)| goal.location == location) {
                together.push(goal);
            }

            let standing = found.standing_at(&flow, location);
            let mut conditions = self.vouched.get(&location).cloned().unwrap_or_default();
            let mut owned = Vec::new();

            for (number, _) in &together {
                conditions.extend(self.assumed.get(*number).into_iter().flatten().cloned());
            }

            self.premises
                .visit_facts_at(&found.blocks, location, &mut |fact: &TrustedFact| match fact.evidence {
                    _ if !standing.supports(fact) => {}
                    Some(id) if self.evidence[id.index()].by_type == Some(ByType::Ownership) => {
                        owned.push((id, fact.condition.clone()));
                    }
                    _ => conditions.push(fact.condition.clone()),
                });

            let mut facts = None;
            let mut is_reached = None;

            unproven.extend(together.into_iter().filter_map(|(number, goal)| {
                let own = self.own_memory(&standing, &owned, goal);

                // What a value owns proves only its own requirement, so that goal has its own facts.
                let (mut own_facts, conditions) = if own.is_empty() {
                    (None, Cow::Borrowed(&conditions))
                } else {
                    (Some(None), Cow::Owned([conditions.clone(), own].concat()))
                };

                let facts = own_facts.as_mut().unwrap_or(&mut facts);
                let required = &goal.required;

                // A requirement is often evidence word for word, and then needs no proof.
                let missing = required.iter().position(|part| {
                    !conditions.contains(part) && {
                        let facts = facts.get_or_insert_with(|| {
                            let mut facts = self.premises.at(&self.known, location);

                            self.add_to(&mut facts, &conditions);

                            facts
                        });

                        !self.proves(facts, &conditions, part)
                    }
                })?;

                // Trusted conditions can't show that no execution gets here, because they don't prove each other.
                let is_reached = *is_reached
                    .get_or_insert_with(|| !self.premises.at(&self.known, location).contradict(&self.premises.groups));

                is_reached.then_some((number, missing))
            }));
        }

        unproven
    }

    /// Returns what an input owns that a goal may use: the goal is what the input's type requires of it, and the input
    /// still carries what it owns.
    fn own_memory(
        &self,
        standing: &Standing,
        owned: &[(EvidenceId, ExecutionCondition)],
        goal: &Goal,
    ) -> Vec<ExecutionCondition> {
        let Some(value) = goal.value.as_ref().map(|value| &value.owner) else {
            return Vec::new();
        };

        let carries = |id: &EvidenceId| {
            let names = standing.evidence.get(id).and_then(Option::as_ref);
            let carriers = &self.evidence[id.index()].carriers;

            names.is_some_and(|names| {
                carriers
                    .iter()
                    .zip(names.iter())
                    .any(|(carrier, name)| carrier.named(name).unchanged_in(value).is_some())
            })
        };

        owned
            .iter()
            .filter(|(id, _)| carries(id))
            .map(|(_, condition)| condition.clone())
            .collect()
    }

    /// Adds what the evidence says to the facts of a proof.
    pub(super) fn add_to(&self, facts: &mut Facts, evidence: &[ExecutionCondition]) {
        for condition in evidence {
            self.premises.add(facts, &(condition.clone(), true));
        }
    }

    /// Whether evidence proves a trusted condition, together with what else holds. `facts` already has the evidence.
    pub(super) fn proves(
        &self,
        facts: &mut Facts,
        evidence: &[ExecutionCondition],
        condition: &ExecutionCondition,
    ) -> bool {
        if condition.contains_unknown() {
            return false;
        }

        if let ExecutionConditionKind::Operation(BoundOperator::LogicalAnd, parts) = condition.kind() {
            return parts.iter().all(|part| self.proves(facts, evidence, part));
        }

        if self.premises.decide(facts, condition) == Some(true) || self.covers(facts, evidence, condition) {
            return true;
        }

        matches!(condition.kind(), ExecutionConditionKind::Operation(BoundOperator::LogicalOr, parts)
            if parts.iter().any(|part| self.proves(facts, evidence, part)))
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

        (known.reach == Reach::Counted)
            .then(|| arguments.as_ref().try_into().ok())
            .flatten()
            .map(|arguments| ((*predicate, *substitution), arguments))
    }

    /// Whether evidence about a number of values shows a condition about as many of them or fewer.
    fn covers(&self, facts: &mut Facts, evidence: &[ExecutionCondition], condition: &ExecutionCondition) -> bool {
        let Some((claim, [pointer, count])) = self.counted(condition) else {
            return false;
        };

        let mut parts = Vec::new();

        for condition in evidence {
            add_trusted_parts(condition, &mut parts);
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

impl FoundEvidence {
    /// Returns the flow that found the evidence under these assumptions.
    pub(super) fn flow<'find, 'body>(
        &'find self,
        conditions: &'find TrustedConditions<'find, 'body>,
        assumptions: &'find Assumptions,
    ) -> EvidenceFlow<'find, 'body> {
        EvidenceFlow {
            conditions,
            assumptions,
            mentioned: &self.mentioned,
        }
    }

    /// Returns what stands before a location.
    pub(super) fn standing_at(&self, flow: &EvidenceFlow<'_, '_>, location: BodyLocation) -> Standing {
        let premises = flow.conditions.premises;
        let mut standing = None;

        self.standing
            .replay(flow, premises.unit, premises.facts.block(location), |at, state| {
                if at == location {
                    standing.clone_from(state);
                }
            });

        standing.expect("an ordered block is reachable")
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
