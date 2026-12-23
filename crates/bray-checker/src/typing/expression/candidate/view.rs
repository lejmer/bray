use std::collections::BTreeSet;

use bray_bound_tree::{BoundArgument, BoundExpression, BoundExpressionId, BoundStructuredExpressionKind};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    CheckedConstraintKind, GenericConstraintsQuery, GenericTypeConstraintsQuery, TraitApplicationId, TypeData, TypeId,
};

use super::constraints::{active_generic_constraints, constraint_follows};
use crate::typing::inference::possible_values;
use crate::{
    CallableCandidate, CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView,
};

/// Returns the values of the arguments that can become a trait view which a parameter of a candidate names, each with
/// the type of that view.
///
/// A single candidate gives its arguments their types before they are compared, so only several candidates need this.
pub(super) fn formed_views<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    arguments: &[BoundArgument],
    candidates: &[CallableCandidate],
) -> CheckerQueryResult<BTreeSet<(BoundExpressionId, TypeId)>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let mut formed = BTreeSet::new();

    if candidates.len() < 2 {
        return Ok(formed);
    }

    let views = candidates
        .iter()
        .flat_map(|candidate| parameter_views(request, candidate))
        .collect::<BTreeSet<_>>();

    if views.is_empty() {
        return Ok(formed);
    }

    let mut diagnostics = DiagnosticBag::new();
    let mut normalizer = crate::TypeNormalizer::new(request.context(), None);

    // The candidates report the errors of the surrounding constraints.
    let known =
        active_generic_constraints(request.context(), request.semantic_context(), &mut diagnostics, &mut normalizer)?;

    let values = arguments
        .iter()
        .flat_map(|argument| possible_values(request, types, argument.expression()));

    for (value, ty) in values.filter(|(_, ty)| !ty.is_recovered()) {
        for &view in &views {
            let Some((subject, application)) = view_requirement(request, value, ty.ty(), view) else {
                continue;
            };

            let mut diagnostics = DiagnosticBag::new();
            let implemented = CheckedConstraintKind::TraitSatisfaction { subject, application };

            // An error of the implementation itself is reported where the view forms.
            if constraint_follows(request.context(), implemented, &known, &mut diagnostics)? || diagnostics.has_errors()
            {
                formed.insert((value, view));
            }
        }
    }

    Ok(formed)
}

/// Returns the borrows and boxes of trait views that the parameters of a candidate take, also as nullable types.
fn parameter_views<C>(request: CheckerUnitView<'_, C>, candidate: &CallableCandidate) -> Vec<TypeId>
where
    C: CheckerRequestContext + ?Sized,
{
    let values = request.semantic_values();

    let TypeData::Callable(callable) = values.type_data(candidate.callable_type()) else {
        panic!("a callable candidate has a callable type: {candidate:?}");
    };

    callable
        .parameters()
        .iter()
        .map(|parameter| match values.type_data(parameter.ty()) {
            TypeData::Nullable(contained) => *contained,
            _ => parameter.ty(),
        })
        .filter(|&ty| match values.type_data(ty) {
            TypeData::Borrow { target, .. } | TypeData::OwnedIndirection { target, .. } => {
                matches!(values.type_data(*target), TypeData::TraitView(_))
            }
            _ => false,
        })
        .collect()
}

/// Returns the type that has to implement a trait so that a value becomes `view`, or nothing when the value has no form
/// that becomes one. Only a borrow expression forms a borrowed view, while every box can become an owned one.
fn view_requirement<C>(
    request: CheckerUnitView<'_, C>,
    value: BoundExpressionId,
    ty: TypeId,
    view: TypeId,
) -> Option<(TypeId, TraitApplicationId)>
where
    C: CheckerRequestContext + ?Sized,
{
    let values = request.semantic_values();

    let (subject, target) = match (values.type_data(ty), values.type_data(view)) {
        (TypeData::Borrow { kind, target: subject }, TypeData::Borrow { kind: expected, target })
            if kind == expected && is_borrow_expression(request, value) =>
        {
            (*subject, *target)
        }
        (
            TypeData::OwnedIndirection { storage, target: subject },
            TypeData::OwnedIndirection { storage: expected, target },
        ) if storage == expected => (*subject, *target),
        _ => return None,
    };

    if matches!(values.type_data(subject), TypeData::TraitView(_) | TypeData::Slice(_)) {
        return None;
    }

    match values.type_data(target) {
        TypeData::TraitView(application) => Some((subject, *application)),
        _ => None,
    }
}

fn is_borrow_expression<C>(request: CheckerUnitView<'_, C>, expression: BoundExpressionId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    matches!(request.view().expression(expression), Some(BoundExpression::Structured(structured))
        if structured.kind() == BoundStructuredExpressionKind::Borrow)
}
