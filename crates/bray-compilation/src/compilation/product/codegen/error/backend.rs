use bray_diagnostics::{DiagnosticFailureField, DiagnosticFailureValue, DiagnosticNativeProductFailureKind};

use super::context::{failure_detail, foreign_failure_field, key_failure_field, path_failure_field};

pub(super) fn codegen_backend_failure_kind(error: &bray_codegen::CodegenFailure) -> DiagnosticNativeProductFailureKind {
    use DiagnosticNativeProductFailureKind as Kind;
    use bray_codegen::CodegenFailure as Error;

    match error {
        Error::UnsupportedTarget => Kind::CodegenBackendUnsupportedTarget,
        Error::UnsupportedTargetReport { report } => Kind::CodegenBackendUnsupportedTargetDetail(failure_detail(
            "codegen_backend_unsupported_target_report",
            [foreign_failure_field("report", report)],
        )),
        Error::Limit(limit) => codegen_limit_kind(*limit),
        Error::UnsupportedArtifact(artifact) => Kind::CodegenBackendUnsupportedArtifact(failure_detail(
            "codegen_backend_unsupported_artifact",
            [key_failure_field("artifact_kind", artifact.as_str())],
        )),
        Error::InvalidConfiguration => Kind::CodegenBackendInvalidConfiguration,
        Error::InvalidConfigurationReport { report } => Kind::CodegenBackendInvalidConfigurationDetail(failure_detail(
            "codegen_backend_invalid_configuration_report",
            [foreign_failure_field("report", report)],
        )),
        Error::ResourceExhausted => Kind::CodegenBackendResourceExhausted,
        Error::BackendLibrary { report } => Kind::CodegenBackendLibraryFailure(failure_detail(
            "codegen_backend_library_failure",
            [foreign_failure_field("report", report)],
        )),
        Error::BackendToolExited { program, exit } => {
            Kind::CodegenBackendToolFailure(failure_detail(
                "codegen_backend_tool_failure",
                [
                    // The diagnostic must retain the exact executable path after this borrowed
                    // backend failure is released.
                    path_failure_field("program", program.clone()),
                    DiagnosticFailureField::new(
                        "exit",
                        // The diagnostic owns the captured process result after this borrowed
                        // planning error is released.
                        DiagnosticFailureValue::ExternalToolExit(exit.as_ref().clone()),
                    ),
                ],
            ))
        }
        Error::ArtifactConstruction(artifact) => Kind::CodegenBackendArtifactConstruction(failure_detail(
            "codegen_backend_artifact_construction",
            [key_failure_field("artifact_kind", artifact.as_str())],
        )),
        Error::ArtifactSerialization { artifact, report } => Kind::CodegenBackendArtifactConstruction(failure_detail(
            "codegen_backend_artifact_serialization",
            [
                key_failure_field("artifact_kind", artifact.as_str()),
                foreign_failure_field("report", report),
            ],
        )),
        Error::ArtifactRead { artifact, operation, kind } => Kind::CodegenBackendArtifactRead(failure_detail(
            "codegen_backend_artifact_read",
            [
                key_failure_field("artifact_kind", artifact.as_str()),
                key_failure_field("operation", operation.as_str()),
                DiagnosticFailureField::new("io_error_kind", DiagnosticFailureValue::IoErrorKind((*kind).into())),
            ],
        )),
    }
}

fn codegen_limit_kind(limit: bray_diagnostics::DiagnosticCodegenLimit) -> DiagnosticNativeProductFailureKind {
    use DiagnosticNativeProductFailureKind as Kind;
    use bray_diagnostics::DiagnosticCodegenLimit as Limit;

    let (reason, kind): (_, fn(_) -> _) = match limit {
        Limit::TargetValue { .. } => (
            "codegen_backend_unsupported_target_value",
            Kind::CodegenBackendUnsupportedTargetDetail,
        ),
        Limit::Resource { .. } => ("codegen_backend_resource_limit", Kind::CodegenBackendResourceLimit),
        Limit::ArtifactContent { .. } => (
            "codegen_backend_invalid_artifact_content",
            Kind::CodegenBackendArtifactConstruction,
        ),
    };

    kind(failure_detail(reason, []).with_facts([bray_diagnostics::DiagnosticFailureFact::CodegenLimit(limit)]))
}
