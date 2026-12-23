use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundReferenceTarget, CheckedSemanticSelections, InlineAssemblySymbol,
    SemanticSelection,
};
use bray_diagnostics::DiagnosticTargetControlProblem as Problem;
use bray_symbols::{CallableDefinitionId, TypeData, TypeId};

use super::operand::constraint_problem;
use super::operation::Rejection;
use crate::{CheckerRequestContext, CheckerSource, CheckerUnitView};

/// Returns the closed callable instance that a symbol operand names, with `expected` as its checked callable type.
pub(super) fn callable_symbol<C>(
    request: CheckerUnitView<'_, C>,
    selections: &CheckedSemanticSelections,
    expression: BoundExpressionId,
    expected: TypeId,
    constraint: CheckerSource<'_>,
) -> Result<InlineAssemblySymbol, Rejection>
where
    C: CheckerRequestContext + ?Sized,
{
    let reject = |problem: fn(_) -> Problem| Err(constraint_problem(constraint, problem));

    let Some(BoundExpression::Name(name)) = request.view().expression(expression) else {
        return reject(|constraint| Problem::SymbolNotName { constraint });
    };

    let BoundReferenceTarget::Surface(symbol) = name.target() else {
        return reject(|constraint| Problem::SymbolNotDeclaration { constraint });
    };

    if CallableDefinitionId::try_new(symbol).is_none() {
        return reject(|constraint| Problem::SymbolNotCallableDeclaration { constraint });
    }

    // Reference selection records the instance of every callable name it accepts. It reports why it rejects one,
    // such as a wrong generic argument count or an unproven constraint.
    let Some(SemanticSelection::CallableReference(reference)) = selections.expression(expression) else {
        return Err(Rejection::Recovered);
    };

    let TypeData::Callable(callable) = request.semantic_values().type_data(expected) else {
        panic!("the operand check accepts only callable symbol types, got {expected:?}");
    };

    Ok(InlineAssemblySymbol::new(reference.callable(), callable.abi()))
}
