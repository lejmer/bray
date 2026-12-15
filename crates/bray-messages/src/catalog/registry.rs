use std::time::Duration;

use bray_diagnostics::{
    DiagnosticKind, DiagnosticLabelKind, DiagnosticLabelStyle, DiagnosticNoteKind, DiagnosticRelatedLocationKind,
    DiagnosticSuggestionKind, SeverityKind,
};

use crate::locale::DiagnosticLocale;
use crate::rendered_diagnostic::RenderedDiagnosticNoteKind;
use crate::{
    BuildProgressAction, BuildProgressConfiguration, BuildProgressLineKind, BuildProgressOperation,
    LanguageServerMessage, ProgressField, TestReportActivity, TestReportLineKind, TestReportOutcome,
    TestReportSummaryStatus,
};

use super::english::{
    diagnostic_template as english_diagnostic_template, label_style as english_label_style,
    label_template as english_label_template, note_heading as english_note_heading, note_kind as english_note_kind,
    note_template as english_note_template, related_location_heading as english_related_location_heading,
    related_location_template as english_related_location_template, severity_label as english_severity_label,
    suggestion_template as english_suggestion_template,
};
use super::template::MessageTemplate;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MessageCatalog {
    locale: DiagnosticLocale,
}

impl MessageCatalog {
    pub(crate) const fn new(locale: DiagnosticLocale) -> Self {
        Self { locale }
    }

