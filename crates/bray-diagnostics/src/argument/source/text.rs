use bray_source::TextSize;

use super::super::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue, DiagnosticSnippet};

impl DiagnosticArg {
    /// Creates a source text-offset argument.
    pub const fn text_offset(offset: TextSize) -> Self {
        Self::new(
            DiagnosticArgName::TextOffset,
            DiagnosticArgValue::TextOffset(offset),
        )
    }

    /// Creates an exact source-token text argument.
    pub const fn token_text(text: DiagnosticSnippet) -> Self {
        Self::new(
            DiagnosticArgName::TokenText,
            DiagnosticArgValue::TokenText(text),
        )
    }

    /// Creates a worker-count argument.
    pub const fn worker_count(worker_count: u64) -> Self {
        Self::new(
            DiagnosticArgName::WorkerCount,
            DiagnosticArgValue::WorkerCount(worker_count),
        )
    }

    /// Creates complete source-input request context.
    pub const fn source_input(input: crate::DiagnosticSourceInput) -> Self {
        Self::new(
            DiagnosticArgName::SourceInput,
            DiagnosticArgValue::SourceInput(input),
        )
    }
}
