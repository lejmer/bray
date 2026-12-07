use bray_diagnostics::{Diagnostic, DiagnosticId, DiagnosticKind, SeverityKind};

use crate::renderer::DiagnosticRenderer;
use crate::{RenderedDiagnostic, RenderedDiagnosticLabel};

#[test]
#[should_panic(
    expected = "SourceTextTooLarge diagnostic component \"primary message\" lacks its template argument SourceInput"
)]
fn renderer_rejects_a_diagnostic_without_its_template_arguments() {
    let diagnostic = Diagnostic::new(DiagnosticId::new(0), DiagnosticKind::SourceTextTooLarge, SeverityKind::Error);

    DiagnosticRenderer::english().render(&diagnostic);
}

#[test]
fn rendered_values_are_send_and_sync() {
    assert_send_sync::<DiagnosticRenderer>();
    assert_send_sync::<RenderedDiagnostic>();
    assert_send_sync::<RenderedDiagnosticLabel>();
}

fn assert_send_sync<T: Send + Sync>() {}
