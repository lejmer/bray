use bray_bound_tree::CheckedSemanticSelections;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};

use super::diagnostic::{borrowed_place, invocation};
use super::known::UnprovenIsolation;
use crate::diagnostic::expression_snippet;
use crate::{CheckerRequestContext, CheckerUnitView};

/// Creates the errors for the `isolated(...)` postconditions, given by their sources, that the body of their declaration
/// doesn't establish.
pub fn unproven_isolation_promise_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    promises: &[SyntaxAnchor],
) -> DiagnosticBag {
    let mut diagnostics = DiagnosticBag::new();

    for promise in promises {
        let source = request.source_syntax(*promise);
        let span = source.span();

        diagnostics.add(
            Diagnostic::new(
                DiagnosticId::from_index(diagnostics.len()),
                DiagnosticKind::CheckingIsolationPromiseNotProven,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnestablishedCondition, span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::RequireStatedIsolation))
            .with_arg(DiagnosticArg::spelling(DiagnosticArgName::ReferencedName, source.snippet())),
        );
    }

    diagnostics
}

/// Creates the errors for the `isolated(...)` conditions of calls that a body doesn't establish.
pub fn unproven_isolation_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selections: &CheckedSemanticSelections,
    unproven: &[UnprovenIsolation],
) -> DiagnosticBag {
    let mut diagnostics = DiagnosticBag::new();

    for UnprovenIsolation { source, callable, storage } in unproven {
        let source = source.expect("a call that needs a proof is in a body that has source");
        let span = request.source(source).span();

        // A default argument has no expression, so the call stands for it.
        let argument = invocation(request, selections, source)
            .and_then(|(_, selection)| {
                let mut inputs = selection
                    .inputs()
                    .map(|input| (selection.input_ordinal(input), input.expression()))
                    .collect::<Vec<_>>();

                inputs.sort_unstable_by_key(|(ordinal, _)| *ordinal);

                inputs.get(usize::try_from(*storage).expect("a position fits"))?.1
            })
            .map_or_else(
                || request.source(source).snippet(),
                |expression| expression_snippet(request, borrowed_place(request, expression)),
            );

        let mut diagnostic = Diagnostic::new(DiagnosticKind::CheckingIsolationNotProven, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnestablishedCondition, span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::PassIsolatedStorage))
            .with_arg(DiagnosticArg::spelling(DiagnosticArgName::ReferencedName, argument));

        let origin =
            callable.and_then(|callable| request.symbols().declaration_syntax_anchor(callable.definition().symbol()));

        if let Some(anchor) = origin {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::RequirementOrigin,
                request.source_syntax(anchor).span(),
            ));
        }

        diagnostics.add(diagnostic);
    }

    diagnostics
}
