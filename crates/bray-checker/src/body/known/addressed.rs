use bray_bound_tree::BoundOperator;
use bray_symbols::{PredicateSemanticSummary, SemanticValueStoreError};

use super::find::BodyPremises;
use super::operations::{ContractCall, is_trusted};
use crate::body::terms::BodyTerms;
use crate::execution_guarantees::{Dependence, Reach};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What the contract of a call says about the values that the raw pointers among its inputs address, by the position of
/// the input.
pub(in crate::body) struct AddressedValues {
    /// Whether the call may need the value.
    pub(in crate::body) required: Vec<bool>,
    /// Whether the value is there once the call has completed.
    pub(in crate::body) ensured: Vec<bool>,
}

impl BodyPremises<'_> {
    pub(in crate::body) fn addressed_values(
        &self,
        call: &ContractCall<'_>,
    ) -> Result<AddressedValues, SemanticValueStoreError> {
        let mut inputs = (0..)
            .zip(call.arguments())
            .map(|(position, argument)| {
                let ty = argument.and_then(|argument| self.unit.operand_type(argument));

                ty.map_or_else(ExecutionCondition::unknown, |ty| BodyTerms::unused_input(position, ty))
            })
            .collect::<Vec<_>>();

        let count = inputs.len();

        // A postcondition can also speak of the result.
        inputs.push(ExecutionCondition::unknown());

        let mut values = AddressedValues {
            required: vec![false; count],
            ensured: vec![false; count],
        };

        for condition in self.trusted_conditions(call.behaviors.invocation().predicate_requirements(), &inputs)? {
            self.add_required(&condition, &inputs, &mut values.required);
        }

        for condition in self.trusted_conditions(call.behaviors.body().predicate_guarantees(), &inputs)? {
            self.add_ensured(&condition, &inputs, &mut values.ensured);
        }

        Ok(values)
    }

    fn trusted_conditions(
        &self,
        predicates: &[PredicateSemanticSummary],
        inputs: &[ExecutionCondition],
    ) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError> {
        let conditions = predicates
            .iter()
            .filter(|predicate| is_trusted(predicate))
            .filter_map(|predicate| predicate.condition())
            .collect::<Vec<_>>();

        self.decoded(&conditions, inputs)
    }

    /// Adds the inputs whose values a part of a requirement speaks of.
    fn add_required(&self, condition: &ExecutionCondition, inputs: &[ExecutionCondition], into: &mut [bool]) {
        if let Some((pointer, _)) = self.held_value(condition) {
            for (input, required) in inputs.iter().zip(into) {
                *required |= pointer == input;
            }

            return;
        }

        for part in condition.children() {
            self.add_required(part, inputs, into);
        }
    }

    /// Adds the inputs whose value is there whenever a promise holds.
    fn add_ensured(&self, condition: &ExecutionCondition, inputs: &[ExecutionCondition], into: &mut [bool]) {
        if let Some((pointer, Reach::One { .. })) = self.held_value(condition) {
            for (input, ensured) in inputs.iter().zip(into) {
                *ensured |= pointer == input;
            }
        } else if let ExecutionConditionKind::Operation(BoundOperator::LogicalAnd, parts) = condition.kind() {
            for part in parts.iter() {
                self.add_ensured(part, inputs, into);
            }
        }
    }

    /// Returns the pointer of a trusted condition that says that memory holds a value, and which values it speaks of.
    fn held_value<'condition>(
        &self,
        condition: &'condition ExecutionCondition,
    ) -> Option<(&'condition ExecutionCondition, Reach)> {
        let ExecutionConditionKind::Trusted(claimed) = condition.kind() else {
            return None;
        };

        let ExecutionConditionKind::Predicate(predicate, arguments) = claimed.kind() else {
            return None;
        };

        let known = self.groups.types().memory_predicate(predicate.definition())?;

        (known.dependence == Dependence::Contents)
            .then(|| arguments.first())
            .flatten()
            .map(|pointer| (pointer, known.reach))
    }
}
