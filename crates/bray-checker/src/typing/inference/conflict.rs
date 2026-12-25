use std::collections::BTreeSet;

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, SelectedOperation, SemanticSelection, SemanticSelectionEntry,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, DiagnosticType, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{AnySymbolId, TypeData, TypeId};

use crate::diagnostic::{block_span, expression_span};
use crate::{
    CheckerQueryError, CheckerRequestContext, CheckerUnitView, callable_contract_conversion_is_valid,
    conversion_hides_end, declaration_path,
};

use super::check::diagnostic_type;
use super::constraints::is_lambda;
use super::context::{SourcedType, TypeSite};
use super::session::FinishedExpressionTypes;

/// A value whose type differs from the type of the place that it goes to.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct PlaceConflict {
    pub(super) value: SourcedType,
    pub(super) expected: TypeId,
}

/// Two values with different types where one type is needed.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ValueConflict {
    pub(super) first: SourcedType,
    pub(super) second: SourcedType,
}

impl ValueConflict {
    pub(super) fn new(left: SourcedType, right: SourcedType) -> Self {
        Self { first: left.min(right), second: left.max(right) }
    }
}

/// The mismatches that a unit reports.
pub(super) struct TypeConflicts {
    pub(super) places: Vec<PlaceConflict>,
    pub(super) values: Vec<ValueConflict>,
}

/// Adds a mismatch for each lambda whose own contract doesn't allow the type that its context gave it.
pub(super) fn add_lambda_conflicts<C>(
    request: CheckerUnitView<'_, C>,
    finished: &mut FinishedExpressionTypes,
) -> Result<(), CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    for (expression, result) in &finished.results {
        // The check of a reference to a function compares the contract of the function.
        let Some(own) = finished
            .own_types
            .get(expression)
            .copied()
            .filter(|_| is_lambda(request, *expression))
        else {
            continue;
        };

        if !result.is_recovered()
            && result.ty() != own
            && !callable_contract_conversion_is_valid(request.context(), own, result.ty())?
        {
            finished.conflicts.places.push(PlaceConflict {
                value: SourcedType { site: (*expression).into(), ty: own },
                expected: result.ty(),
            });
        }
    }

    Ok(())
}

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

        let mut diagnostic = Diagnostic::new(DiagnosticKind::CheckingIncompatibleExpressionType, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::IncompatibleExpressionType, span))
            .with_arg(DiagnosticArg::expected_type(diagnostic_type(request, conflict.expected)?))
            .with_arg(DiagnosticArg::actual_type(diagnostic_type(request, conflict.value.ty)?));

        // The two types can read the same, because a message doesn't show the promises of a callable type.
        if callable_contract_conversion_is_valid(request.context(), conflict.value.ty, conflict.expected)? {
            diagnostic = diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::ConvertCallableContract));
        } else if conversion_hides_end(request.context(), conflict.value.ty, conflict.expected) {
            diagnostic = diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::StateEndInCallableType));
        }

        let implementations = request
            .context()
            .differing_implementations(conflict.value.ty, conflict.expected)?;

        if let Some([value, expected]) = implementations {
            let [value, expected] = [
                declaration_path(request.context(), value.into_any())?,
                declaration_path(request.context(), expected.into_any())?,
            ]
            .map(|path| DiagnosticName::qualified(&path));

            diagnostic = diagnostic.with_note(
                DiagnosticNote::new(DiagnosticNoteKind::UseSameImplementation)
                    .with_arg(DiagnosticArg::referenced_name(value))
                    .with_arg(DiagnosticArg::declaration_name(expected)),
            );
        }

        if lacks_present_trait_result(request, &conflict, selections) {
            diagnostic = diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::RequirePresentTraitResult));
        }

        diagnostics.push(explain_block_end(diagnostic, [conflict.value]));
    }

    for conflict in conflicts.values {
        if is_deferred(conflict.first) || is_deferred(conflict.second) {
            continue;
        }

        let mut values = [conflict.first, conflict.second].map(|value| (site_span(request, value.site), value));

        values.sort_by_key(|(span, _)| span.at_start());

        let [(first_span, first), (span, different)] = values;

        let diagnostic = Diagnostic::new(DiagnosticKind::CheckingDifferentValueTypes, SeverityKind::Error)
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

/// Whether a value would fit if the trait member that gives it, called through the trait, always returned a value.
fn lacks_present_trait_result<C>(
    request: CheckerUnitView<'_, C>,
    conflict: &PlaceConflict,
    selections: &[SemanticSelectionEntry],
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let lacks_only_presence = matches!(
        request.semantic_values().type_data(conflict.value.ty),
        TypeData::Nullable(present) if *present == conflict.expected
    );

    let TypeSite::Expression(mut expression) = conflict.value.site else {
        return false;
    };

    if !lacks_only_presence {
        return false;
    }

    // An `await` gives what the call of an asynchronous member returns.
    while let Some(BoundExpression::Await(awaited)) = request.view().expression(expression) {
        expression = awaited.operand();
    }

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

/// Reports each `none` where the type of its place has no `?`.
pub(super) fn add_absence_diagnostics<C>(
    request: CheckerUnitView<'_, C>,
    absences: &[(BoundExpressionId, TypeId)],
    deferred: &BTreeSet<BoundExpressionId>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    for &(expression, expected) in absences {
        if deferred.contains(&expression) {
            continue;
        }

        let span = expression_span(request, expression);
        let expected = diagnostic_type(request, expected)?;
        let nullable = DiagnosticType::Nullable(Box::new(expected.clone()));

        diagnostics.push(
            Diagnostic::new(DiagnosticKind::CheckingAbsentValueWithoutNullableType, SeverityKind::Error)
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::AbsentValue, span))
                .with_arg(DiagnosticArg::expected_type(expected))
                .with_note(
                    DiagnosticNote::new(DiagnosticNoteKind::NullableTypeRequired)
                        .with_arg(DiagnosticArg::expected_type(nullable)),
                ),
        );
    }

    Ok(())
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
