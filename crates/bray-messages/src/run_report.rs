use bray_diagnostics::{DiagnosticName, DiagnosticType};

use crate::catalog::english;

/// Renderer for the failures that a running program reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunReportMessageRenderer;

impl RunReportMessageRenderer {
    /// Creates an English renderer.
    pub const fn english() -> Self {
        Self
    }

    /// Renders the text before and after the error value in the report of a cleanup failure. `location` is the source
    /// file and the line of the declaration that failed.
    pub fn cleanup_failure(
        self,
        error: &DiagnosticType,
        declaration: &DiagnosticName,
        location: Option<(&str, u32)>,
    ) -> (String, String) {
        english::run_report_cleanup_failure(error, declaration, location)
    }

    /// Renders a value whose content the report can't show.
    pub fn unreadable_value(self, ty: &DiagnosticType) -> String {
        english::run_report_unreadable_value(ty)
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticType;

    use super::RunReportMessageRenderer;
    use crate::test_support::name;

    #[test]
    fn a_cleanup_failure_names_the_type_the_declaration_and_the_location() {
        let render = |location| {
            RunReportMessageRenderer::english().cleanup_failure(&DiagnosticType::I32, &name("finalize"), location)
        };

        assert_eq!(
            render(Some(("app.bray", 5))),
            (
                "cleanup failed: error ".to_owned(),
                " of type i32 from finalize at app.bray:5\n".to_owned()
            )
        );

        assert_eq!(render(None).1, " of type i32 from finalize\n");
    }
}
