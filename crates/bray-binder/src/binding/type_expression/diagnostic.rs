use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, SeverityKind,
};
use bray_source::{SourceSnapshot, SourceSpan, TextRange};
use bray_syntax::{SourceSyntaxNode, TypeExpressionSyntax};

/// Reports the exact required and supplied argument counts at a source generic application.
///
/// `reference` locates the generic application in `source`.
pub fn generic_argument_count_diagnostic(
    source: &SourceSnapshot,
    reference: TextRange,
    expected: usize,
    actual: usize,
) -> Result<Diagnostic, bray_symbols::GenericSubstitutionShapeError> {
    let count = |value| u64::try_from(value).map_err(|_| bray_symbols::GenericSubstitutionShapeError::OrdinalOverflow);

    Ok(
        generic_diagnostic(source, reference, DiagnosticKind::BindingGenericArgumentCountMismatch)
            .with_arg(DiagnosticArg::expected_count(count(expected)?))
            .with_arg(DiagnosticArg::actual_count(count(actual)?))
            .with_note(bray_diagnostics::DiagnosticNote::new(
                bray_diagnostics::DiagnosticNoteKind::GenericArgumentCountMustMatch,
            )),
    )
}

pub(super) fn callable_abi_diagnostic(syntax: &impl SourceSyntaxNode, kind: DiagnosticKind) -> Diagnostic {
    let span = SourceSpan::new(syntax.source().source_id(), syntax.range());

    Diagnostic::new(DiagnosticId::new(span.range().start().bytes()), kind, SeverityKind::Error)
        .with_primary_span(span)
        .with_arg(DiagnosticArg::token_text(bray_diagnostics::DiagnosticSnippet::from_source(
            syntax.source(),
            syntax.range(),
        )))
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::CallableAbiDirective, span))
}

/// Reports `Self` where no enclosing type, trait or implementation supplies it.
pub(super) fn self_outside_type_diagnostic(syntax: &impl SourceSyntaxNode) -> Diagnostic {
    let span = SourceSpan::new(syntax.source().source_id(), syntax.range());

    span_diagnostic(span, DiagnosticKind::BindingSelfOutsideType)
        .with_arg(DiagnosticArg::token_text(bray_diagnostics::DiagnosticSnippet::from_source(
            syntax.source(),
            syntax.range(),
        )))
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::NameReference, span))
        .with_note(bray_diagnostics::DiagnosticNote::new(
            bray_diagnostics::DiagnosticNoteKind::SelfRequiresEnclosingType,
        ))
}

/// Reports a type definition that names itself in `reference`.
pub fn cyclic_type_definition_diagnostic(source: &SourceSnapshot, reference: TextRange) -> Diagnostic {
    let span = SourceSpan::new(source.source_id(), reference);

    span_diagnostic(span, DiagnosticKind::BindingCyclicTypeDefinition)
        .with_arg(DiagnosticArg::spelling(
            bray_diagnostics::DiagnosticArgName::ReferencedName,
            bray_diagnostics::DiagnosticSnippet::from_source(source, reference),
        ))
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::NameReference, span))
}

pub(super) fn source_diagnostic(syntax: &impl SourceSyntaxNode, kind: DiagnosticKind) -> Diagnostic {
    span_diagnostic(SourceSpan::new(syntax.source().source_id(), syntax.range()), kind)
}

fn span_diagnostic(span: SourceSpan, kind: DiagnosticKind) -> Diagnostic {
    Diagnostic::new(DiagnosticId::new(span.range().start().bytes()), kind, SeverityKind::Error).with_primary_span(span)
}

/// Reports a type, such as `[u8; 4]`, that stands where a generic parameter takes a constant.
pub(in crate::binding) fn constant_argument_diagnostic(syntax: &TypeExpressionSyntax) -> Diagnostic {
    generic_diagnostic(
        syntax.source(),
        syntax.range(),
        DiagnosticKind::BindingGenericArgumentMustBeConstant,
    )
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::GenericArgumentRequiresConstant))
}

pub(super) fn generic_diagnostic(source: &SourceSnapshot, reference: TextRange, kind: DiagnosticKind) -> Diagnostic {
    let span = SourceSpan::new(source.source_id(), reference);

    span_diagnostic(span, kind)
        .with_arg(DiagnosticArg::token_text(bray_diagnostics::DiagnosticSnippet::from_source(
            source, reference,
        )))
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::GenericApplication, span))
}
