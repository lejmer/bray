use bray_bound_tree::{
    AnyBoundNodeId, BoundBlockItem, BoundExpression, BoundExpressionId, BoundLiteralKind,
    BoundStructuredExpressionKind, BoundWalkControl, BoundWalkEvent, BoundWalkOutcome, CheckedExpressionTypes,
    walk_bound_unit_view,
};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticType, SeverityKind,
};
use bray_symbols::{ConstantTermData, ConstantTermId, IntegerConstant, TargetSizedIntegerType, TypeData, TypeId};

use crate::constant::{integer_to_usize, normalize_integer_literal};
use crate::diagnostic::{diagnostic_id, expression_span};
use crate::representation::{representation_type, type_representation};
use crate::{CheckerOutcome, CheckerQueryError, CheckerRequestContext, CheckerUnitView};

use super::diagnostic_type;

pub(super) fn check_repeated_array_copyability<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
    ty: TypeId,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let data = request.semantic_values().type_data(ty);

    let TypeData::Array { element, .. } = data else {
        // A non-returning operand leaves no array value to initialize.
        return Ok(());
    };

    let result = match crate::storage::type_is_copyable(request, *element) {
        CheckerOutcome::Complete(result) => result,
        CheckerOutcome::Cancelled => return Err(CheckerQueryError::Cancelled),
        CheckerOutcome::UpstreamFailure(error) => return Err(CheckerQueryError::Upstream(error)),
    };

    let (copyable, owned) = result.into_parts();

    diagnostics.extend(owned);

    if copyable {
        return Ok(());
    }

    let span = expression_span(request, expression);
    let actual = diagnostic_type(request, *element)?;

    diagnostics.push(
        Diagnostic::new(
            diagnostic_id(diagnostics.len()),
            DiagnosticKind::CheckingRepeatedArrayElementNotCopyable,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::RepeatedArrayElement, span))
        .with_arg(DiagnosticArg::actual_type(actual))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::ConstructArrayElementsIndividually)),
    );

    Ok(())
}

pub(super) fn array_length<C>(request: CheckerUnitView<'_, C>, length: usize) -> ConstantTermId
where
    C: CheckerRequestContext + ?Sized,
{
    let length = u64::try_from(length)
        .unwrap_or_else(|error| panic!("array_length must satisfy its checked construction contract: {error:?}"));

    request
        .semantic_values()
        .intern_constant_term(ConstantTermData::IntegerLiteral {
            ty: TargetSizedIntegerType::Usize,
            value: IntegerConstant::from_u64(length),
        })
        .unwrap_or_else(|error| panic!("array_length must satisfy its checked construction contract: {error:?}"))
}

/// Collects the initializers of the variables that are declared as `bytes` without a length.
pub(crate) fn inferred_byte_arrays<C>(request: CheckerUnitView<'_, C>) -> Vec<BoundExpressionId>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut initializers = Vec::new();

    let outcome = walk_bound_unit_view(request.view(), request.outermost_node(), |event| {
        if request.is_cancelled() {
            return BoundWalkControl::Stop;
        }

        if let BoundWalkEvent::Enter(AnyBoundNodeId::Block(id)) = event {
            let block = request.view().block(id).expect("a visited block is committed");

            initializers.extend(block.items().iter().filter_map(|item| match item {
                BoundBlockItem::LocalBinding(binding) if binding.infers_byte_extent() => Some(binding.initializer()),
                _ => None,
            }));
        }

        BoundWalkControl::Continue
    });

    assert!(
        request.is_cancelled() || outcome == BoundWalkOutcome::Completed,
        "the walk over the blocks of a committed unit must complete: {outcome:?}"
    );

    initializers
}

/// Returns the type of a `bytes` variable whose length comes from its initializer.
pub(crate) fn inferred_byte_array_type<C>(
    request: CheckerUnitView<'_, C>,
    initializer: BoundExpressionId,
) -> Option<TypeId>
where
    C: CheckerRequestContext + ?Sized,
{
    let length = inferred_byte_array_length(request, initializer)?;

    let element = representation_type(request, RepresentationRole::ScalarU8);
    let length = array_length(request, length);

    let ty = request
        .semantic_values()
        .intern_type(TypeData::Array { element, length }).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in inferred_byte_array_type: {error:?}"));

    Some(ty)
}

fn inferred_byte_array_length<C>(request: CheckerUnitView<'_, C>, expression: BoundExpressionId) -> Option<usize>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(BoundExpression::Structured(array)) = request.view().expression(expression) else {
        return None;
    };

    match array.kind() {
        BoundStructuredExpressionKind::Array => Some(array.operands().len()),
        BoundStructuredExpressionKind::RepeatedArray => {
            let count = array.operands().get(1).copied()?;

            let Some(BoundExpression::Literal(literal)) = request.view().expression(count) else {
                return None;
            };

            if literal.kind() != BoundLiteralKind::Integer || literal.is_recovered() {
                return None;
            }

            let source = request.source(literal.origin().source_anchor());

            let spelling = source
                .text_for_range(literal.spelling_range())
                .unwrap_or_else(|| panic!("array count literal {:?} has an invalid source range", count));

            normalize_integer_literal(spelling).ok().as_ref().and_then(integer_to_usize)
        }
        _ => None,
    }
}

/// Reports the `bytes` variables whose initializer is no array of bytes. A check of a part of a unit has no types for
/// the initializers outside it.
pub(super) fn append_inferred_bytes_diagnostics<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    initializers: &[BoundExpressionId],
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    for &initializer in initializers {
        let Some(result) = types.expression(initializer) else {
            continue;
        };

        if result.is_recovered() {
            continue;
        }

        let data = request.semantic_values().type_data(result.ty());

        if let TypeData::Array { element, .. } = data
            && type_representation(request, *element) == Some(RepresentationRole::ScalarU8)
        {
            continue;
        }

        let expected = DiagnosticType::FlexibleArray(Box::new(DiagnosticType::U8));
        let actual = diagnostic_type(request, result.ty())?;

        let span = expression_span(request, initializer);

        diagnostics.push(
            Diagnostic::new(
                diagnostic_id(diagnostics.len()),
                DiagnosticKind::CheckingIncompatibleExpressionType,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::IncompatibleExpressionType, span))
            .with_arg(DiagnosticArg::expected_type(expected))
            .with_arg(DiagnosticArg::actual_type(actual)),
        );
    }

    Ok(())
}
