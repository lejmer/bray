use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundStructuredExpressionKind, CheckedExpressionTypes, SelectedIterationSource,
};
use bray_compiler_known::ImplementationHook;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArrayGeneratorCardinalityProblem, DiagnosticArrayLength, DiagnosticId,
    DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, DiagnosticType,
    SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{ConstantTermId, TypeData, TypeId};

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

pub(super) struct UnprovenArrayGenerator {
    pub(super) expression: BoundExpressionId,
    pub(super) problem: DiagnosticArrayGeneratorCardinalityProblem,
    /// What to do about it.
    pub(super) note: DiagnosticNoteKind,
}

/// Creates the error for an array generator that isn't known to fill its array.
pub(crate) fn array_generator_diagnostic(
    id: DiagnosticId,
    span: SourceSpan,
    problem: DiagnosticArrayGeneratorCardinalityProblem,
    note: DiagnosticNoteKind,
) -> Diagnostic {
    Diagnostic::new(
        id,
        DiagnosticKind::CheckingArrayGeneratorCardinalityNotProvable,
        SeverityKind::Error,
    )
    .with_primary_span(span)
    .with_label(DiagnosticLabel::primary(
        DiagnosticLabelKind::UnprovenArrayGeneratorCardinality,
        span,
    ))
    .with_arg(DiagnosticArg::array_generator_cardinality_problem(problem))
    .with_note(DiagnosticNote::new(note))
}

/// Describes an array generator whose iterations don't all yield exactly one element, or that a `break` can end early.
pub(crate) fn iteration_problem<C>(
    request: CheckerUnitView<'_, C>,
    array: TypeId,
    ends_early: bool,
) -> Result<DiagnosticArrayGeneratorCardinalityProblem, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let (element, required) = generated_array(request, array)?;

    Ok(if ends_early {
        DiagnosticArrayGeneratorCardinalityProblem::BreakReachable { element, required }
    } else {
        DiagnosticArrayGeneratorCardinalityProblem::YieldCountNotExact { element, required }
    })
}

/// Describes an array generator over a source that isn't known to have as many elements as the array. `elements` is how
/// many the source has, when that is known.
pub(crate) fn source_length_problem<C>(
    request: CheckerUnitView<'_, C>,
    array: TypeId,
    elements: Option<u64>,
) -> Result<DiagnosticArrayGeneratorCardinalityProblem, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let (element, required) = generated_array(request, array)?;

    Ok(match elements {
        Some(elements) => DiagnosticArrayGeneratorCardinalityProblem::SourceLengthMismatch {
            element,
            source_length: DiagnosticArrayLength::Exact(elements),
            required,
        },
        None => DiagnosticArrayGeneratorCardinalityProblem::SourceLengthNotProven { element, required },
    })
}

/// Finds the array generators whose source has no known number of elements. Whether a source has as many elements as the
/// array, and whether each iteration yields exactly one, is decided on the lowered body.
pub(super) fn unproven_array_generators<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    iteration_sources: &[SelectedIterationSource],
) -> Result<Vec<UnprovenArrayGenerator>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    if iteration_sources.is_empty() {
        return Ok(Vec::new());
    }

    let mut unproven = Vec::new();

    for entry in types.entries() {
        let expression_id = entry.expression();

        let Some(BoundExpression::Structured(expression)) = request.view().expression(expression_id) else {
            continue;
        };

        if expression.kind() != BoundStructuredExpressionKind::ArrayGenerator || expression.is_recovered() {
            continue;
        }

        unproven.extend(array_generator_problem(
            request,
            types,
            iteration_sources,
            expression_id,
            expression,
        )?);
    }

    Ok(unproven)
}

fn array_generator_problem<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    iteration_sources: &[SelectedIterationSource],
    expression_id: BoundExpressionId,
    expression: &bray_bound_tree::BoundStructuredExpression,
) -> Result<Option<UnprovenArrayGenerator>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(result) = types.expression(expression_id).filter(|result| !result.is_recovered()) else {
        return Ok(None);
    };

    let result_data = request.semantic_values().type_data(result.ty());

    let TypeData::Array { element, length: result_length } = result_data else {
        panic!("checked array generator {expression_id:?} must have an array result, got {result_data:?}");
    };

    let Some(iteration_id) = expression.operands().first().copied() else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in array_generator_problem"
        );
    };

    let Some(BoundExpression::Generator(iteration)) = request.view().expression(iteration_id) else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in array_generator_problem"
        );
    };

    let Some(selection) = iteration_sources
        .iter()
        .find(|selection| selection.expression() == iteration_id)
    else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in array_generator_problem"
        );
    };

    // Only the built-in implementations of ranges, arrays and slices can't be replaced by a cursor that gives another
    // number of elements.
    let iterate = request
        .available_compiler_known_symbols()
        .symbol_implementation(selection.iterate().definition().symbol());

    if let Some(
        ImplementationHook::RangeSharedIterate
        | ImplementationHook::RangeMoveIterate
        | ImplementationHook::SequenceIterate
        | ImplementationHook::ArrayMoveIterate,
    ) = iterate
    {
        return Ok(None);
    }

    Ok(Some(UnprovenArrayGenerator {
        expression: iteration.source(),
        problem: DiagnosticArrayGeneratorCardinalityProblem::SourceCountUnavailable {
            source: diagnostic_type(request, selection.source_type())?,
            element: diagnostic_type(request, *element)?,
            required: diagnostic_array_length(request, *result_length),
        },
        note: DiagnosticNoteKind::ArrayGeneratorNeedsCountedSource,
    }))
}

/// Returns the element type and the length of the array that a generator makes.
fn generated_array<C>(
    request: CheckerUnitView<'_, C>,
    array: TypeId,
) -> Result<(DiagnosticType, DiagnosticArrayLength), CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let TypeData::Array { element, length } = request.semantic_values().type_data(array) else {
        panic!("an array generator makes an array, not {array:?}");
    };

    Ok((diagnostic_type(request, *element)?, diagnostic_array_length(request, *length)))
}

fn diagnostic_type<C>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
) -> Result<DiagnosticType, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    crate::diagnostic::diagnostic_type(request.context(), ty)
}

fn diagnostic_array_length<C>(request: CheckerUnitView<'_, C>, term: ConstantTermId) -> DiagnosticArrayLength
where
    C: CheckerRequestContext + ?Sized,
{
    let exact = request.semantic_values().constant_term_integer(term);

    exact
        .and_then(|value| value.to_u64())
        .map_or(DiagnosticArrayLength::Symbolic, DiagnosticArrayLength::Exact)
}
