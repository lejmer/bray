use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArrayGeneratorCardinalityProblem, DiagnosticArrayLength, DiagnosticId,
    DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, DiagnosticType,
    SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{ConstantTermId, TypeData, TypeId};

use crate::body::SourceElements;
use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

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

/// Describes an array generator over a source that isn't known to have as many elements as the array, and what to do
/// about it.
pub(crate) fn source_problem<C>(
    request: CheckerUnitView<'_, C>,
    source: TypeId,
    array: TypeId,
    elements: SourceElements,
) -> Result<(DiagnosticArrayGeneratorCardinalityProblem, DiagnosticNoteKind), CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let (element, required) = generated_array(request, array)?;

    Ok(match elements {
        SourceElements::Uncounted => (
            DiagnosticArrayGeneratorCardinalityProblem::SourceCountUnavailable {
                source: diagnostic_type(request, source)?,
                element,
                required,
            },
            DiagnosticNoteKind::ArrayGeneratorNeedsCountedSource,
        ),
        SourceElements::Unproven => (
            DiagnosticArrayGeneratorCardinalityProblem::SourceLengthNotProven { element, required },
            DiagnosticNoteKind::ArrayGeneratorSourceMustMatchLength,
        ),
        SourceElements::Exact(elements) => (
            DiagnosticArrayGeneratorCardinalityProblem::SourceLengthMismatch {
                element,
                source_length: DiagnosticArrayLength::Exact(elements),
                required,
            },
            DiagnosticNoteKind::ArrayGeneratorSourceMustMatchLength,
        ),
    })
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
