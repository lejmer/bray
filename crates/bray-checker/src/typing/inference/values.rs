use bray_bound_tree::{
    AnyBoundNodeId, BoundControlTransferKind, BoundExpression, BoundExpressionId, BoundStructuredExpressionKind,
    BoundUnitView, BoundWalkControl, BoundWalkEvent, BoundWalkOutcome, CheckedExpressionTypes, ExpressionTypeResult,
    walk_bound_unit_view,
};
use bray_compiler_known::RepresentationRole;

use crate::representation::type_representation;
use crate::{CheckerRequestContext, CheckerUnitView};

/// Returns the values that an expression can have, with the types that their places get so far. An `if`, a `match`, a
/// block or a loop has the values that its `yield` and `break` expressions give it, and every other expression only has
/// itself. A value of type `never` counts only when there is no other.
pub(crate) fn possible_values<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    expression: BoundExpressionId,
) -> Vec<(BoundExpressionId, ExpressionTypeResult)>
where
    C: CheckerRequestContext + ?Sized,
{
    let with_type = |value| {
        let ty = types
            .given_value(value)
            .unwrap_or_else(|| panic!("the value {value:?} must have a type entry"));

        (value, ty)
    };

    let values = given_values(request.view(), expression)
        .into_iter()
        .map(with_type)
        .filter(|(_, ty)| !is_never(request, *ty))
        .collect::<Vec<_>>();

    if values.is_empty() {
        vec![with_type(expression)]
    } else {
        values
    }
}

pub(crate) fn is_never<C>(request: CheckerUnitView<'_, C>, ty: ExpressionTypeResult) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    !ty.is_recovered() && type_representation(request, ty.ty()) == Some(RepresentationRole::Never)
}

pub(crate) fn is_absence<C>(request: CheckerUnitView<'_, C>, expression: BoundExpressionId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    matches!(request.view().expression(expression), Some(BoundExpression::Structured(structured))
        if structured.kind() == BoundStructuredExpressionKind::Absence)
}

/// Returns the expressions that give an expression its value, or the expression itself when it makes the value.
pub(super) fn given_values(view: BoundUnitView<'_>, expression: BoundExpressionId) -> Vec<BoundExpressionId> {
    let mut values = Vec::new();
    let mut pending = vec![expression];

    while let Some(expression) = pending.pop() {
        let given = directly_given_values(view, expression);

        if given.is_empty() {
            values.push(expression);
        } else {
            pending.extend(given.into_iter().rev());
        }
    }

    values
}

/// Whether an expression makes its value, possibly behind trust boundaries, and doesn't get it from a `yield` or `break`.
pub(super) fn makes_value(view: BoundUnitView<'_>, expression: BoundExpressionId) -> bool {
    directly_given_values(view, behind_trust(view, expression)).is_empty()
}

/// Returns the expression that trust boundaries pass on, or the expression itself.
pub(super) fn behind_trust(view: BoundUnitView<'_>, mut expression: BoundExpressionId) -> BoundExpressionId {
    while let Some(BoundExpression::Structured(structured)) = view.expression(expression)
        && structured.kind() == BoundStructuredExpressionKind::TrustBoundary
        && let [operand] = structured.operands()
    {
        expression = *operand;
    }

    expression
}

/// Returns the values that `yield` and `break` expressions or a trust boundary give an expression directly.
pub(super) fn directly_given_values(view: BoundUnitView<'_>, expression: BoundExpressionId) -> Vec<BoundExpressionId> {
    let bound = view.expression(expression).expect("a checked expression is committed");

    let has_given_value = match bound {
        BoundExpression::Block(_) | BoundExpression::Match(_) | BoundExpression::For(_) => true,
        BoundExpression::Structured(structured) => match structured.kind() {
            BoundStructuredExpressionKind::TrustBoundary => return structured.operands().to_vec(),
            BoundStructuredExpressionKind::Conditional
            | BoundStructuredExpressionKind::While
            | BoundStructuredExpressionKind::Loop => true,
            _ => false,
        },
        _ => false,
    };

    if !has_given_value {
        return Vec::new();
    }

    transferred_values(view, expression)
}

/// Returns the expressions that give a tuple or an array its elements, in the order of the elements. A repeated array
/// has one, and an array generator has one for each `yield`.
pub(crate) fn element_values(view: BoundUnitView<'_>, expression: BoundExpressionId) -> Vec<BoundExpressionId> {
    let Some(BoundExpression::Structured(structured)) = view.expression(expression) else {
        return Vec::new();
    };

    match structured.kind() {
        BoundStructuredExpressionKind::Tuple | BoundStructuredExpressionKind::Array => structured.operands().to_vec(),
        BoundStructuredExpressionKind::RepeatedArray => structured.operands().first().copied().into_iter().collect(),
        BoundStructuredExpressionKind::ArrayGenerator => transferred_values(view, expression),
        _ => Vec::new(),
    }
}

/// Returns the values of the `yield` and `break` expressions that lead to an expression.
fn transferred_values(view: BoundUnitView<'_>, expression: BoundExpressionId) -> Vec<BoundExpressionId> {
    let bound = view.expression(expression).expect("a checked expression is committed");

    let targets = bound
        .child_blocks()
        .map(|block| view.block(block).expect("a checked block is committed").origin())
        .chain([bound.origin()])
        .map(|origin| origin.source_anchor())
        .collect::<Vec<_>>();

    let mut values = Vec::new();

    let outcome = walk_bound_unit_view(view, expression, |event| {
        if let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(inner)) = event
            && let Some(BoundExpression::ControlTransfer(transfer)) = view.expression(inner)
            && matches!(
                transfer.kind(),
                BoundControlTransferKind::Yield | BoundControlTransferKind::Break
            )
            && transfer.target().is_some_and(|target| targets.contains(&target))
        {
            values.extend(transfer.operand());
        }

        BoundWalkControl::Continue
    });

    assert_eq!(
        outcome,
        BoundWalkOutcome::Completed,
        "the expression {expression:?} must be committed"
    );

    values
}
