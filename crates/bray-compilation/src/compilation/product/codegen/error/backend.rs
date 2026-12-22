use bray_diagnostics::{DiagnosticFailureField, DiagnosticFailureValue, DiagnosticNativeProductFailureKind};

use super::context::{failure_detail, key_failure_field, path_failure_field};

pub(in crate::compilation) fn codegen_backend_failure_kind(
    error: &bray_codegen::CodegenFailure,
) -> DiagnosticNativeProductFailureKind {
    use DiagnosticNativeProductFailureKind as Kind;
    use bray_codegen::CodegenFailure as Error;

    match error {
        Error::UnsupportedTarget => Kind::CodegenBackendUnsupportedTarget,
        Error::UnbuiltTarget { report } => {
            Kind::CodegenBackendUnbuiltTarget(failure_detail((), []).with_presented_values([backend_report(report)]))
        }
        Error::TargetMachineUnavailable => Kind::CodegenBackendTargetMachineUnavailable,
        Error::Limit(limit) => codegen_limit_kind(*limit),
        Error::UnsupportedArtifact(artifact) => Kind::CodegenBackendUnsupportedArtifact(failure_detail(
            (),
            [key_failure_field("artifact_kind", artifact.as_str())],
        )),
        Error::InvalidConfiguration => Kind::CodegenBackendInvalidConfiguration,
        Error::InvalidConfigurationReport { report } => Kind::CodegenBackendInvalidConfigurationDetail(
            failure_detail((), []).with_presented_values([backend_report(report)]),
        ),
        Error::BackendLibrary { report } => {
            Kind::CodegenBackendLibraryFailure(failure_detail((), []).with_presented_values([backend_report(report)]))
        }
        Error::BackendToolExited { program, exit } => {
            Kind::CodegenBackendToolFailure(failure_detail(
                (),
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
        Error::ArtifactSerialization { artifact, report } => Kind::CodegenBackendArtifactConstruction(
            failure_detail((), [key_failure_field("artifact_kind", artifact.as_str())])
                .with_presented_values([backend_report(report)]),
        ),
        Error::ArtifactRead { artifact, operation, kind } => Kind::CodegenBackendArtifactRead(failure_detail(
            (),
            [
                key_failure_field("artifact_kind", artifact.as_str()),
                key_failure_field("operation", operation.as_str()),
                DiagnosticFailureField::new("io_error_kind", DiagnosticFailureValue::IoErrorKind((*kind).into())),
            ],
        )),
    }
}

fn backend_report(report: &bray_codegen::BackendReport) -> bray_diagnostics::DiagnosticPresentedValue {
    bray_diagnostics::DiagnosticPresentedValue::BackendReport(bray_diagnostics::DiagnosticForeignText::of(report))
}

fn codegen_limit_kind(limit: bray_diagnostics::DiagnosticCodegenLimit) -> DiagnosticNativeProductFailureKind {
    use DiagnosticNativeProductFailureKind as Kind;
    use bray_diagnostics::DiagnosticCodegenLimit as Limit;

    let detail =
        failure_detail((), []).with_presented_values([bray_diagnostics::DiagnosticPresentedValue::CodegenLimit(
            limit,
        )]);

    match limit {
        Limit::TargetValue { .. } => Kind::CodegenBackendTargetLimit(detail),
        Limit::Resource { .. } => Kind::CodegenBackendResourceLimit(detail),
        Limit::ArtifactContent { .. } => Kind::CodegenBackendArtifactContentLimit(detail),
    }
}
