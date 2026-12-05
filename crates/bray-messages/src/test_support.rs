struct FixtureName<'a>(&'a str);

impl bray_diagnostics::DiagnosticNameSource for FixtureName<'_> {
    fn diagnostic_name(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(self.0)
    }
}

/// Creates a diagnostic name from fixture text in a renderer test.
pub(crate) fn name(name: &str) -> bray_diagnostics::DiagnosticName {
    bray_diagnostics::DiagnosticName::of(&FixtureName(name))
}
