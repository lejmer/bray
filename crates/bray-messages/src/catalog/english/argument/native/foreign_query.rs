pub(super) fn format_english_foreign_query_failure(
    failure: &bray_diagnostics::DiagnosticForeignQueryFailure,
) -> String {
    use bray_diagnostics::DiagnosticForeignQueryReason as Reason;

    let message = match failure.reason() {
        Reason::NumericOverflow => "the native parameter count exceeds its supported range",
        Reason::ConflictingSourceRoles => {
            "the same declaration cannot supply both a runtime role and a platform service"
        }
        Reason::DuplicateSourceRole => "the same declaration cannot supply more than one configured native role",
    };

    super::artifact::format_failure_detail(message, failure.presented_values())
}
