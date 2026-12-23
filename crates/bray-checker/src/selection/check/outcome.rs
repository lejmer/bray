use bray_bound_tree::{BoundExpression, BoundReferenceTarget};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, DiagnosticSelectionCandidates,
    DiagnosticSelectionKind, DiagnosticSelectionRejections, SeverityKind,
};
use bray_symbols::AnySymbolId;

use super::candidate::{diagnostic_candidate, selection_candidate_locations};
use super::rejection::{diagnostic_rejection, failure_candidates};
use crate::diagnostic::{diagnostic_id, expression_span};
use crate::selection::{CandidateSelection, SelectionFailure, SelectionRejectedCandidate};
use crate::{CheckerOutcome, CheckerRequestContext, CheckerUnitView};

pub(super) fn complete<C, T>(
    request: CheckerUnitView<'_, C>,
    expression: bray_bound_tree::BoundExpressionId,
    kind: DiagnosticSelectionKind,
    selection: CandidateSelection<T>,
    note: Option<DiagnosticNoteKind>,
) -> CheckerOutcome<CandidateSelection<T>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let CandidateSelection::Failed(failure) = &selection else {
        return CheckerOutcome::without_diagnostics(selection);
    };

    let Some(diagnostic_kind) = failure_diagnostic_kind(failure) else {
        return CheckerOutcome::without_diagnostics(selection);
    };

    let span = expression_span(request, expression);

    let mut diagnostic = Diagnostic::new(diagnostic_id(0), diagnostic_kind, SeverityKind::Error)
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::SelectionFailure, span))
        .with_arg(DiagnosticArg::selection_kind(kind));

    if let Some(candidates) = failure_candidates(failure) {
        let retained = candidates
            .iter()
            .take(DiagnosticSelectionCandidates::MAXIMUM)
            .map(|candidate| diagnostic_candidate(request, candidate))
            .collect::<Result<Vec<_>, _>>();

        let retained = match retained {
            Ok(candidates) => candidates,
            Err(error) => return CheckerOutcome::from_query_error(error),
        };

        let diagnostic_candidates = DiagnosticSelectionCandidates::try_from_prefix(retained, candidates.len());

        let diagnostic_candidates = match diagnostic_candidates {
            Ok(candidates) => candidates,
            Err(_) => {
                panic!(
                    "A diagnostic selection summary cannot represent the complete candidate count. in complete, kind: {:?}, count: {:?}",
                    "candidates",
                    candidates.len()
                );
            }
        };

        diagnostic = diagnostic.with_arg(DiagnosticArg::selection_candidates(diagnostic_candidates));

        let related = match selection_candidate_locations(
            request,
            &candidates[..candidates.len().min(DiagnosticSelectionCandidates::MAXIMUM)],
            span,
        ) {
            Ok(related) => related,
            Err(error) => return CheckerOutcome::from_query_error(error),
        };

        for location in related {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::SelectionCandidate,
                location,
            ));
        }
    }

    if let SelectionFailure::Incompatible(rejections) = failure {
        let retained = rejections
            .iter()
            .take(DiagnosticSelectionRejections::MAXIMUM)
            .map(|rejection| diagnostic_rejection(request, rejection))
            .collect::<Result<Vec<_>, _>>();

        let retained = match retained {
            Ok(rejections) => rejections,
            Err(error) => return CheckerOutcome::from_query_error(error),
        };

        let diagnostic_rejections = match DiagnosticSelectionRejections::try_from_prefix(retained, rejections.len()) {
            Ok(rejections) => rejections,
            Err(_) => {
                panic!(
                    "A diagnostic selection summary cannot represent the complete candidate count. in complete, kind: {:?}, count: {:?}",
                    "rejections",
                    rejections.len()
                );
            }
        };

        diagnostic = diagnostic.with_arg(DiagnosticArg::selection_rejections(diagnostic_rejections));

        let retained_candidates = rejections
            .iter()
            .take(DiagnosticSelectionRejections::MAXIMUM)
            .map(SelectionRejectedCandidate::candidate)
            .cloned()
            .collect::<Vec<_>>();

        let related = match selection_candidate_locations(request, &retained_candidates, span) {
            Ok(related) => related,
            Err(error) => return CheckerOutcome::from_query_error(error),
        };

        for location in related {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::SelectionCandidate,
                location,
            ));
        }
    }

    match failure {
        SelectionFailure::Ambiguous(_) => {
            diagnostic = diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::SelectionMustBeDisambiguated));
        }
        SelectionFailure::Unavailable | SelectionFailure::Incompatible(_)
            if calls_local_with_generic_arguments(request, expression) =>
        {
            diagnostic = diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::ParenthesizeComparison));
        }
        SelectionFailure::Unavailable | SelectionFailure::Incompatible(_) if let Some(note) = note => {
            diagnostic = diagnostic.with_note(DiagnosticNote::new(note));
        }
        SelectionFailure::Inaccessible { .. } => {}
        SelectionFailure::Unavailable | SelectionFailure::Incompatible(_) | SelectionFailure::Recovered => {}
    }

    CheckerOutcome::complete(selection, DiagnosticBag::single(diagnostic))
}

/// Whether `expression` passes generic arguments to a local value or a parameter, as `a < b || c > (d)` does when it
/// was meant as two comparisons.
fn calls_local_with_generic_arguments<C>(
    request: CheckerUnitView<'_, C>,
    expression: bray_bound_tree::BoundExpressionId,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(BoundExpression::Call(call)) = request.view().expression(expression) else {
        return false;
    };

    !call.generic_arguments().is_empty()
        && matches!(
            request.view().expression(call.callee()),
            Some(BoundExpression::Name(name)) if matches!(
                name.target().declared(),
                BoundReferenceTarget::Local(_) | BoundReferenceTarget::Surface(AnySymbolId::CallableParameter(_))
            )
        )
}

const fn failure_diagnostic_kind(failure: &SelectionFailure) -> Option<DiagnosticKind> {
    match failure {
        SelectionFailure::Unavailable => Some(DiagnosticKind::CheckingNoApplicableCandidate),
        SelectionFailure::Ambiguous(_) => Some(DiagnosticKind::CheckingAmbiguousCandidate),
        SelectionFailure::Inaccessible { .. } => None,
        SelectionFailure::Incompatible(_) => Some(DiagnosticKind::CheckingIncompatibleCandidate),
        SelectionFailure::Recovered => None,
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticKind;

    use super::failure_diagnostic_kind;
    use crate::selection::{SelectionFailure, SelectionInaccessibility};

    #[test]
    fn selection_failures_map_to_exact_structured_diagnostics() {
        let cases = [
            (
                SelectionFailure::Unavailable,
                Some(DiagnosticKind::CheckingNoApplicableCandidate),
            ),
            (
                SelectionFailure::Ambiguous([].into()),
                Some(DiagnosticKind::CheckingAmbiguousCandidate),
            ),
            (
                SelectionFailure::Inaccessible {
                    candidates: [].into(),
                    reason: SelectionInaccessibility::NotVisibleFromRequestingContext,
                },
                None,
            ),
            (
                SelectionFailure::Incompatible([].into()),
                Some(DiagnosticKind::CheckingIncompatibleCandidate),
            ),
            (SelectionFailure::Recovered, None),
        ];

        for (failure, expected) in cases {
            assert_eq!(failure_diagnostic_kind(&failure), expected);
        }
    }
}
