use bray_bound_tree::{BoundExpression, BoundOperator, CheckedExpressionTypes, SelectedOperation, SelectionKind};
use bray_diagnostics::{DiagnosticNoteKind, DiagnosticSelectionKind};
use bray_symbols::TypeData;

use super::outcome::complete;
use crate::typing::selection::{
    CandidateSelection, IterationSourceSelectionRequest, OperationSelectionRequest, iteration, operation,
};
use crate::{CheckerOutcome, CheckerRequestContext, CheckerUnitView};

pub(crate) fn select_operation<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    input: OperationSelectionRequest,
) -> CheckerOutcome<CandidateSelection<SelectedOperation>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let expression = input.expression();
    let kind = input.kind();

    let selection = match operation::select(request, types, input) {
        Ok(Some(selection)) => selection,
        Ok(None) => return CheckerOutcome::Cancelled,
        Err(error) => return CheckerOutcome::from_query_error(error),
    };

    let note = if matches!(selection, CandidateSelection::Failed(_)) {
        match failed_comparison_note(request, types, expression) {
            CheckerOutcome::Complete(result) => *result.value(),
            CheckerOutcome::Cancelled => return CheckerOutcome::Cancelled,
            CheckerOutcome::UpstreamFailure(error) => return CheckerOutcome::UpstreamFailure(error),
        }
    } else {
        None
    };

    complete(request, expression, diagnostic_selection_kind(kind), selection, note)
}

/// Returns the hint for a comparison that found no implementation, or nothing for any other failed operation.
///
/// A trait view or a callable on the left has no equality or order. A nullable value on the left of a plain value of its
/// contents, as in `first == other` for `first: Version?` and `other: Version`, adapts the plain value to `Version?`
/// only through a copy, so the hint suggests comparing the present value when the type can't be copied.
fn failed_comparison_note<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    expression: bray_bound_tree::BoundExpressionId,
) -> CheckerOutcome<Option<DiagnosticNoteKind>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(BoundExpression::Binary(binary)) = request.view().expression(expression) else {
        return CheckerOutcome::without_diagnostics(None);
    };

    if !matches!(
        binary.operator(),
        BoundOperator::Equal
            | BoundOperator::NotEqual
            | BoundOperator::Less
            | BoundOperator::LessEqual
            | BoundOperator::Greater
            | BoundOperator::GreaterEqual
    ) {
        return CheckerOutcome::without_diagnostics(None);
    }

    let operand_type = |operand| {
        types
            .expression(operand)
            .filter(|result| !result.is_recovered())
            .map(|result| result.ty())
    };

    let [left, right] = *binary.operands() else {
        panic!("binary expression {expression:?} has two operands");
    };

    let (Some(left), Some(right)) = (operand_type(left), operand_type(right)) else {
        return CheckerOutcome::without_diagnostics(None);
    };

    let values = request.semantic_values();

    if matches!(
        values.type_data(values.unborrowed_type(left)),
        TypeData::TraitView(_) | TypeData::Callable(_)
    ) {
        return CheckerOutcome::without_diagnostics(Some(DiagnosticNoteKind::CompareWhatViewOrCallableGives));
    }

    if values.type_data(left) != &TypeData::Nullable(right) {
        return CheckerOutcome::without_diagnostics(None);
    }

    match crate::type_is_copyable(request, right) {
        CheckerOutcome::Complete(copyable) => {
            CheckerOutcome::without_diagnostics((!*copyable.value()).then_some(DiagnosticNoteKind::ComparePresentValue))
        }
        CheckerOutcome::Cancelled => CheckerOutcome::Cancelled,
        CheckerOutcome::UpstreamFailure(error) => CheckerOutcome::UpstreamFailure(error),
    }
}

pub(crate) fn select_iteration_source<C>(
    request: CheckerUnitView<'_, C>,
    input: &IterationSourceSelectionRequest,
) -> CheckerOutcome<CandidateSelection<bray_bound_tree::SelectedIterationSource>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    complete(
        request,
        input.expression(),
        DiagnosticSelectionKind::IterationSource,
        iteration::select(input),
        None,
    )
}

const fn diagnostic_selection_kind(kind: SelectionKind) -> DiagnosticSelectionKind {
    match kind {
        SelectionKind::Callable => DiagnosticSelectionKind::Callable,
        SelectionKind::Member => DiagnosticSelectionKind::Member,
        SelectionKind::Operator => DiagnosticSelectionKind::Operator,
        SelectionKind::Index => DiagnosticSelectionKind::Index,
        SelectionKind::Construction => DiagnosticSelectionKind::Construction,
        SelectionKind::Conversion => DiagnosticSelectionKind::Conversion,
        SelectionKind::Implementation => DiagnosticSelectionKind::Implementation,
    }
}
