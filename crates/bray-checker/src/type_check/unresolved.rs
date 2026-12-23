use std::collections::BTreeSet;

use bray_bound_tree::{BoundCallExpression, BoundExpression, BoundExpressionId, ExpressionTypeResult};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNameKind, DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};

use crate::diagnostic::{expression_category, expression_snippet, expression_span};
use crate::type_representation::is_unsized;
use crate::{CheckerRequestContext, CheckerUnitView};

/// Reports each expression whose type nothing decides. The declarations of the variables that `untyped_names` name have an
/// error already.
pub(super) fn add_unresolved_diagnostics<C>(
    request: CheckerUnitView<'_, C>,
    unresolved: &[BoundExpressionId],
    results: &[(BoundExpressionId, ExpressionTypeResult)],
    deferred: &BTreeSet<BoundExpressionId>,
    untyped_names: &BTreeSet<BoundExpressionId>,
    diagnostics: &mut Vec<Diagnostic>,
) where
    C: CheckerRequestContext + ?Sized,
{
    add_misused_name_diagnostics(request, results, diagnostics);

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

            !deferred.contains(expression) && !names_no_value(bound)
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

    // Storage planning reports each argument without a fixed size, which leaves its call without a type.
    let is_unsized_argument = |expression| {
        results
            .iter()
            .any(|(result, ty)| *result == expression && is_unsized(request.semantic_values(), ty.ty()))
    };

    has_reported_error.extend(untyped_names);

    // A part with an error leaves the whole without a type, and so on outwards.
    let without_type = unresolved.iter().copied().collect::<BTreeSet<_>>();
    let mut wholes = BTreeSet::new();

    for cause in has_reported_error.iter().chain(&reportable) {
        let mut part = *cause;

        while let Some(whole) = request.view().expression_parent(part)
            && without_type.contains(&whole)
            && wholes.insert(whole)
        {
            part = whole;
        }
    }

    // An argument without a type leaves the call and its callee without one too.
    let is_explained = |expression| {
        wholes.contains(&expression)
            || call_of(request, expression).is_some_and(|call| {
                call.arguments().iter().map(|argument| argument.expression()).any(|argument| {
                    has_reported_error.contains(&argument)
                        || is_unsized_argument(argument)
                        || wholes.contains(&argument)
                        || reportable.contains(&argument)
                        || is_unknown_variant(argument)
                        || has_reported_part(request, argument, diagnostics.iter())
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
            Diagnostic::new(DiagnosticKind::CheckingCannotInferExpressionType, SeverityKind::Error)
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnconstrainedExpression, span))
                .with_arg(DiagnosticArg::expression_category(category))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::TypeInferenceNeedsConstraint)),
        );
    }
}

/// Reports each name of a type, a trait or a module that stands where a value belongs.
fn add_misused_name_diagnostics<C>(
    request: CheckerUnitView<'_, C>,
    results: &[(BoundExpressionId, ExpressionTypeResult)],
    diagnostics: &mut Vec<Diagnostic>,
) where
    C: CheckerRequestContext + ?Sized,
{
    for &(expression, _) in results {
        let Some(bound) = request.view().expression(expression) else {
            continue;
        };

        if !names_no_value(bound) || is_qualifier(request, expression) {
            continue;
        }

        let span = expression_span(request, expression);

        diagnostics.push(
            Diagnostic::new(DiagnosticKind::BindingWrongNameKind, SeverityKind::Error)
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::NameReference, span))
                .with_arg(DiagnosticArg::spelling(
                    DiagnosticArgName::ReferencedName,
                    expression_snippet(request, expression),
                ))
                .with_arg(DiagnosticArg::expected_name_kind(DiagnosticNameKind::Value)),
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

/// Whether an expression names a type, a trait or a module instead of a value.
fn names_no_value(expression: &BoundExpression) -> bool {
    matches!(expression, BoundExpression::Name(name) if name.target().is_compile_time_qualifier())
}

/// Whether a member access, a call or a construction uses what an expression names without its value.
fn is_qualifier<C>(request: CheckerUnitView<'_, C>, expression: BoundExpressionId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let parent = request
        .view()
        .expression_parent(expression)
        .and_then(|parent| request.view().expression(parent));

    match parent {
        Some(BoundExpression::MemberAccess(member)) => member.receiver() == expression,
        Some(BoundExpression::TraitQualifiedMember(member)) => member.receiver() == expression,
        Some(BoundExpression::Call(call)) => call.callee() == expression,
        Some(BoundExpression::StructConstruction(construction)) => construction.head() == Some(expression),
        _ => false,
    }
}
