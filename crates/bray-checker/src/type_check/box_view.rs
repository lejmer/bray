use std::collections::BTreeMap;

use bray_bound_tree::BoundExpressionId;
use bray_symbols::{TypeData, TypeId};

use super::constraints::{add_operand_expectation, contained_type};
use super::inference::{ExpectationOrigin, ExpectedType, InferenceTypeId, TypeInferenceContext};
use super::values::given_values;
use crate::{CheckerRequestContext, CheckerUnitView};

/// Gives a box the type of the box of a trait view that its place expects, when both have the same storage policy.
pub(super) fn view_box<C>(
    request: CheckerUnitView<'_, C>,
    variable: InferenceTypeId,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    let values = request.semantic_values();

    let Some(actual) = inference.evidence(variable) else {
        return;
    };

    let TypeData::OwnedIndirection { storage, target } = values.type_data(actual) else {
        return;
    };

    if matches!(values.type_data(*target), TypeData::TraitView(_) | TypeData::Slice(_))
        || inference.is_recovered(variable)
        || inference.is_borrowed(variable)
    {
        return;
    }

    let expected = inference
        .unique_matching_expectation(variable, |ty| owned_view(request, ty).is_some())
        .filter(|expected| expected.origin == ExpectationOrigin::Place)
        .and_then(|expected| owned_view(request, expected.ty));

    if let Some((view, policy)) = expected
        && policy == *storage
    {
        inference.view_box(variable, view);
    }
}

/// Gives a value of a join the view that the place of the join expects, and then gives the join its type.
///
/// Before anything expected a view, the values can have given the join their own type, or different types.
pub(super) fn view_transferred_value<C>(
    request: CheckerUnitView<'_, C>,
    expected: ExpectedType,
    value: BoundExpressionId,
    join: InferenceTypeId,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    let values = request.semantic_values();
    let view = contained_type(request, expected.ty).unwrap_or(expected.ty);

    let is_view = values.is_owned_view(view)
        || matches!(values.type_data(view), TypeData::Borrow { target, .. }
            if matches!(values.type_data(*target), TypeData::TraitView(_)));

    if expected.origin != ExpectationOrigin::Place || !is_view {
        return;
    }

    add_operand_expectation(request, Some(value), Some(expected), variables, inference);

    if inference.evidence(variables[&value]) == Some(view) {
        inference.settle_join(join, expected.ty, value);
    }
}

/// Returns the expressions whose own box became a view, each with the type of the view. An `if`, a block or another
/// expression that only passes a value on has the type of the view itself.
pub(super) fn box_views<C>(
    request: CheckerUnitView<'_, C>,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) -> BTreeMap<BoundExpressionId, (TypeId, TypeId)>
where
    C: CheckerRequestContext + ?Sized,
{
    variables
        .iter()
        .filter_map(|(&expression, &variable)| {
            let viewed = inference.viewed_box(variable)?;
            let view = inference.evidence(variable).filter(|_| !inference.is_recovered(variable))?;

            (given_values(request.view(), expression) == [expression]).then_some((expression, (viewed, view)))
        })
        .collect()
}

/// Returns the type of a box of a trait view that a place of type `ty` or its nullable type takes, and its storage
/// policy.
fn owned_view<C>(request: CheckerUnitView<'_, C>, ty: TypeId) -> Option<(TypeId, TypeId)>
where
    C: CheckerRequestContext + ?Sized,
{
    let values = request.semantic_values();
    let view = contained_type(request, ty).unwrap_or(ty);

    match values.type_data(view) {
        TypeData::OwnedIndirection { storage, .. } if values.is_owned_view(view) => Some((view, *storage)),
        _ => None,
    }
}
