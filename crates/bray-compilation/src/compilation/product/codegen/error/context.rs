use bray_diagnostics::{
    DiagnosticFailureField, DiagnosticFailureValue, DiagnosticForeignText, DiagnosticNativeProductFailureDetail,
};

pub(super) fn failure_detail<Reason: Copy>(
    reason: Reason,
    context: impl Into<Box<[DiagnosticFailureField]>>,
) -> DiagnosticNativeProductFailureDetail<Reason> {
    DiagnosticNativeProductFailureDetail::new(reason, context)
}

pub(super) fn key_failure_field(name: &'static str, value: &'static str) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Key(value))
}

pub(super) fn foreign_failure_field(
    name: &'static str,
    value: &impl bray_diagnostics::DiagnosticForeignSource,
) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Foreign(DiagnosticForeignText::of(value)))
}

pub(super) fn path_failure_field(name: &'static str, value: impl Into<std::path::PathBuf>) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Path(value.into()))
}

pub(super) fn identity_failure_detail<Reason: Copy>(
    reason: Reason,
    name: &'static str,
    identity: &impl std::hash::Hash,
) -> DiagnosticNativeProductFailureDetail<Reason> {
    failure_detail(
        reason,
        [crate::fact::diagnostic_context::identity_field(
            name, identity,
        )],
    )
}

pub(super) const fn protected_frame_abi_operation(
    operation: bray_runtime_interface::ProtectedFrameAbiOperation,
) -> &'static str {
    use bray_runtime_interface::ProtectedFrameAbiOperation as Operation;

    match operation {
        Operation::Resume => "resume",
        Operation::TaskBroadcast => "task_broadcast",
        Operation::LifecycleResolution => "lifecycle_resolution",
        Operation::CompletionMove => "completion_move",
        Operation::Destruction => "destruction",
    }
}
