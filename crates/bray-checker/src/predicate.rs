//! The structure of predicate expressions.

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundStructuredExpressionKind, BoundWalkControl, BoundWalkEvent,
    walk_bound_unit_view,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, SeverityKind,
};
use bray_syntax::SyntaxKind;

use crate::diagnostic::{diagnostic_id, expression_span};
use crate::{CheckerRequestContext, CheckerUnitView};

/// Returns the errors for the blocks and the matches in a predicate expression. Only a generator may have them.
pub fn predicate_block_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
) -> DiagnosticBag {
    let mut diagnostics = DiagnosticBag::new();
    let unit = request.unit();

    let _outcome = walk_bound_unit_view(unit.view(), unit.root(), |event| {
        let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(id)) = event else {
            return BoundWalkControl::Continue;
        };

        let kind = match unit.view().expression(id).expect("a walked expression belongs to its unit") {
            BoundExpression::Generator(_) => return BoundWalkControl::SkipChildren,
            BoundExpression::Structured(expression)
                if matches!(
                    expression.kind(),
                    BoundStructuredExpressionKind::ArrayGenerator | BoundStructuredExpressionKind::GeneralGenerator
                ) =>
            {
                return BoundWalkControl::SkipChildren;
            }
            BoundExpression::Block(_) => SyntaxKind::BlockExpression,
            BoundExpression::Match(_) => SyntaxKind::MatchExpression,
            _ => return BoundWalkControl::Continue,
        };

        let span = expression_span(request, id);

        diagnostics.add(
            Diagnostic::new(
                diagnostic_id(diagnostics.len()),
                DiagnosticKind::CheckingPredicateBlockNotAllowed,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_arg(DiagnosticArg::actual_syntax_kind(kind))
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ForbiddenPredicateBlock, span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::PredicateControlFlowRequiresConstHelper)),
        );

        // One report says enough about everything inside.
        BoundWalkControl::SkipChildren
    });

    diagnostics
}
