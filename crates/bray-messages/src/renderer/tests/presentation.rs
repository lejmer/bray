use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticArgValue, DiagnosticBag, DiagnosticKind, DiagnosticLabel,
    DiagnosticLabelKind, DiagnosticLabelStyle, SeverityKind,
};
use bray_source::{SourceId, SourceSpan, TextRange, TextSize};

use crate::renderer::DiagnosticRenderer;
use crate::{RenderedDiagnostic, RenderedDiagnosticNoteKind};

#[test]
fn renderer_renders_labels_with_spans_styles_and_typed_args() {
    let span = SourceSpan::from_text(SourceId::new(1), TextRange::new(TextSize::new(3), TextSize::new(4)));

    let label = DiagnosticLabel::primary(DiagnosticLabelKind::InvalidCharacter, span).with_arg(DiagnosticArg::new(
        DiagnosticArgName::Character,
        DiagnosticArgValue::Character('\u{7f}'),
    ));

    let diagnostic = Diagnostic::new(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Error)
        .with_arg(DiagnosticArg::new(
            DiagnosticArgName::Character,
            DiagnosticArgValue::Character('\u{7f}'),
        ))
        .with_label(label);

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert_eq!(rendered.message(), "invalid character U+007F");

    let [label] = rendered.labels() else {
        panic!("expected one rendered label: {rendered:?}");
    };

    assert_eq!(label.kind(), DiagnosticLabelKind::InvalidCharacter);
    assert_eq!(label.style(), DiagnosticLabelStyle::Primary);
    assert_eq!(label.span(), span);
    assert_eq!(label.message(), "invalid character U+007F");
}

#[test]
fn renderer_keeps_diagnostic_bag_order() {
    let first = Diagnostic::new(DiagnosticKind::RequestMissingSourceInput, SeverityKind::Error)
        .with_arg(DiagnosticArg::source_count(0));

    let second = Diagnostic::new(DiagnosticKind::RequestInvalidWorkerBudget, SeverityKind::Error).with_arg(
        DiagnosticArg::new(DiagnosticArgName::WorkerCount, DiagnosticArgValue::WorkerCount(0)),
    );

    let bag = DiagnosticBag::from(vec![first, second]);
    let rendered = DiagnosticRenderer::english().render_bag(&bag);

    let kinds = rendered.iter().map(RenderedDiagnostic::kind).collect::<Vec<_>>();

    assert_eq!(
        kinds,
        [
            DiagnosticKind::RequestMissingSourceInput,
            DiagnosticKind::RequestInvalidWorkerBudget
        ]
    );
}

#[test]
fn renderer_formats_terminal_output_headings() {
    let renderer = DiagnosticRenderer::english();

    assert_eq!(renderer.render_severity(SeverityKind::Error), "error");

    assert_eq!(renderer.render_note_heading(RenderedDiagnosticNoteKind::Note), "note");

    assert_eq!(renderer.render_note_heading(RenderedDiagnosticNoteKind::Help), "help");
}
