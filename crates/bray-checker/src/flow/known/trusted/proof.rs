use std::borrow::Cow;

use bray_bound_tree::BoundOperator;
use bray_symbols::{GenericSubstitutionId, PredicateDefinitionSymbolId};

use super::flow::EvidenceFlow;
use super::model::{Assumptions, ByType, EvidenceId, FoundEvidence, Goal, Standing, TrustedConditions, TrustedFact};
use crate::execution_guarantees::{Facts, Reach};
use crate::flow::dataflow::BodyLocation;
use crate::flow::dense::DenseIndex;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What a condition says about a number of values from a pointer on.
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
                let assumed = self.assumed.get(*number).into_iter().flatten();
                let assumed = assumed.filter(|id| !standing.broken.contains(id));

                conditions.extend(assumed.map(|id| self.assumptions[id.0].condition.clone()));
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
                if goal.assumed.is_some_and(|id| !standing.broken.contains(&id)) {
                    return None;
                }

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

    /// Splits a trusted condition about raw memory into what it says, the pointer and which values from it on. What
    /// one value is said to be, as `initialized_as` says, is told as what its counted form says of one value.
    pub(super) fn reached<'a>(&self, condition: &'a ExecutionCondition) -> Option<Reached<'a>> {
        let ExecutionConditionKind::Trusted(claimed) = condition.kind() else {
            return None;
        };

        let ExecutionConditionKind::Predicate(predicate, arguments) = claimed.kind() else {
            return None;
        };

        let known = self.premises.groups.types().memory_predicate(predicate.definition())?;

        let (claim, span) = match (known.reach, arguments.as_ref()) {
            (Reach::Counted, [_, count]) => (predicate.definition(), Span::Count(count)),
            (Reach::One { counted: Some(counted) }, [_]) => (counted, Span::One),
            (Reach::Strided, [_]) => (predicate.definition(), Span::Every),
            _ => return None,
        };

        Some(Reached {
            claim,
            substitution: predicate.substitution(),
            pointer: arguments.first()?,
            span,
        })
    }

    /// Whether evidence about values from a pointer on shows a condition about some of them. The condition may speak
    /// of the pointer a number of elements later, as `p[i]` and `p[a..b]` reach.
    fn covers(&self, facts: &mut Facts, evidence: &[ExecutionCondition], condition: &ExecutionCondition) -> bool {
        let Some(wanted) = self.reached(condition) else {
            return false;
        };

        let mut parts = Vec::new();

        for condition in evidence {
            add_trusted_parts(condition, &mut parts);
        }

        let offset = match wanted.pointer.kind() {
            ExecutionConditionKind::Offset(base, index) => Some((base.as_ref(), index.as_ref())),
            _ => None,
        };

        parts.into_iter().any(|part| {
            let Some(known) = self.reached(part) else {
                return false;
            };

            if known.claim != wanted.claim || !self.same_types(known.substitution, wanted.substitution) {
                return false;
            }

            let mut holds = |condition| self.premises.decide(facts, &condition) == Some(true);

            let at = |pointer: &ExecutionCondition, holds: &mut dyn FnMut(ExecutionCondition) -> bool| {
                known.pointer == pointer
                    || holds(ExecutionCondition::value_alias(known.pointer.clone(), pointer.clone()))
            };

            let fits = (at(wanted.pointer, &mut holds) && within(&wanted.span, &known.span, None, &mut holds))
                || offset.is_some_and(|(base, index)| {
                    at(base, &mut holds) && within(&wanted.span, &known.span, Some(index), &mut holds)
                });

            fits && holds(part.clone())
        })
    }

    /// Whether two substitutions give the same type arguments, even to different predicates.
    fn same_types(&self, left: GenericSubstitutionId, right: GenericSubstitutionId) -> bool {
        let values = self.premises.constants;

        left == right
            || values
                .generic_substitution_data(left)
                .bindings()
                .iter()
                .map(|binding| binding.argument())
                .eq(values
                    .generic_substitution_data(right)
                    .bindings()
                    .iter()
                    .map(|binding| binding.argument()))
    }
}

/// What a trusted condition about raw memory says, of which values from which pointer on.
pub(super) struct Reached<'a> {
    /// The predicate that says it of as many values as a count says, or else the predicate itself.
    pub(super) claim: PredicateDefinitionSymbolId,
    substitution: GenericSubstitutionId,
    pointer: &'a ExecutionCondition,
    span: Span<'a>,
}

impl Reached<'_> {
    /// Returns the pointer that the condition counts its values from, before any offset.
    pub(super) fn base(&self) -> &ExecutionCondition {
        match self.pointer.kind() {
            ExecutionConditionKind::Offset(base, _) => base,
            _ => self.pointer,
        }
    }
}

/// Which values from a pointer on a condition speaks of.
enum Span<'a> {
    /// As many as a count says.
    Count(&'a ExecutionCondition),
    /// The one value at the pointer.
    One,
    /// The pointer and every pointer a whole number of elements after it.
    Every,
}

/// Whether the values that `wanted` speaks of, `index` elements after the pointer that `known` speaks of, are among
/// those `known` speaks of.
fn within(
    wanted: &Span<'_>,
    known: &Span<'_>,
    index: Option<&ExecutionCondition>,
    holds: &mut dyn FnMut(ExecutionCondition) -> bool,
) -> bool {
    let at_most = |left: &ExecutionCondition, right: &ExecutionCondition| {
        ExecutionCondition::operation(BoundOperator::LessEqual, vec![left.clone(), right.clone()])
    };

    let plus = |left: &ExecutionCondition, right: &ExecutionCondition| {
        ExecutionCondition::operation(BoundOperator::Add, vec![left.clone(), right.clone()])
    };

    // No count can be negative, so `n <= n + i` says that `i` isn't, and `n < n + n` says that `n` isn't zero.
    match (wanted, known, index) {
        (Span::Every, Span::Every, _) => true,
        (Span::Count(count), Span::Count(extent), None) => holds(at_most(count, extent)),
        (Span::Count(count), Span::Count(extent), Some(index)) => {
            holds(at_most(count, &plus(count, index))) && holds(at_most(&plus(index, count), extent))
        }
        (Span::One, Span::Count(extent), None) => holds(ExecutionCondition::operation(
            BoundOperator::Less,
            vec![(*extent).clone(), plus(extent, extent)],
        )),
        (Span::One, Span::Count(extent), Some(index)) => {
            holds(at_most(extent, &plus(extent, index)))
                && holds(ExecutionCondition::operation(
                    BoundOperator::Less,
                    vec![index.clone(), (*extent).clone()],
                ))
        }
        _ => false,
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
