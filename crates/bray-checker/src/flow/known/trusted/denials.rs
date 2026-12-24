use bray_ir::MirOperationId;

use super::copies::{as_value, is_borrowed, is_field};
use super::flow::EvidenceFlow;
use super::model::{AssumptionId, HeldValue, Standing, TrustedConditions};
use crate::ExecutionCondition;
use crate::execution_guarantees::Statement;
use crate::execution_guarantees::parts::part_within;
use crate::flow::dataflow::BodyLocation;
use crate::flow::dense::DenseIndex;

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
            let said = Statement::of(&self.conditions.evidence[later.index()].condition);

            if said.is_empty() {
                continue;
            }

            for (id, names) in &mut standing.evidence {
                if names.is_none() {
                    continue;
                }

                let earlier = Statement::of(&self.conditions.evidence[id.index()].condition);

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
                let earlier = Statement::of(&assumption.condition);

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
            let said = Statement::of(&evidence.condition);

            said.iter().any(|statement| statement.denies)
        })
    }

    /// Whether some call of the body may say the opposite of a condition.
    pub(super) fn may_be_denied(&self, condition: &ExecutionCondition) -> bool {
        let said = self
            .steps
            .iter()
            .filter(|(location, _)| !self.only_tests(**location))
            .flat_map(|(_, step)| &step.completed);

        said.into_iter().any(|later| {
            let said = Statement::of(&self.evidence[later.index()].condition);

            self.is_denied_by(condition, &said)
        })
    }

    /// Whether one of some statements may say the opposite of a condition.
    pub(super) fn is_denied_by(&self, condition: &ExecutionCondition, said: &[Statement<'_>]) -> bool {
        let types = self.premises.groups.types();
        let earlier = Statement::of(condition);

        earlier
            .iter()
            .any(|earlier| said.iter().any(|later| earlier.is_opposed_by(later, &types)))
    }

    /// Whether a location only asks whether a predicate holds, which changes nothing.
    fn only_tests(&self, location: BodyLocation) -> bool {
        match location {
            BodyLocation::Operation(id) => self.premises.tested_predicate(self.premises.operation(id)).is_some(),
            BodyLocation::Terminator(_) => false,
        }
    }

    fn may_contradict(
        &self,
        call: MirOperationId,
        earlier: &Statement<'_>,
        later: &Statement<'_>,
        has_names: bool,
    ) -> bool {
        let types = self.premises.groups.types();

        if !earlier.is_opposed_by(later, &types) {
            return false;
        }

        // Different pointers and counts can speak of the same memory.
        if types.memory_predicate(earlier.predicate).is_some() {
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
