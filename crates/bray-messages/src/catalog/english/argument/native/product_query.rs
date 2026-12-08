pub(super) fn format_english_product_query_failure(
    failure: &bray_diagnostics::DiagnosticProductQueryFailure,
) -> String {
    use bray_diagnostics::DiagnosticProductQueryReason as Reason;

    let message = match failure.reason() {
        Reason::UnsupportedConstantValue => "a storage address cannot determine a generic specialization identity",
        Reason::GenericSubstitution => "the generic parameter count exceeds the compiler's supported limit",
        Reason::SourceIndex => "the source exceeds the compiler's supported text size",
        Reason::ExternalSymbolIdentity => "an exported declaration could not be represented for this product",
        Reason::TestProductMismatch => "test discovery requires the compilation's selected package and test product",
        Reason::CodegenBackendSelection => "the requested native backend is not selected or installed",
        Reason::UnsupportedEntryResultType => {
            "the selected native profile cannot represent the executable entry result"
        }
        Reason::CodegenTargetUnsupportedProfile => "the selected target profile cannot generate native code",
        Reason::InterfaceValidation => "a package interface needed by this product cannot be used",
    };

    super::artifact::format_failure_detail(message, failure.facts())
}
