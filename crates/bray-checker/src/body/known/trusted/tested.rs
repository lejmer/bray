use bray_bound_tree::BoundOperator;
use bray_ir::{MirCallTarget, MirOperation, MirOperationKind};
use bray_symbols::SemanticValueStoreError;

use super::collect::ConditionPart;
use super::model::TrustedConditions;
use crate::ExecutionCondition;
use crate::body::known::find::BodyPremises;
use crate::body::known::owners::CallInputs;
use crate::body::terms::PredicateCondition;

impl TrustedConditions<'_, '_> {
    /// Returns what a call of a predicate says about the trusted conditions that it evaluates, given what its arguments
    /// and its result hold: they hold where the result is true. So the right side of `&&` can rely on its left side.
    pub(super) fn tested_conditions(
        &self,
        operation: &MirOperation,
        after: &[ExecutionCondition],
        owned: &CallInputs,
    ) -> Result<Vec<ConditionPart>, SemanticValueStoreError> {
        let Some(predicate) = self.premises.tested_predicate(operation) else {
            return Ok(Vec::new());
        };

        let result = after.last().expect("the result comes last");
        let is_false = ExecutionCondition::operation(BoundOperator::LogicalNot, vec![result.clone()]);

        let inputs = |values: &[ExecutionCondition]| {
            let input = |position: &Option<usize>| {
                position.map_or_else(ExecutionCondition::unknown, |position| values[position].clone())
            };

            predicate.inputs.iter().map(input).collect::<Vec<_>>()
        };

        let parts = self.parts_of(predicate.condition, (&inputs(after), None), (&inputs(&owned.after), None))?;

        let tested = parts.into_iter().filter(|(part, _)| part.contains_trusted());

        Ok(tested
            .map(|(part, others)| {
                let part = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![is_false.clone(), part]);

                (part, others)
            })
            .collect())
    }
}

impl BodyPremises<'_> {
    /// Returns what a call of a predicate evaluates. Only the bodies of predicates and clauses have such calls.
    pub(super) fn tested_predicate(&self, operation: &MirOperation) -> Option<PredicateCondition> {
        let MirOperationKind::Call(call) = operation.kind() else {
            return None;
        };

        let MirCallTarget::Predicate(reference) = call.target() else {
            return None;
        };

        self.terms.condition_of(reference)
    }
}
