use bray_diagnostics::{
    Diagnostic, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind,
    SeverityKind,
};
use bray_source::{SourceId, SourceSpan, TextRange, TextSize};

use crate::renderer::DiagnosticRenderer;
use crate::{RenderedDiagnostic, RenderedDiagnosticLabel};

#[test]
#[should_panic(expected = "SourceTextTooLarge diagnostic primary message lacks its template argument SourceInput")]
fn renderer_rejects_a_diagnostic_without_its_template_arguments() {
    let diagnostic = Diagnostic::new(DiagnosticId::new(0), DiagnosticKind::SourceTextTooLarge, SeverityKind::Error);

    DiagnosticRenderer::english().render(&diagnostic);
}

#[test]
#[should_panic(expected = "SourceTextTooLarge diagnostic label InvalidCharacter lacks its template argument Character")]
fn renderer_names_the_label_that_lacks_a_template_argument() {
    let span = SourceSpan::new(SourceId::new(0), TextRange::empty(TextSize::ZERO));

    let diagnostic = Diagnostic::new(DiagnosticId::new(0), DiagnosticKind::SourceTextTooLarge, SeverityKind::Error)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidCharacter, span));

    DiagnosticRenderer::english().render(&diagnostic);
}

#[test]
#[should_panic(
    expected = "SourceTextTooLarge diagnostic note LinkPlanContext lacks its template argument ActualProductIdentity"
)]
fn renderer_names_the_note_that_lacks_a_template_argument() {
    let diagnostic = Diagnostic::new(DiagnosticId::new(0), DiagnosticKind::SourceTextTooLarge, SeverityKind::Error)
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::LinkPlanContext));

    DiagnosticRenderer::english().render(&diagnostic);
}

#[test]
fn rendered_values_are_send_and_sync() {
    assert_send_sync::<DiagnosticRenderer>();
    assert_send_sync::<RenderedDiagnostic>();
    assert_send_sync::<RenderedDiagnosticLabel>();
}

fn assert_send_sync<T: Send + Sync>() {}
