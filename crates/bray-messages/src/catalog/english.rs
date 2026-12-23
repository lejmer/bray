mod argument;
mod build_progress;
mod diagnostics;
#[cfg(test)]
mod guard;
mod interface;
mod label;
mod language_server;
mod metric;
mod profile;
mod related;
mod run_report;
mod storage_report;
mod suggestion;
mod test_report;

pub(crate) use run_report::{
    cleanup_failure as run_report_cleanup_failure, unreadable_value as run_report_unreadable_value,
};
pub(crate) use storage_report::message as storage_report_message;

// rust-style: allow(separate-test-module, reason = "the tests check the whole English catalog, not one message module")
#[cfg(test)]
mod tests;

pub(crate) use argument::{format_condition, format_source_location, format_source_span, format_value};
pub(crate) use build_progress::{
    action as build_progress_action, artifact as build_progress_artifact, fields as build_progress_fields,
    heading as build_progress_heading, operation as build_progress_operation, unit_count as build_progress_unit_count,
};
pub(crate) use diagnostics::{
    diagnostic_template, note_kind, note_template, related_location_heading_template, severity_template,
};
#[cfg(test)]
pub(crate) use guard::{forbidden_internal_term, forbidden_ordinary_diagnostic_term, vague_predicate};
pub(crate) use label::template as label_template;
pub(crate) use language_server::{
    failure_with_cause as language_server_failure_with_cause,
    invalid_notification_params as language_server_invalid_notification_params, message as language_server_message,
    translations_unavailable as language_server_translations_unavailable,
};
pub(crate) use metric::duration as format_duration;
pub(crate) use profile::{comparison as compiler_profile_comparison, summary as compiler_profile_summary};
pub(crate) use related::template as related_location_template;
pub(crate) use suggestion::template as suggestion_template;
pub(crate) use test_report::{
    activity_operation as test_report_activity_operation, captured_stream as test_report_captured_stream,
    fields as test_report_fields, heading as test_report_heading, host_exit_code as test_report_host_exit_code,
    host_signal as test_report_host_signal, infrastructure_failure as test_report_infrastructure_failure,
    result_operation as test_report_result_operation, summary_counts as test_report_summary_counts,
    summary_operation as test_report_summary_operation, worker_failure as test_report_worker_failure,
};
