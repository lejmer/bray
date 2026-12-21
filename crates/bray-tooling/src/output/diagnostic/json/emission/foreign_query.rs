use super::context::{diagnostic_failure_context, diagnostic_presented_values};
use super::failure::{DiagnosticEmissionFieldJson, text_field};

pub(in crate::output::diagnostic::json) fn foreign_query_failure_context(
    failure: &bray_diagnostics::DiagnosticForeignQueryFailure,
) -> Vec<DiagnosticEmissionFieldJson> {
    let mut context = vec![text_field("cause", failure.as_str())];

    context.extend(diagnostic_failure_context(failure.context()));
    context.extend(diagnostic_presented_values(failure.presented_values()));

    context
}
