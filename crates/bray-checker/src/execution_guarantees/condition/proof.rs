use super::{ExecutionCondition, ExecutionConditionKind as K, ExecutionProof, ExecutionProofCache};
use crate::execution_guarantees::ExecutionAssumptions;
use bray_bound_tree::BoundOperator;
use std::collections::BTreeSet;

impl ExecutionCondition {
    /// Whether the condition follows from ordinary facts, or nothing when they don't say.
    pub(crate) fn prove_ordinary(
        &self,
        ordinary: &ExecutionAssumptions,
        cache: Option<&ExecutionProofCache>,
    ) -> Option<bool> {
        let trusted = BTreeSet::new();

        cache
            .map_or_else(
                || ExecutionProof::with_types(&trusted, ordinary, Default::default()),
                |cache| cache.ordinary_proof(ordinary),
            )
            .decide(self)
    }

    /// Whether the condition follows from trusted and ordinary facts, or nothing when they don't say.
    pub(crate) fn prove_trusted(
        &self,
        trusted: &BTreeSet<(Self, bool)>,
        ordinary: &BTreeSet<(Self, bool)>,
    ) -> Option<bool> {
        ExecutionProof::new(trusted, ordinary).decide(self)
    }

    /// Whether the condition follows from these facts, or nothing when they don't say.
    pub(crate) fn prove(&self, facts: &BTreeSet<(Self, bool)>) -> Option<bool> {
        ExecutionProof::new(facts, &BTreeSet::new()).decide(self)
    }

    /// Maps equivalent Boolean atoms, forgetting unsupported ones without strengthening the clause.
    pub(crate) fn boolean_consequence(&self, holds: bool, map: &mut impl FnMut(&Self) -> Option<Self>) -> Self {
        fn visit<'a>(
            condition: &'a ExecutionCondition,
            holds: bool,
            map: &mut impl FnMut(&ExecutionCondition) -> Option<ExecutionCondition>,
            known: &mut std::collections::BTreeMap<(&'a ExecutionCondition, bool), ExecutionCondition>,
        ) -> ExecutionCondition {
            if let Some(value) = known.get(&(condition, holds)) {
                return value.clone();
            }

            let value = match condition.kind() {
                K::Boolean(value) => ExecutionCondition::boolean(*value == holds),
                K::Operation(BoundOperator::LogicalNot, operands) if operands.len() == 1 => {
                    visit(&operands[0], !holds, map, known)
                }
                K::Operation(operator @ (BoundOperator::LogicalAnd | BoundOperator::LogicalOr), operands) => {
                    let operator = if holds {
                        *operator
                    } else if *operator == BoundOperator::LogicalAnd {
                        BoundOperator::LogicalOr
                    } else {
                        BoundOperator::LogicalAnd
                    };

                    ExecutionCondition::operation(
                        operator,
                        operands.iter().map(|operand| visit(operand, holds, map, known)).collect(),
                    )
                }
                _ => map(condition).map_or_else(
                    || ExecutionCondition::boolean(true),
                    |condition| {
                        if holds {
                            condition
                        } else {
                            ExecutionCondition::operation(BoundOperator::LogicalNot, vec![condition])
                        }
                    },
                ),
            };

            known.insert((condition, holds), value.clone());

            value
        }

        visit(self, holds, map, &mut Default::default())
    }

    /// Compare carrier promises without turning ordinary truth into trusted evidence.
    pub(crate) fn implies(&self, consequence: &Self) -> bool {
        let mut facts = BTreeSet::new();

        // The facts of this comparison share their operands with the promise.
        self.clone().assume(true, &mut facts);

        consequence.prove(&facts) == Some(true)
    }

    pub(crate) fn assume(self, value: bool, assumptions: &mut impl Extend<(Self, bool)>) {
        self.assume_with(value, &mut |condition, value| {
            assumptions.extend(std::iter::once((condition, value)));
        });
    }

    /// Returns what a condition that holds, or fails, says without its trusted and its unknown parts: the strongest
    /// condition that still follows whatever those parts are.
    pub(crate) fn ordinary_part(&self, holds: bool) -> Self {
        if !self.contains_trusted() && !self.contains_unknown() {
            return self.clone();
        }

        match self.kind() {
            K::Operation(BoundOperator::LogicalNot, operands) if operands.len() == 1 => {
                Self::operation(BoundOperator::LogicalNot, vec![operands[0].ordinary_part(!holds)])
            }
            K::Operation(operator @ (BoundOperator::LogicalAnd | BoundOperator::LogicalOr), operands) => {
                Self::operation(*operator, operands.iter().map(|part| part.ordinary_part(holds)).collect())
            }
            _ => Self::boolean(holds),
        }
    }

    /// Whether assuming this condition establishes exactly this one fact.
    pub(crate) fn assumes_only_itself(&self, value: bool) -> bool {
        match self.kind() {
            K::Unknown
            | K::CapturedValue { .. }
            | K::DeferredValue { .. }
            | K::Observation { .. }
            | K::Borrowed(_)
            | K::Trusted(_) => false,
            K::Entry { condition, captured: true }
                if !condition.contains_trusted() && !condition.observes_live(None) =>
            {
                false
            }
            K::Operation(BoundOperator::LogicalNot, operands) if operands.len() == 1 => false,
            K::Operation(BoundOperator::LogicalAnd, _) if value => false,
            K::Operation(BoundOperator::LogicalOr, _) if !value => false,
            _ => !self.contains_unknown(),
        }
    }

    pub(crate) fn assume_with(self, value: bool, insert: &mut impl FnMut(Self, bool)) {
        self.assume_proof(value, true, insert);
    }

    pub(crate) fn assume_proof(self, value: bool, expose_trusted_truth: bool, insert: &mut impl FnMut(Self, bool)) {
        if self.is_unknown() {
            return;
        }

        match self.kind() {
            K::Unknown => {}
            K::CapturedValue { value: contents, .. } | K::DeferredValue { value: contents, .. } => {
                contents.as_ref().clone().assume_proof(value, expose_trusted_truth, insert)
            }
            K::Observation { .. } | K::Borrowed(_) => {
                let contents = self.computed_value().clone();

                if !self.contains_unknown() {
                    insert(self.clone(), value);
                }

                contents.assume_proof(value, expose_trusted_truth, insert);
            }
            K::Entry { condition, captured: true }
                if !condition.contains_trusted() && !condition.observes_live(None) =>
            {
                // Instantiation has already frozen these ordinary input values.
                // Use the same value evidence that proof reads, without promoting
                // historical authority or observations of live borrowed storage.
                condition.as_ref().clone().assume_proof(value, expose_trusted_truth, insert);
            }
            K::Trusted(condition) => {
                // Keep the occurrence qualifier for contract implication and authority-bearing values.
                if !condition.contains_unknown() {
                    insert(self.clone(), value);
                }

                if expose_trusted_truth {
                    condition.as_ref().clone().assume_proof(value, true, insert);
                }
            }
            K::Operation(BoundOperator::LogicalNot, operands) if operands.len() == 1 => {
                // The immutable operand is retained independently by the condition set.
                operands[0].clone().assume_proof(!value, expose_trusted_truth, insert);
            }
            K::Operation(operator, operands)
                if (*operator == BoundOperator::LogicalAnd && value)
                    || (*operator == BoundOperator::LogicalOr && !value) =>
            {
                for operand in operands.iter() {
                    // The immutable operand is retained independently by the condition set.
                    operand.clone().assume_proof(value, expose_trusted_truth, insert);
                }
            }
            _ if !self.contains_unknown() => {
                insert(self.clone(), value);
            }
            _ => {}
        }
    }
}
