use std::collections::BTreeSet;

use bray_bound_tree::{
    BoundExpressionId, CheckedExpressionTypes, ConversionTarget, ExpressionTypeResult, SelectedConversion,
};
use bray_symbols::{TypeData, TypeId};

use super::operation::callable_shapes_match;
use crate::typing::inference::{
    empty_braces_accept_type, is_never, numeric_literal_accepts_type, numeric_literal_rejects_type, possible_values,
    takes_callable_type,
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

    let mut target = accepting_conversion(request, expression, actual, expected, formed_views);
    let mut is_known = !actual.is_recovered();

    let values = possible_values(request, types, expression);

    // A typed value gives its type to the input at once, so the input then has values that contradict each other. That is
    // reported by itself, unless the values can become views, which gives them one type.
    if actual.is_recovered()
        && formed_views.is_empty()
        && values
            .iter()
            .any(|(value, ty)| !ty.is_recovered() && !takes_callable_type(request, *value))
    {
        return InputMatch::Unknown;
    }

    for (value, ty) in values {
        if let Some(accepted) = accepting_conversion(request, value, ty, expected, formed_views) {
            target.get_or_insert(accepted);
            is_known &= is_final || !ty.is_recovered();

            continue;
        }

        if !ty.is_recovered() || is_overload && numeric_literal_rejects_type(request, value, expected) {
            return InputMatch::Rejected(ty.ty());
        }

        is_known &= is_final;
    }

    match target {
        Some(target) if is_known => InputMatch::Accepted(SelectedConversion::new(actual.ty(), expected, target)),
        _ => InputMatch::Unknown,
    }
}

fn accepting_conversion<C>(
    request: CheckerUnitView<'_, C>,
    value: BoundExpressionId,
    actual: ExpressionTypeResult,
    expected: TypeId,
    formed_views: &BTreeSet<(BoundExpressionId, TypeId)>,
) -> Option<ConversionTarget>
where
    C: CheckerRequestContext + ?Sized,
{
    let values = request.semantic_values();
    let takes_callable_type = takes_callable_type(request, value);

    // A function name or a lambda takes the type of its place. Its own contract is compared with that type once all types
    // are known.
    let has_type = |ty| {
        actual.ty() == ty
            || takes_callable_type && callable_shapes_match(values, actual.ty(), ty)
            || formed_views.contains(&(value, ty))
    };

    if has_type(expected) || empty_braces_accept_type(request, value, expected) {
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
