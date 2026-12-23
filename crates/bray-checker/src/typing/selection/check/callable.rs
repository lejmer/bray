use bray_bound_tree::{BoundExpression, CheckedExpressionTypes, SelectedCall};
use bray_diagnostics::{DiagnosticNoteKind, DiagnosticSelectionKind};
use bray_symbols::TypeData;

use super::outcome::complete;
use crate::typing::selection::{
    CallableCandidate, CallableSelectionRequest, CandidateSelection, ReceiverCapability,
    SelectionCandidateRejectionReason, SelectionFailure, call,
};
use crate::{CheckerOutcome, CheckerQueryError, CheckerRequestContext, CheckerUnitView};

pub(crate) fn select_callable<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    input: CallableSelectionRequest,
) -> CheckerOutcome<CandidateSelection<SelectedCall>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let expression = input.expression();

    callable_outcome(request, types, expression, call::select(request, types, input))
}

pub(crate) fn select_callable_candidates<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    input: &CallableSelectionRequest,
    candidates: &[CallableCandidate],
) -> CheckerOutcome<CandidateSelection<SelectedCall>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let result = call::select_candidates(request, types, input, candidates);

    callable_outcome(request, types, input.expression(), result)
}

fn callable_outcome<C, Error>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    expression: bray_bound_tree::BoundExpressionId,
    result: Result<Option<CandidateSelection<SelectedCall>>, Error>,
) -> CheckerOutcome<CandidateSelection<SelectedCall>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
    Error: Into<CheckerQueryError<C::UpstreamError>>,
{
    match result {
        Ok(Some(selection)) => {
            let note = consumes_borrowed_view(request, types, expression, &selection)
                .then_some(DiagnosticNoteKind::ConsumeOwnedView);

            complete(request, expression, DiagnosticSelectionKind::Callable, selection, note)
        }
        Ok(None) => CheckerOutcome::Cancelled,
        Err(error) => CheckerOutcome::from_query_error(error),
    }
}

/// Whether a call failed because its method consumes the value of a trait view that the receiver only borrows.
fn consumes_borrowed_view<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    expression: bray_bound_tree::BoundExpressionId,
    selection: &CandidateSelection<SelectedCall>,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let CandidateSelection::Failed(SelectionFailure::Incompatible(rejections)) = selection else {
        return false;
    };

    let needs_owner = rejections.iter().any(|rejection| {
        matches!(
            rejection.reason(),
            SelectionCandidateRejectionReason::ReceiverCapability {
                provided: ReceiverCapability::Shared | ReceiverCapability::Mutable,
                required,
            } if required.consumes()
        )
    });

    let Some(BoundExpression::Call(call)) = request.view().expression(expression) else {
        return false;
    };

    let Some(BoundExpression::MemberAccess(member)) = request.view().expression(call.callee()) else {
        return false;
    };

    let Some(receiver) = types.expression(member.receiver()) else {
        return false;
    };

    let values = request.semantic_values();
    let mut ty = receiver.ty();

    while let TypeData::Borrow { target, .. } | TypeData::OwnedIndirection { target, .. } = values.type_data(ty) {
        ty = *target;
    }

    needs_owner && matches!(values.type_data(ty), TypeData::TraitView(_))
}
