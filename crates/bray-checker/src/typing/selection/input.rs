use std::collections::BTreeSet;

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundStructuredExpressionKind, CheckedExpressionTypes, ConversionTarget,
    ExpressionTypeResult, SelectedConversion,
};
use bray_symbols::{TypeData, TypeId};

use super::operation::callable_shapes_match;
use crate::typing::inference::{
    array_length, element_values, empty_braces_accept_type, is_absence, is_never, numeric_literal_accepts_type,
    numeric_literal_rejects_type, possible_values,
};
use crate::{CheckerRequestContext, CheckerUnitView};

/// How an argument or a construction input fits the type of its place.
pub(super) enum InputMatch {
    Accepted(SelectedConversion),
    /// The place doesn't accept a value of this type that the input can have.
    Rejected(TypeId),
    /// An error or a missing type leaves it open.
    Unknown,
}

/// Checks each value that an input can have against the type of its place.
///
/// The values in `formed_views` can each become the trait view next to them, which then counts as their type.
///
/// With `is_overload`, a literal without a type of its own already rules out a type that can't hold it. With `is_final`, a
/// value without a type never gets one, so the type of the input is enough.
pub(super) fn match_input<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    expression: BoundExpressionId,
    expected: TypeId,
    formed_views: &BTreeSet<(BoundExpressionId, TypeId)>,
    is_overload: bool,
    is_final: bool,
) -> InputMatch
where
    C: CheckerRequestContext + ?Sized,
{
    let actual = types
        .given_value(expression)
        .unwrap_or_else(|| panic!("selection requires a checked type for {expression:?}"));

    let mut target = accepting_conversion(request, types, expression, actual, expected, formed_views);
    let values = possible_values(request, types, expression);

    // Nothing gives `none` a type once types are final, and then each nullable place still accepts it.
    let is_absent = is_final && values.iter().all(|(value, _)| is_absence(request, *value));
    let mut is_known = !actual.is_recovered() || is_absent;

    // A typed value gives its type to the input at once, so the input then has values that contradict each other. That is
    // reported by itself, unless the values can become views, which gives them one type.
    if actual.is_recovered()
        && formed_views.is_empty()
        && values
            .iter()
            .any(|(value, ty)| !ty.is_recovered() && !types.takes_callable_type(*value))
    {
        return InputMatch::Unknown;
    }

    for (value, ty) in values {
        if let Some(accepted) = accepting_conversion(request, types, value, ty, expected, formed_views) {
            target.get_or_insert(accepted);
            is_known &= is_final || !ty.is_recovered();

            continue;
        }

        let matches_elements =
            match_elements(request, types, (value, ty), expected, formed_views, is_overload, is_final);

        match matches_elements {
            Some(InputMatch::Accepted(_)) => {
                target.get_or_insert(ConversionTarget::Identity);
                is_known &= is_final || !ty.is_recovered();

                continue;
            }
            Some(InputMatch::Unknown) => return InputMatch::Unknown,
            Some(InputMatch::Rejected(_)) if is_overload => return InputMatch::Rejected(ty.ty()),
            Some(InputMatch::Rejected(_)) | None => {}
        }

        let is_ruled_out =
            || numeric_literal_rejects_type(request, value, expected) || absence_rejects_type(request, value, expected);

        if !ty.is_recovered() || is_overload && is_ruled_out() {
            return InputMatch::Rejected(ty.ty());
        }

        is_known &= is_final;
    }

    match target {
        Some(target) if is_known => InputMatch::Accepted(SelectedConversion::new(actual.ty(), expected, target)),
        _ => InputMatch::Unknown,
    }
}

/// Whether a value is `none` and a type has no absent state.
fn absence_rejects_type<C>(request: CheckerUnitView<'_, C>, value: BoundExpressionId, expected: TypeId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    is_absence(request, value)
        && !matches!(
            request.semantic_values().type_data(expected),
            TypeData::Nullable(_) | TypeData::Error
        )
}

/// Checks each element of a tuple or an array expression against the element type of its place. Returns nothing when the
/// value or the place has no elements, or when they have different numbers of them.
fn match_elements<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    (value, ty): (BoundExpressionId, ExpressionTypeResult),
    expected: TypeId,
    formed_views: &BTreeSet<(BoundExpressionId, TypeId)>,
    is_overload: bool,
    is_final: bool,
) -> Option<InputMatch>
where
    C: CheckerRequestContext + ?Sized,
{
    let values = request.semantic_values();

    let place = match values.type_data(expected) {
        TypeData::Nullable(contained) => values.type_data(*contained),
        place => place,
    };

    let Some(BoundExpression::Structured(structured)) = request.view().expression(value) else {
        return None;
    };

    let elements = element_values(request.view(), value);
    let is_tuple = structured.kind() == BoundStructuredExpressionKind::Tuple;

    let fits = match (place, values.type_data(ty.ty())) {
        (TypeData::Tuple(places), _) => is_tuple && places.len() == elements.len(),
        (TypeData::Array { length, .. }, TypeData::Array { length: own, .. }) => length == own,
        (TypeData::Array { length, .. }, _) if structured.kind() == BoundStructuredExpressionKind::Array => {
            *length == array_length(request, elements.len())
        }
        (TypeData::Array { .. }, _) => !is_tuple,
        _ => false,
    };

    if !fits || elements.is_empty() {
        return None;
    }

    let mut is_known = true;

    for (position, element) in elements.into_iter().enumerate() {
        let place = place.element(position).expect("the place has as many elements");

        match match_input(request, types, element, place, formed_views, is_overload, is_final) {
            InputMatch::Accepted(_) => {}
            InputMatch::Rejected(element) => return Some(InputMatch::Rejected(element)),
            InputMatch::Unknown => is_known = false,
        }
    }

    let accepted = SelectedConversion::new(ty.ty(), expected, ConversionTarget::Identity);

    Some(if is_known {
        InputMatch::Accepted(accepted)
    } else {
        InputMatch::Unknown
    })
}

fn accepting_conversion<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    value: BoundExpressionId,
    actual: ExpressionTypeResult,
    expected: TypeId,
    formed_views: &BTreeSet<(BoundExpressionId, TypeId)>,
) -> Option<ConversionTarget>
where
    C: CheckerRequestContext + ?Sized,
{
    let values = request.semantic_values();
    let takes_callable_type = types.takes_callable_type(value);

    // A function or a lambda takes the type of its place. Its own contract is compared with that type once all types
    // are known.
    let has_type = |ty| {
        actual.ty() == ty
            || takes_callable_type && callable_shapes_match(values, actual.ty(), ty)
            || formed_views.contains(&(value, ty))
    };

    let accepts_absence = is_absence(request, value) && matches!(values.type_data(expected), TypeData::Nullable(_));

    if has_type(expected) || accepts_absence || empty_braces_accept_type(request, value, expected) {
        Some(ConversionTarget::Identity)
    } else if is_never(request, actual) {
        // The call never gets such a value.
        Some(ConversionTarget::Identity)
    } else if matches!(values.type_data(expected), TypeData::Nullable(contained) if has_type(*contained)) {
        Some(ConversionTarget::NullablePresent)
    } else if numeric_literal_accepts_type(request, value, expected) {
        Some(ConversionTarget::BuiltInScalar)
    } else {
        None
    }
}