    pub(crate) const fn storage_report_message(self, message: crate::StorageReportMessage) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => super::english::storage_report_message(message),
        }
    }

    pub(crate) fn language_server_invalid_notification_params(
        self,
        notification: crate::LanguageServerDocumentNotification,
        problem: bray_diagnostics::DiagnosticDocumentParseKind,
    ) -> String {
        match self.locale {
            DiagnosticLocale::English => {
                super::english::language_server_invalid_notification_params(notification, problem)
            }
        }
    }

    pub(crate) fn language_server_failure_with_cause(
        self,
        message: LanguageServerMessage,
        structured_cause: &str,
    ) -> String {
        match self.locale {
            DiagnosticLocale::English => super::english::language_server_failure_with_cause(message, structured_cause),
        }
    }

    pub(crate) const fn language_server_message(self, message: LanguageServerMessage) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => super::english::language_server_message(message),
        }
    }

    pub(crate) fn build_progress_fields(self, kind: BuildProgressLineKind) -> &'static [ProgressField] {
        match self.locale {
            DiagnosticLocale::English => super::english::build_progress_fields(kind),
        }
    }

    pub(crate) fn build_progress_heading(self, product: &str, configuration: BuildProgressConfiguration) -> String {
        match self.locale {
            DiagnosticLocale::English => super::english::build_progress_heading(product, configuration),
        }
    }

    pub(crate) const fn build_progress_operation(self, operation: BuildProgressOperation) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => super::english::build_progress_operation(operation),
        }
    }

    pub(crate) const fn build_progress_action(self, action: BuildProgressAction) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => super::english::build_progress_action(action),
        }
    }

    pub(crate) const fn build_progress_artifact(self, kind: bray_diagnostics::DiagnosticArtifactKind) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => super::english::build_progress_artifact(kind),
        }
    }

    pub(crate) fn build_progress_unit_count(self, completed: u64, total: u64) -> String {
        match self.locale {
            DiagnosticLocale::English => super::english::build_progress_unit_count(completed, total),
        }
    }

    pub(crate) fn duration(self, duration: Duration) -> String {
        match self.locale {
            DiagnosticLocale::English => super::english::format_duration(duration),
        }
    }

    pub(crate) fn compiler_profile_summary(self, report: &bray_profile::CompilationProfileReport) -> String {
        match self.locale {
            DiagnosticLocale::English => super::english::compiler_profile_summary(report),
        }
    }

    pub(crate) fn compiler_profile_comparison(
        self,
        comparison: bray_profile::CompilationProfileComparison<'_>,
    ) -> String {
        match self.locale {
            DiagnosticLocale::English => super::english::compiler_profile_comparison(comparison),
        }
    }

    pub(crate) fn test_report_heading(self, count: usize) -> String {
        match self.locale {
            DiagnosticLocale::English => super::english::test_report_heading(count),
        }
    }

    pub(crate) const fn test_report_result_operation(self, outcome: TestReportOutcome) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => super::english::test_report_result_operation(outcome),
        }
    }

    pub(crate) fn test_report_fields(self, kind: TestReportLineKind) -> &'static [ProgressField] {
        match self.locale {
            DiagnosticLocale::English => super::english::test_report_fields(kind),
        }
    }

    pub(crate) const fn test_report_activity_operation(self, activity: TestReportActivity) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => super::english::test_report_activity_operation(activity),
        }
    }

    pub(crate) const fn test_report_summary_operation(self, status: TestReportSummaryStatus) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => super::english::test_report_summary_operation(status),
        }
    }

    pub(crate) fn test_report_summary_counts(self, passed: usize, failed: usize, filtered: usize) -> String {
        match self.locale {
            DiagnosticLocale::English => super::english::test_report_summary_counts(passed, failed, filtered),
        }
    }

    pub(crate) const fn test_report_captured_stream(self, standard_error: bool) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => super::english::test_report_captured_stream(standard_error),
        }
    }

    pub(crate) fn test_report_host_exit_code(self, identity: &str, code: i32) -> String {
        match self.locale {
            DiagnosticLocale::English => super::english::test_report_host_exit_code(identity, code),
        }
    }

    pub(crate) fn test_report_host_signal(self, identity: &str, signal: i64) -> String {
        match self.locale {
            DiagnosticLocale::English => super::english::test_report_host_signal(identity, signal),
        }
    }

    pub(crate) fn test_report_worker_failure(
        self,
        identity: &str,
        report: &bray_test_protocol::TestPanicReport,
    ) -> Option<String> {
        match self.locale {
            DiagnosticLocale::English => super::english::test_report_worker_failure(identity, report),
        }
    }

    pub(crate) fn test_report_infrastructure_failure(
        self,
        identity: &str,
        failure: bray_test_protocol::TestInfrastructureFailure,
    ) -> String {
        match self.locale {
            DiagnosticLocale::English => super::english::test_report_infrastructure_failure(identity, failure),
        }
    }

    pub(crate) const fn diagnostic_template(self, kind: DiagnosticKind) -> MessageTemplate {
        match self.locale {
            DiagnosticLocale::English => english_diagnostic_template(kind),
        }
    }

    pub(crate) const fn severity_label(self, severity: SeverityKind) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => english_severity_label(severity),
        }
    }

    pub(crate) const fn label_template(self, kind: DiagnosticLabelKind) -> MessageTemplate {
        match self.locale {
            DiagnosticLocale::English => english_label_template(kind),
        }
    }

    pub(crate) const fn label_style(self, style: DiagnosticLabelStyle) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => english_label_style(style),
        }
    }

    pub(crate) const fn note_template(self, kind: DiagnosticNoteKind) -> MessageTemplate {
        match self.locale {
            DiagnosticLocale::English => english_note_template(kind),
        }
    }

    pub(crate) const fn note_kind(self, kind: DiagnosticNoteKind) -> RenderedDiagnosticNoteKind {
        match self.locale {
            DiagnosticLocale::English => english_note_kind(kind),
        }
    }

    pub(crate) const fn note_heading(self, kind: RenderedDiagnosticNoteKind) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => english_note_heading(kind),
        }
    }

    pub(crate) const fn related_location_heading(self) -> &'static str {
        match self.locale {
            DiagnosticLocale::English => english_related_location_heading(),
        }
    }

    pub(crate) const fn related_location_template(self, kind: DiagnosticRelatedLocationKind) -> MessageTemplate {
        match self.locale {
            DiagnosticLocale::English => english_related_location_template(kind),
        }
    }

    pub(crate) const fn suggestion_template(self, kind: DiagnosticSuggestionKind) -> MessageTemplate {
        match self.locale {
            DiagnosticLocale::English => english_suggestion_template(kind),
        }
    }
}
