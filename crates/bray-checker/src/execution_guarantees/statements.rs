use bray_bound_tree::BoundOperator;
use bray_symbols::PredicateDefinitionSymbolId;

use super::ValueTypes;
use super::solver::Reach;
use crate::{CheckerRequestContext, ExecutionCondition, ExecutionConditionKind};

/// What a condition says about one application of a trusted predicate.
pub(crate) struct Statement<'condition> {
    pub(crate) predicate: PredicateDefinitionSymbolId,
    pub(crate) arguments: &'condition [ExecutionCondition],
    /// Whether the condition may say that the predicate is true of the arguments.
    pub(crate) affirms: bool,
    /// Whether the condition may say that the predicate is false of the arguments.
    pub(crate) denies: bool,
}

impl Statement<'_> {
    /// Returns what a condition says about trusted predicates.
    pub(crate) fn of(condition: &ExecutionCondition) -> Vec<Statement<'_>> {
        let mut statements = Vec::new();

        add_statements(condition, true, false, &mut statements);

        statements
    }

    /// Whether another statement may say the opposite about the same predicate.
    pub(crate) fn is_opposed_by(&self, later: &Statement<'_>, types: &ValueTypes) -> bool {
        (self.affirms && later.denies || self.denies && later.affirms)
            && types.claim(self.predicate) == types.claim(later.predicate)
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

impl ValueTypes {
    /// Returns the predicate that says of a number of values what a predicate says of one, or else the predicate itself.
    pub(crate) fn claim(&self, predicate: PredicateDefinitionSymbolId) -> PredicateDefinitionSymbolId {
        match self.memory_predicate(predicate) {
            Some(known) => match known.reach {
                Reach::One { counted: Some(counted) } => counted,
                _ => predicate,
            },
            None => predicate,
        }
    }
}

/// Returns the position of the first promise that ends a condition from `requires` when the contract that callers see
/// doesn't say so. Those callers would still rely on the condition after the call. `requires` and `seen` are the
/// requirements and the promises of that contract.
pub fn hidden_end<C: CheckerRequestContext + ?Sized>(
    context: &C,
    requires: &[ExecutionCondition],
    promises: &[ExecutionCondition],
    seen: &[ExecutionCondition],
) -> Option<usize> {
    let promised = promises
        .iter()
        .enumerate()
        .flat_map(|(position, promise)| Statement::of(promise).into_iter().map(move |said| (position, said)))
        .collect::<Vec<_>>();

    if promised.is_empty() {
        return None;
    }

    let seen = seen.iter().flat_map(Statement::of).collect::<Vec<_>>();
    let mut types = ValueTypes::default();

    types.add_memory_predicates(context);

    requires
        .iter()
        .flat_map(Statement::of)
        .filter(|required| !seen.iter().any(|said| required.is_opposed_by(said, &types)))
        .find_map(|required| {
            let (position, _) = promised
                .iter()
                .find(|(_, said)| required.is_opposed_by(said, &types))?;

            Some(*position)
        })
}
