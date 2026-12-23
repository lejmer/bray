pub(crate) struct FixtureName<'a>(&'a str);

impl bray_diagnostics::DiagnosticNameSource for FixtureName<'_> {
    fn diagnostic_name(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(self.0)
    }
}

/// Creates a diagnostic name from fixture text in a renderer test.
pub(crate) fn name(name: &str) -> bray_diagnostics::DiagnosticName {
    bray_diagnostics::DiagnosticName::of(&FixtureName(name))
}

/// Creates a diagnostic snippet from fixture text in a renderer test.
pub(crate) fn snippet(text: &str) -> bray_diagnostics::DiagnosticSnippet {
    bray_diagnostics::DiagnosticSnippet::of(&FixtureName(text))
}

/// Returns fixture text as a typed name source.
pub(crate) const fn fixture(name: &str) -> FixtureName<'_> {
    FixtureName(name)
}

/// Creates a test directory beneath `target/test-tmp` without depending on `bray-testing`, which depends on this crate.
pub(crate) fn temporary_directory() -> tempfile::TempDir {
    let parent = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("bray-messages must live two levels beneath the repository root")
        .join("target/test-tmp");

    std::fs::create_dir_all(&parent).expect("test temporary root must be created");

    tempfile::tempdir_in(parent).expect("test temporary directory must be created")
}
