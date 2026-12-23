use bray_bound_tree::BoundOperator;
use bray_ir::MirOperationId;
use bray_symbols::PredicateDefinitionSymbolId;

use super::copies::{as_value, is_borrowed, is_field};
use super::flow::EvidenceFlow;
use super::model::{AssumptionId, HeldValue, Standing, TrustedConditions};
use crate::execution_guarantees::Reach;
use crate::execution_guarantees::parts::part_within;
use crate::flow::dataflow::BodyLocation;
use crate::flow::dense::DenseIndex;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What a condition says about one application of a trusted predicate.
struct Statement<'condition> {
    predicate: PredicateDefinitionSymbolId,
    arguments: &'condition [ExecutionCondition],
    /// Whether the condition may say that the predicate is true of the arguments.
    affirms: bool,
    /// Whether the condition may say that the predicate is false of the arguments.
    denies: bool,
}

impl EvidenceFlow<'_, '_> {
    /// Ends the evidence that a call may contradict with what it says about the time after it, and breaks what types
    /// require the same way. The later statement
    /// counts, such as that a lock isn't held anymore. It doesn't matter whether the call completes, because it may have
    /// done what it promises before it failed.
    pub(super) fn end_contradicted(&self, standing: &mut Standing, call: MirOperationId) {
        let conditions = self.conditions;

        let Some(step) = conditions.steps.get(&BodyLocation::Operation(call)) else {
            return;
        };

        if conditions.only_tests(BodyLocation::Operation(call)) {
            return;
        }

        for later in &step.completed {
            let mut said = Vec::new();

            add_statements(&self.conditions.evidence[later.index()].condition, true, false, &mut said);

            if said.is_empty() {
                continue;
            }

            for (id, names) in &mut standing.evidence {
                if names.is_none() {
                    continue;
                }

                let mut earlier = Vec::new();

                add_statements(&self.conditions.evidence[id.index()].condition, true, false, &mut earlier);

                // The arguments of evidence are only the names of its values while it still has those names.
                let has_names = self.names_as_established(*id, names);

                if earlier.iter().any(|earlier| {
                    said.iter()
                        .any(|later| self.conditions.may_contradict(call, earlier, later, has_names))
                }) {
                    *names = None;
                }
            }

            for (id, assumption) in (0..).map(AssumptionId).zip(&self.conditions.assumptions) {
                let mut earlier = Vec::new();

                add_statements(&assumption.condition, true, false, &mut earlier);

                if earlier.iter().any(|earlier| {
                    said.iter()
                        .any(|later| self.conditions.may_contradict(call, earlier, later, true))
                }) {
                    standing.broken.insert(id);
                }
            }
        }
    }
}

impl TrustedConditions<'_, '_> {
    /// Whether some evidence may say that a trusted predicate is false, so that it can contradict other evidence.
    pub(super) fn deny_predicates(&self) -> bool {
        self.evidence.iter().any(|evidence| {
            let mut said = Vec::new();

            add_statements(&evidence.condition, true, false, &mut said);

            said.iter().any(|statement| statement.denies)
        })
    }

    /// Whether some call of the body may say the opposite of a condition.
    pub(super) fn may_be_denied(&self, condition: &ExecutionCondition) -> bool {
        let mut earlier = Vec::new();

        add_statements(condition, true, false, &mut earlier);

        let said = self
            .steps
            .iter()
            .filter(|(location, _)| !self.only_tests(**location))
            .flat_map(|(_, step)| &step.completed);

        said.into_iter().any(|later| {
            let mut said = Vec::new();

            add_statements(&self.evidence[later.index()].condition, true, false, &mut said);

            earlier
                .iter()
                .any(|earlier| said.iter().any(|later| self.are_opposed(earlier, later)))
        })
    }

    /// Whether a location only asks whether a predicate holds, which changes nothing.
    fn only_tests(&self, location: BodyLocation) -> bool {
        match location {
            BodyLocation::Operation(id) => self.premises.tested_predicate(self.premises.operation(id)).is_some(),
            BodyLocation::Terminator(_) => false,
        }
    }

    /// Whether two statements may say opposite things about the same predicate.
    fn are_opposed(&self, earlier: &Statement<'_>, later: &Statement<'_>) -> bool {
        (earlier.affirms && later.denies || earlier.denies && later.affirms)
            && self.claim(earlier.predicate) == self.claim(later.predicate)
    }

