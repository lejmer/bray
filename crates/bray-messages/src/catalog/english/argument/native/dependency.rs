pub(crate) const fn format_english_dependency_subject(
    kind: bray_diagnostics::DiagnosticDependencySubjectKind,
) -> &'static str {
    use bray_diagnostics::DiagnosticDependencySubjectKind;

    match kind {
        DiagnosticDependencySubjectKind::Storage => "storage",
        DiagnosticDependencySubjectKind::StorageAccess => "storage access",
        DiagnosticDependencySubjectKind::BorrowCapability => "borrow",
        DiagnosticDependencySubjectKind::ScopedCapability => "scoped capability",
        DiagnosticDependencySubjectKind::SelectedImplementation => "selected implementation",
        DiagnosticDependencySubjectKind::ProductStatic => "product-static storage",
        DiagnosticDependencySubjectKind::ExactThreadStatic => "thread-local static storage",
        DiagnosticDependencySubjectKind::LifecycleObligation => "lifecycle obligation",
    }
}
