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

    let mut output = super::artifact::format_failure_detail(message, failure.facts());

    // Role spellings stay verbatim until the owner decides how roles reach text.
    for field in failure.context() {
        let label = match field.name() {
            "runtime_role" => "runtime role",
            "platform_role" => "platform role",
            "first_role" => "first role",
            "duplicate_role" => "duplicate role",
            _ => continue,
        };

        if let bray_diagnostics::DiagnosticFailureValue::Key(role) = field.value() {
            output.push_str(". ");
            output.push_str(label);
            output.push_str(": ");
            output.push_str(role);
        }
    }

    output
}