    fn may_contradict(
        &self,
        call: MirOperationId,
        earlier: &Statement<'_>,
        later: &Statement<'_>,
        has_names: bool,
    ) -> bool {
        if !self.are_opposed(earlier, later) {
            return false;
        }

        // Different pointers and counts can speak of the same memory.
        if self
            .premises
            .groups
            .types()
            .memory_predicate(self.claim(earlier.predicate))
            .is_some()
        {
            return true;
        }

        let held = self.held.after.get(&call).map_or(&[][..], |held| &**held);

        !earlier
            .arguments
            .iter()
            .zip(later.arguments)
            .any(|(earlier, later)| has_names && self.are_different_owners(held, earlier, later))
            && !self.are_different_values(call, earlier.arguments, later.arguments)
    }

    /// Returns the predicate that says of a number of values what a predicate says of one, or else the predicate itself.
    fn claim(&self, predicate: PredicateDefinitionSymbolId) -> PredicateDefinitionSymbolId {
        match self.premises.groups.types().memory_predicate(predicate) {
            Some(known) => match known.reach {
                Reach::One { counted: Some(counted) } => counted,
                _ => predicate,
            },
            None => predicate,
        }
    }

    /// Whether two arguments are different values that the body owns, so that a condition about one says nothing about
    /// the other. What the body only has a reference to may be the same value under two names.
    fn are_different_owners(
        &self,
        held: &[HeldValue],
        first: &ExecutionCondition,
        second: &ExecutionCondition,
    ) -> bool {
        let places = |argument: &ExecutionCondition| {
            let value = as_value(argument);

            if self.is_copyable(&value) && !is_borrowed(argument) {
                return Vec::new();
            }

            (0..)
                .zip(held)
                .filter_map(|(position, holder): (usize, _)| {
                    let path = part_within(&holder.value, &value)?;

                    Some((position, holder, path))
                })
                .collect::<Vec<_>>()
        };

        let (first, second) = (places(first), places(second));

        let is_owned = |(_, holder, path): &(usize, &HeldValue, Vec<_>)| {
            holder.is_whole && self.owns_part(holder.ty, path) == Some(true)
        };

        !first.is_empty()
            && !second.is_empty()
            && first.iter().chain(&second).all(is_owned)
            && first.iter().all(|(first, _, first_path)| {
                second.iter().all(|(second, _, second_path)| {
                    first != second
                        || first_path
                            .iter()
                            .zip(second_path)
                            .find(|(first, second)| first != second)
                            .is_some_and(|(first, second)| is_field(first) && is_field(second))
                })
            })
    }

    /// Whether one of the plain values that a predicate takes is known to differ, such as the number of a resource.
    fn are_different_values(
        &self,
        call: MirOperationId,
        first: &[ExecutionCondition],
        second: &[ExecutionCondition],
    ) -> bool {
        let is_plain = |argument: &ExecutionCondition| !argument.is_reference() && !is_borrowed(argument);

        let mut plain = first
            .iter()
            .zip(second)
            .filter(|(first, second)| is_plain(first) && is_plain(second))
            .peekable();

        if plain.peek().is_none() {
            return false;
        }

        let mut facts = self.premises.at(&self.known, BodyLocation::Operation(call));

        plain.any(|(first, second)| {
            let same = ExecutionCondition::value_alias(first.clone(), second.clone());

            self.premises.decide(&mut facts, &same) == Some(false)
        })
    }
}

/// Adds what a condition says about trusted predicates. `affirms` and `denies` tell whether it may hold because the
/// condition is true or because it is false.
fn add_statements<'condition>(
    condition: &'condition ExecutionCondition,
    affirms: bool,
    denies: bool,
    into: &mut Vec<Statement<'condition>>,
) {
    match condition.kind() {
        ExecutionConditionKind::Trusted(claimed) => add_statements(claimed, affirms, denies, into),
        ExecutionConditionKind::Predicate(predicate, arguments) => into.push(Statement {
            predicate: predicate.definition(),
            arguments,
            affirms,
            denies,
        }),
        ExecutionConditionKind::Operation(BoundOperator::LogicalAnd | BoundOperator::LogicalOr, parts) => {
            parts.iter().for_each(|part| add_statements(part, affirms, denies, into));
        }
        ExecutionConditionKind::Operation(BoundOperator::LogicalNot, parts) => {
            parts.iter().for_each(|part| add_statements(part, denies, affirms, into));
        }
        // Another operation, such as a comparison with a result, may say either.
        _ => condition.children().for_each(|part| add_statements(part, true, true, into)),
    }
}
