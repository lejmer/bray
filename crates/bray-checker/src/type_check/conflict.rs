use std::collections::BTreeSet;

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, SelectedOperation, SemanticSelection, SemanticSelectionEntry,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{AnySymbolId, TypeData};

use crate::diagnostic::{block_span, diagnostic_id, expression_span};
use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

use super::check::diagnostic_type;
use super::inference::{SourcedType, TypeConflicts, TypeSite};

/// Reports each value that does not have the type that it needs, except where a value belongs to a `deferred`
/// expression.
pub(super) fn conflict_diagnostics<C>(
    request: CheckerUnitView<'_, C>,
    conflicts: TypeConflicts,
    deferred: &BTreeSet<BoundExpressionId>,
    selections: &[SemanticSelectionEntry],
) -> Result<Vec<Diagnostic>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let is_deferred = |value: SourcedType| match value.site {
        TypeSite::Expression(expression) => deferred.contains(&expression),
        TypeSite::BlockEnd(_) => false,
    };

    let mut diagnostics = Vec::new();

    for conflict in conflicts.places {
        if is_deferred(conflict.value) {
            continue;
        }

        let span = site_span(request, conflict.value.site);

        let diagnostic = Diagnostic::new(
            diagnostic_id(diagnostics.len()),
            DiagnosticKind::CheckingIncompatibleExpressionType,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::IncompatibleExpressionType, span))
        .with_arg(DiagnosticArg::expected_type(diagnostic_type(request, conflict.expected)?))
        .with_arg(DiagnosticArg::actual_type(diagnostic_type(request, conflict.value.ty)?));

        let diagnostic = explain_block_end(diagnostic, [conflict.value]);

        let lacks_only_presence = matches!(
            request.semantic_values().type_data(conflict.value.ty),
            TypeData::Nullable(present) if *present == conflict.expected
        );

        diagnostics.push(match conflict.value.site {
            TypeSite::Expression(expression)
                if lacks_only_presence && calls_trait_member(request, expression, selections) =>
            {
                diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::RequirePresentTraitResult))
            }
            _ => diagnostic,
        });
    }

    for conflict in conflicts.values {
        if is_deferred(conflict.first) || is_deferred(conflict.second) {
            continue;
        }

        let mut values = [conflict.first, conflict.second].map(|value| (site_span(request, value.site), value));

        values.sort_by_key(|(span, _)| span.range().start());

        let [(first_span, first), (span, different)] = values;

        let diagnostic = Diagnostic::new(
            diagnostic_id(diagnostics.len()),
            DiagnosticKind::CheckingDifferentValueTypes,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::DifferentValueType, span))
        .with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::FirstValue,
            first_span,
        ))
        .with_arg(DiagnosticArg::first_value_type(diagnostic_type(request, first.ty)?))
        .with_arg(DiagnosticArg::actual_type(diagnostic_type(request, different.ty)?));

        diagnostics.push(explain_block_end(diagnostic, [first, different]));
    }

    Ok(diagnostics)
}

/// Whether an expression calls a member through the trait that declares it.
fn calls_trait_member<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
    selections: &[SemanticSelectionEntry],
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(BoundExpression::Call(call)) = request.view().expression(expression) else {
        return false;
    };

    selections.iter().any(|entry| {
        entry.expression() == call.callee()
            && matches!(
                entry.selection(),
                SemanticSelection::Operation(SelectedOperation::Member(target))
                    if matches!(target.member(), AnySymbolId::TraitCallableMember(_))
            )
    })
}

/// Says why the value is `unit` when no expression gives it.
fn explain_block_end(diagnostic: Diagnostic, values: impl IntoIterator<Item = SourcedType>) -> Diagnostic {
    let has_block_end = values.into_iter().any(|value| matches!(value.site, TypeSite::BlockEnd(_)));

    match has_block_end {
        true => diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::BlockEndGivesUnit)),
        false => diagnostic,
    }
}

fn site_span<C>(request: CheckerUnitView<'_, C>, site: TypeSite) -> SourceSpan
where
    C: CheckerRequestContext + ?Sized,
{
    match site {
        TypeSite::BlockEnd(block) => block_span(request, block),
        TypeSite::Expression(expression) => expression_span(request, expression),
    }
}
