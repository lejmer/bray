use std::collections::BTreeMap;

use bray_bound_tree::BoundExpressionId;
use bray_symbols::{TypeData, TypeId};

use super::constraints::contained_type;
use super::inference::{ExpectationOrigin, ExpectedType, InferenceTypeId, TypeInferenceContext};
use super::values::makes_value;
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

/// Expects a type of a join, which is what an `if`, a block or another expression with several values has.
///
/// Where a place expects a view, each value becomes that view on its own. The types that the values gave the join before
/// then no longer matter.
pub(super) fn expect_of_join<C>(
    request: CheckerUnitView<'_, C>,
    join: InferenceTypeId,
    expected: ExpectedType,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    if inference.add_expectation(join, expected) && expects_view(request, expected) {
        inference.settle_join(join, expected.ty);
    }
}

/// Whether a place expects a box or a borrow of a trait view, or a nullable type of one.
pub(super) fn expects_view<C>(request: CheckerUnitView<'_, C>, expected: ExpectedType) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let values = request.semantic_values();
    let view = contained_type(request, expected.ty).unwrap_or(expected.ty);

    expected.origin == ExpectationOrigin::Place
        && (values.is_owned_view(view)
            || matches!(values.type_data(view), TypeData::Borrow { target, .. }
                if matches!(values.type_data(*target), TypeData::TraitView(_))))
}

/// Returns the expressions whose own box became a view, each with its own type and the type of the view. An `if`, a
/// block or another expression with several values has the type of the view itself.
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

            makes_value(request.view(), expression).then_some((expression, (viewed, view)))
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
