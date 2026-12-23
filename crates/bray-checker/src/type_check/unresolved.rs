use std::collections::BTreeSet;

use bray_bound_tree::{BoundCallExpression, BoundExpression, BoundExpressionId, ExpressionTypeResult};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, SeverityKind,
};

use crate::diagnostic::{diagnostic_id, expression_category, expression_span};
use crate::{CheckerRequestContext, CheckerUnitView};

/// Reports each expression whose type nothing decides.
pub(super) fn add_unresolved_diagnostics<C>(
    request: CheckerUnitView<'_, C>,
    unresolved: &[BoundExpressionId],
    results: &[(BoundExpressionId, ExpressionTypeResult)],
    deferred: &BTreeSet<BoundExpressionId>,
    diagnostics: &mut Vec<Diagnostic>,
) where
    C: CheckerRequestContext + ?Sized,
{
    // A name that could be a variant is reported when no type is found that has the variant.
    let is_unknown_variant = |expression| {
        unresolved.contains(&expression)
            && matches!(
                request.view().expression(expression),
                Some(BoundExpression::UnqualifiedVariant(_))
            )
    };

    let reportable = unresolved
        .iter()
        .copied()
        .filter(|expression| {
            let Some(bound) = request.view().expression(*expression) else {
                panic!("expression {expression:?} must have a committed node and inference input");
            };

            !deferred.contains(expression) && !is_compile_time_path_expression(bound)
        })
        .collect::<BTreeSet<_>>();

    if reportable.is_empty() {
        return;
    }

    let mut has_reported_error = results
        .iter()
        .filter(|(_, result)| result.is_recovered())
        .map(|(expression, _)| *expression)
        .collect::<BTreeSet<_>>();

    for expression in unresolved {
        has_reported_error.remove(expression);
    }

    // A part without a type leaves the whole without one too.
    let wholes = reportable
        .iter()
        .filter_map(|expression| request.view().expression_parent(*expression))
        .collect::<BTreeSet<_>>();

    // An argument without a type leaves the call and its callee without one too, and so does a callee with an error.
    let is_explained = |expression| {
        wholes.contains(&expression)
            || call_of(request, expression).is_some_and(|call| {
                has_reported_error.contains(&call.callee())
                    || call.arguments().iter().any(|argument| {
                        reportable.contains(&argument.expression())
                            || is_unknown_variant(argument.expression())
                            || has_reported_part(request, argument.expression(), diagnostics.iter())
                    })
            })
    };

    let reported = reportable
        .iter()
        .copied()
        .filter(|expression| !is_explained(*expression))
        .collect::<Vec<_>>();

    for expression in reported {
        let span = expression_span(request, expression);

        let category = request
            .view()
            .expression(expression)
            .map(expression_category)
            .expect("an unresolved expression has a committed node");

        diagnostics.push(
            Diagnostic::new(
                diagnostic_id(diagnostics.len()),
                DiagnosticKind::CheckingCannotInferExpressionType,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnconstrainedExpression, span))
            .with_arg(DiagnosticArg::expression_category(category))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::TypeInferenceNeedsConstraint)),
        );
    }
}

/// Whether an error about a part of the expression is reported: one of the given errors, or one from name binding.
pub(crate) fn has_reported_part<'diagnostics, C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
    errors: impl IntoIterator<Item = &'diagnostics Diagnostic>,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let whole = expression_span(request, expression);

    let is_part = |span: bray_source::SourceSpan| {
        span.source_id() == whole.source_id() && whole.range().contains_range(span.range())
    };

    errors.into_iter().filter_map(Diagnostic::primary_span).any(is_part)
        || request
            .unit()
            .tree()
            .expressions()
            .filter(|(_, bound)| bound.is_recovered())
            .any(|(error, _)| is_part(expression_span(request, error)))
}

/// Returns the call that an expression is or that it is the callee of.
fn call_of<'unit, C>(
    request: CheckerUnitView<'unit, C>,
    expression: BoundExpressionId,
) -> Option<&'unit BoundCallExpression>
where
    C: CheckerRequestContext + ?Sized,
{
    if let Some(BoundExpression::Call(call)) = request.view().expression(expression) {
        return Some(call);
    }

    let parent = request.view().expression_parent(expression)?;

    match request.view().expression(parent) {
        Some(BoundExpression::Call(call)) if call.callee() == expression => Some(call),
        _ => None,
    }
}

fn is_compile_time_path_expression(expression: &BoundExpression) -> bool {
    let BoundExpression::Name(name) = expression else {
        return false;
    };

    name.target().is_compile_time_qualifier()
}
