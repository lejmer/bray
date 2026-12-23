use bray_bound_tree::BoundOperator;
use bray_ir::MirOperationId;
use bray_symbols::{
    ConstantBinaryOperation, ConstantTermData, ConstantTermId, ConstantUnaryOperation, SemanticValueStore,
    SemanticValueStoreError,
};

use super::model::{Assumptions, FoundEvidence, Goal, Guard, TrustedConditions};
use crate::ExecutionCondition;
use crate::flow::dataflow::BodyLocation;
use crate::flow::known::owners::CallInputs;

impl TrustedConditions<'_, '_> {
    /// Adds a promise that depends on a trusted condition from before its call, and returns whether it is one.
    ///
    /// Trusted conditions come and go, so whether one held at the start of a call has to be proven for that point. The
    /// call may also take away what carried it.
    pub(super) fn add_guarded(
        &mut self,
        operation: MirOperationId,
        mut promise: ConstantTermId,
        (after, before): (&[ExecutionCondition], &[ExecutionCondition]),
        owned: &CallInputs,
    ) -> Result<bool, SemanticValueStoreError> {
        let mut guards = Vec::new();

        while let Some((guard, rest)) = guarded(self.premises.constants, promise) {
            guards.extend(self.parts_of(guard, (before, None), (&owned.before, None))?);
            promise = rest;
        }

        let (trusted, others) = guards
            .into_iter()
            .map(|(condition, _)| condition)
            .partition::<Vec<_>, _>(ExecutionCondition::contains_trusted);

        if trusted.is_empty() {
            return Ok(false);
        }

        let unless = others
            .into_iter()
            .map(|guard| ExecutionCondition::operation(BoundOperator::LogicalNot, vec![guard]))
            .collect::<Vec<_>>();

        let parts = self.parts_of(promise, (after, Some(before)), (&owned.after, Some(&owned.before)))?;

        let promised = parts
            .into_iter()
            .filter_map(|(part, carriers)| {
                let condition = unless.iter().fold(part, |part, unless| {
                    ExecutionCondition::operation(BoundOperator::LogicalOr, vec![unless.clone(), part])
                });

                self.add_evidence((condition, carriers))
            })
            .collect();

        self.guards.push(Guard {
            goal: Goal {
                location: BodyLocation::Operation(operation),
                required: trusted,
                evidence: Vec::new(),
                value: None,
                assumed: None,
            },
            promised,
        });

        Ok(true)
    }

    /// Adds the promises whose guards the evidence establishes, and returns whether there are some.
    pub(super) fn grant_promises(&mut self, found: &FoundEvidence, assumptions: &Assumptions) -> bool {
        if self.guards.is_empty() {
            return false;
        }

        let waiting = self.unproven(found, assumptions, (0..).zip(self.guards.iter().map(|guard| &guard.goal)));
        let mut granted = false;

        for (position, guard) in (0..).zip(std::mem::take(&mut self.guards)) {
            if waiting.contains(&position) {
                self.guards.push(guard);

                continue;
            }

            self.steps
                .entry(guard.goal.location)
                .or_default()
                .completed
                .extend(guard.promised);

            granted = true;
        }

        granted
    }
}

/// Splits a promise that a `when` group makes into its guard and what holds under it.
pub(super) fn guarded(
    values: &SemanticValueStore,
    promise: ConstantTermId,
) -> Option<(ConstantTermId, ConstantTermId)> {
    let ConstantTermData::Binary {
        operation: ConstantBinaryOperation::LogicalOr,
        left,
        right,
    } = values.constant_term_data(promise)
    else {
        return None;
    };

    let ConstantTermData::Unary {
        operation: ConstantUnaryOperation::LogicalNot,
        operand,
    } = values.constant_term_data(*left)
    else {
        return None;
    };

    match values.constant_term_data(*operand) {
        ConstantTermData::Unary {
            operation: ConstantUnaryOperation::EntryCondition,
            operand,
        } => Some((*operand, *right)),
        _ => None,
    }
}
