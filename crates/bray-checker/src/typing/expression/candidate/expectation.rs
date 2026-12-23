use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{BoundExpression, BoundExpressionId, BoundReferenceTarget};
use bray_symbols::{CallableSignatureQuery, GenericConstraintsQuery, GenericTypeConstraintsQuery, TypeData, TypeId};

use crate::typing::inference::{ExpressionTypeSession, SessionProgress};
use crate::{
    CallableCandidate, CheckerQueryError, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView,
    NestedCallableEvidence,
};

use super::converge::call_selection_request;
use super::materialize::{dependency_progress, materialize_call_candidates};
use super::prepare::{PreparedCall, SelectedExpressions};

pub(super) fn defer_callable_selection<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
    deferred: &mut BTreeSet<BoundExpressionId>,
) -> Result<SessionProgress<()>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let callee = match request.view().expression(expression) {
        Some(BoundExpression::Call(call)) => call.callee(),
        Some(BoundExpression::ErrorCall(call)) => call.callee(),
        _ => panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in defer_callable_selection"
        ),
    };

    deferred.insert(expression);

    defer_expression_tree(request, callee, deferred)
}

pub(super) fn nested_callable_target<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
    nested_callables: &[NestedCallableEvidence],
    initializers: &BTreeMap<bray_symbols::LocalBindingSymbolId, BoundExpressionId>,
) -> Result<
    Option<(bray_symbols::AnonymousCallableSymbolId, bray_bound_tree::BoundUnitKey)>,
    CheckerQueryError<C::UpstreamError>,
>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(BoundExpression::Call(call)) = request.view().expression(expression) else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in nested_callable_target"
        );
    };

    let mut callee = call.callee();

    while let Some(BoundExpression::Name(name)) = request.view().expression(callee) {
        let BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Binding(binding)) = name.target() else {
            return Ok(None);
        };

        let Some(initializer) = initializers.get(&binding) else {
            return Ok(None);
        };

        callee = *initializer;
    }

    let Some(BoundExpression::AnonymousCallable(anonymous)) = request.view().expression(callee) else {
        return Ok(None);
    };

    let mut matching = nested_callables.iter().filter(|evidence| evidence.expression() == callee);

    let Some(evidence) = matching.next() else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in nested_callable_target"
        );
    };

    if matching.next().is_some() {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in nested_callable_target"
        );
    }

    Ok(Some((evidence.callable(), anonymous.unit().clone())))
}

fn defer_expression_tree<C>(
    request: CheckerUnitView<'_, C>,
    root: BoundExpressionId,
    deferred: &mut BTreeSet<BoundExpressionId>,
) -> Result<SessionProgress<()>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut pending = vec![root];

    while let Some(expression) = pending.pop() {
        if request.is_cancelled() {
            return Ok(SessionProgress::Cancelled);
        }

        if !deferred.insert(expression) {
            continue;
        }

        let Some(bound) = request.view().expression(expression) else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in defer_expression_tree"
            );
        };

        pending.extend(bound.child_expressions());
    }

    Ok(SessionProgress::Complete(()))
}

