use bray_diagnostics::DiagnosticBag;
use bray_source::{SourceSnapshot, TextSizeOverflow};

/// Formatted Bray source and whether formatting changed its text.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct FormattedSource {
    pub(super) text: String,
    pub(super) changed: bool,
}

impl FormattedSource {
    /// Returns the formatted source text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns whether the formatted source differs from the input source.
    pub const fn changed(&self) -> bool {
        self.changed
    }

    /// Consumes the result and returns the formatted source text.
    pub fn into_text(self) -> String {
        self.text
    }

    pub(crate) fn with_leading_byte_order_mark(mut self) -> Self {
        self.text.insert(0, '\u{feff}');

        self
    }
}

/// Source that the formatter left unformatted because it has syntax errors.
///
/// The diagnostics are the parser's diagnostics for the source, and their spans
/// resolve against it.
#[derive(Debug)]
pub struct SourceSyntaxErrors {
    source: SourceSnapshot,
    diagnostics: DiagnosticBag,
}

impl SourceSyntaxErrors {
    pub(super) fn new(source: SourceSnapshot, diagnostics: DiagnosticBag) -> Self {
        assert!(
            diagnostics.has_errors(),
            "recovered source {:?} must carry parser error diagnostics",
            source.origin()
        );

        Self {
            source,
            diagnostics,
        }
    }

    /// Returns the unformatted source.
    pub const fn source(&self) -> &SourceSnapshot {
        &self.source
    }

    /// Returns the parser diagnostics that locate the syntax errors.
    pub const fn diagnostics(&self) -> &DiagnosticBag {
        &self.diagnostics
    }

    /// Consumes the failure and returns the source and its parser diagnostics.
    pub fn into_parts(self) -> (SourceSnapshot, DiagnosticBag) {
        (self.source, self.diagnostics)
    }
}

/// Failure to format one UTF-8 Bray source text.
#[derive(Debug)]
pub enum FormatTextError {
    /// Source text exceeded the formatter's compact source range.
    SourceTooLarge(TextSizeOverflow),
    /// Source has syntax errors and was left unformatted.
    SyntaxErrors(SourceSyntaxErrors),
}
