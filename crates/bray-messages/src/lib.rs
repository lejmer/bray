//! Locale-aware rendering for structured compiler diagnostics.

#![forbid(unsafe_code)]

mod build_progress;
mod catalog;
pub mod command_help;
mod language_server;
mod locale;
mod profile;
mod rendered_diagnostic;
mod renderer;
mod run_report;
mod storage_report;
mod test_report;
#[cfg(test)]
mod test_support;
mod units;

pub use run_report::RunReportMessageRenderer;
pub use storage_report::{StorageReportMessage, StorageReportMessageRenderer};

pub use build_progress::{
    BuildProgressAction, BuildProgressConfiguration, BuildProgressLineKind, BuildProgressMessageRenderer,
    BuildProgressOperation, ProgressField,
};
#[cfg(any(test, feature = "test-support"))]
pub use catalog::write_translated_bundle;
pub use catalog::{MessageCatalogExport, TranslationProgress};
pub use language_server::{LanguageServerDocumentNotification, LanguageServerMessage, LanguageServerMessageRenderer};
pub use locale::DiagnosticLocale;
pub use profile::CompilerProfileMessageRenderer;
pub use rendered_diagnostic::{
    RenderedDiagnostic, RenderedDiagnosticLabel, RenderedDiagnosticNote, RenderedDiagnosticNoteKind,
    RenderedDiagnosticRelatedLocation, RenderedDiagnosticSuggestion,
};
pub use renderer::DiagnosticRenderer;
pub use test_report::{
    TestReportActivity, TestReportLineKind, TestReportMessageRenderer, TestReportOutcome, TestReportSummaryStatus,
};
