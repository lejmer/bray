use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticSnippet, DiagnosticSourceEdit, DiagnosticSuggestion,
    DiagnosticSuggestionApplicability, DiagnosticSuggestionKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_syntax::{ExpressionSyntax, SourceSyntaxNode, SyntaxToken};

/// Warns when a unary operator applies to a binary operation behind a keyword, as in `!trusted a() || b()`. The keyword
/// covers the whole operation, although the code reads as if the unary operator applied to the left side only.
pub(super) fn covered_operation_warning(unary: &ExpressionSyntax, operand: &ExpressionSyntax) -> Option<Diagnostic> {
    let mut operation = covered_expression(operand)?;

    while let Some(inner) = covered_expression(&operation) {
        operation = inner;
    }

    let (mut left, mut operator) = binary_operation(&operation)?;

    while let Some((inner, first)) = binary_operation(&left) {
        (left, operator) = (inner, first);
    }

    let source = unary.source();
    let span = source.span(operator.range());
    let unary_operator = unary.operator_token()?;

    let around = |kind, start: SourceSpan, end: SourceSpan| {
        DiagnosticSuggestion::try_edits(
            kind,
            DiagnosticSuggestionApplicability::MaybeApplicable,
            [
                DiagnosticSourceEdit::new(start.at_start(), "("),
                DiagnosticSourceEdit::new(end.at_end(), ")"),
            ],
        )
        .expect("an expression has a start before its end")
    };

    let whole = source.span(operation.range());

    let limited = around(
        DiagnosticSuggestionKind::LimitUnaryOperator,
        source.span(operand.range()),
        source.span(left.range()),
    );

    Some(
        Diagnostic::new(DiagnosticKind::BindingUnaryOperatorCoversOperation, SeverityKind::Warning)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::CoveredOperator, span))
            .with_arg(DiagnosticArg::token_text(DiagnosticSnippet::from_source(
                source,
                unary_operator.range(),
            )))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::KeywordCoversWholeExpression))
            .with_suggestion(limited)
            .with_suggestion(around(DiagnosticSuggestionKind::GroupCoveredOperation, whole, whole)),
    )
}

/// Returns the expression that a `trusted`, `try`, `await` or `catch` covers.
fn covered_expression(expression: &ExpressionSyntax) -> Option<ExpressionSyntax> {
    let primary = expression.primary_expression()?;

    let trusted = primary.trust_boundary_expressions().map(|covering| covering.expression());
    let tried = primary.result_propagation_expressions().map(|covering| covering.expression());
    let awaited = primary.await_expressions().map(|covering| covering.expression());
    let caught = primary.catch_expressions().map(|covering| covering.expression());

    trusted.chain(tried).chain(awaited).chain(caught).next()
}

/// Returns the left side and the operator of a binary operation.
fn binary_operation(expression: &ExpressionSyntax) -> Option<(ExpressionSyntax, SyntaxToken)> {
    let operator = expression.operator_token()?;
    let left = expression.expressions().next()?;

    (left.range().start() < operator.range().start()).then_some((left, operator))
}
