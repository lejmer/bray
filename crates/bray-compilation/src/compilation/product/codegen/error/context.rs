use bray_diagnostics::{
    DiagnosticFailureField, DiagnosticFailureValue, DiagnosticForeignText, DiagnosticName,
    DiagnosticNativeProductFailureDetail,
};

pub(super) fn failure_detail(
    reason: &'static str,
    context: impl Into<Box<[DiagnosticFailureField]>>,
) -> DiagnosticNativeProductFailureDetail {
    DiagnosticNativeProductFailureDetail::new(reason, context)
}

pub(super) fn key_failure_field(name: &'static str, value: &'static str) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Key(value))
}

pub(super) fn natural_failure_field(name: &'static str, value: u128) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Natural(value))
}

pub(super) fn foreign_failure_field(name: &'static str, value: &str) -> DiagnosticFailureField {
    DiagnosticFailureField::new(
        name,
        DiagnosticFailureValue::Foreign(DiagnosticForeignText::new(value)),
    )
}

pub(super) fn text_failure_field(name: &'static str, value: &str) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Name(DiagnosticName::new(value)))
}

pub(super) fn path_failure_field(
    name: &'static str,
    value: impl Into<std::path::PathBuf>,
) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Path(value.into()))
}

pub(super) fn identity_failure_detail(
    reason: &'static str,
    name: &'static str,
    identity: &impl std::hash::Hash,
) -> DiagnosticNativeProductFailureDetail {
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