pub(super) fn add_candidate_expectations<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    prepared: &SelectedExpressions<'_>,
    session: &mut ExpressionTypeSession<'_, C>,
) -> Result<SessionProgress<()>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    for prepared_call in &prepared.calls {
        if request.is_cancelled() {
            return Ok(SessionProgress::Cancelled);
        }

        let materialized = match dependency_progress(materialize_call_candidates(
            request,
            types,
            prepared_call,
            &prepared.member_targets,
            session.is_final(),
        ))? {
            SessionProgress::Complete(materialized) => materialized,
            SessionProgress::Cancelled => return Ok(SessionProgress::Cancelled),
        };

        let Some(materialized) = materialized else {
            continue;
        };

        let candidates = &materialized.candidates;

        let Some(BoundExpression::Call(call)) = request.view().expression(prepared_call.expression) else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in add_candidate_expectations"
            );
        };

        let available = candidates.iter().collect::<Vec<_>>();

        for (ordinal, argument) in call.arguments().iter().enumerate() {
            let expected = common_parameter_type(request, &available, call.arguments(), ordinal)?;

            let Some(expected) = expected else {
                continue;
            };

            session.add_expectation(argument.expression(), expected);
        }

        let Some(candidates) = viable_candidates(request, types, prepared_call, &prepared.member_targets, candidates)?
        else {
            return Ok(SessionProgress::Cancelled);
        };

        if let Some(callable_type) = common_candidate_type(&candidates) {
            session.add_evidence(call.callee(), callable_type);
        }

        for (ordinal, argument) in call.arguments().iter().enumerate() {
            let Some(expected) = common_parameter_type(request, &candidates, call.arguments(), ordinal)? else {
                continue;
            };

            session.add_expectation(argument.expression(), expected);
        }
    }

    Ok(SessionProgress::Complete(()))
}

fn viable_candidates<'candidate, C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    prepared: &PreparedCall,
    member_targets: &BTreeMap<BoundExpressionId, bray_bound_tree::MemberTarget>,
    candidates: &'candidate [CallableCandidate],
) -> Result<Option<Vec<&'candidate CallableCandidate>>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    // The probe borrows the prepared candidates while owning only the source call surface.
    let input = match call_selection_request(request, types, prepared, member_targets, candidates) {
        Ok(input) => input,
        Err(CheckerQueryError::Cancelled) => return Ok(None),
        Err(CheckerQueryError::Upstream(error)) => {
            return Err(CheckerQueryError::Upstream(error));
        }
    };

    let Some(indices) = crate::typing::selection::viable_candidate_indices(request, types, &input, candidates) else {
        return Ok(None);
    };

    let viable = indices.into_iter().map(|index| &candidates[index]).collect();

    Ok(Some(viable))
}

fn common_candidate_type(candidates: &[&CallableCandidate]) -> Option<TypeId> {
    common_candidate_value(candidates, |candidate| Some(candidate.callable_type()))
}

fn common_parameter_type<C>(
    request: CheckerUnitView<'_, C>,
    candidates: &[&CallableCandidate],
    arguments: &[bray_bound_tree::BoundArgument],
    ordinal: usize,
) -> Result<Option<TypeId>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut expected = None;

    for candidate in candidates {
        let callable = request.semantic_values().type_data(candidate.callable_type());

        let TypeData::Callable(callable) = callable else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in common_parameter_type"
            );
        };

        let Some(mapping) = crate::typing::selection::map_argument_parameter_indices(
            arguments,
            callable.parameters(),
            callable.is_variadic(),
        ) else {
            return Ok(None);
        };

        let Some(parameter_index) = mapping.get(ordinal).copied() else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in common_parameter_type"
            );
        };

        let Some(parameter_index) = parameter_index else {
            return Ok(None);
        };

        let Some(parameter) = callable.parameters().get(parameter_index) else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in common_parameter_type"
            );
        };

        match expected {
            Some(expected) if expected != parameter.ty() => return Ok(None),
            Some(_) => {}
            None => expected = Some(parameter.ty()),
        }
    }

    Ok(expected)
}

fn common_candidate_value<T: Copy + Eq>(
    candidates: &[&CallableCandidate],
    value: impl FnMut(&CallableCandidate) -> Option<T>,
) -> Option<T> {
    common_value(candidates.iter().copied().map(value))
}

fn common_value<T: Copy + Eq>(values: impl IntoIterator<Item = Option<T>>) -> Option<T> {
    let mut values = values.into_iter();

    let first = values.next()??;

    values.all(|value| value == Some(first)).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::common_value;

    #[test]
    fn common_candidate_expectations_require_structural_agreement() {
        assert_eq!(common_value([Some(7_u8), Some(7)]), Some(7));
        assert_eq!(common_value([Some(1_u8), Some(2)]), None);
        assert_eq!(common_value([Some(1_u8), None]), None);
    }
}
