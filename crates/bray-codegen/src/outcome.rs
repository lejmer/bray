use std::path::PathBuf;
use std::sync::Arc;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticName, SeverityKind,
};

use crate::{ArtifactContentBuildError, BackendArtifactContribution, BackendArtifactKind, CodegenRequest};

/// Structured reason one backend operation could not produce a complete artifact set.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum CodegenFailure {
    /// The selected backend does not support the requested target.
    UnsupportedTarget,
    /// The selected backend rejected the target and retained its exact report.
    UnsupportedTargetReport {
        report: BackendReport,
    },
    /// One exact target constraint cannot represent the requested value.
    UnsupportedTargetValue {
        constraint: bray_diagnostics::DiagnosticTargetConstraint,
        actual: u128,
    },
    /// The selected backend does not support one requested artifact kind.
    UnsupportedArtifact(BackendArtifactKind),
    /// Backend configuration is internally inconsistent or invalid.
    InvalidConfiguration,
    /// Backend configuration is invalid and retains the exact rejected input report.
    InvalidConfigurationReport {
        report: BackendReport,
    },
    /// Code generation exceeded an available resource or worker budget.
    ResourceExhausted,
    /// One exact code generation resource cannot represent the requested value.
    ResourceLimit {
        resource: bray_diagnostics::DiagnosticCodegenResource,
        actual: u128,
    },
    /// The backend library failed while processing a valid request and retained its exact report.
    BackendLibrary {
        report: BackendReport,
    },
    /// A backend support program completed unsuccessfully with its exact captured output.
    BackendToolExited {
        program: PathBuf,
        exit: Box<bray_diagnostics::DiagnosticExternalToolExit>,
    },
    /// Serialization failed for one requested artifact kind.
    ArtifactConstruction(BackendArtifactKind),
    /// Backend serialization failed for one requested artifact kind.
    ArtifactSerialization {
        artifact: BackendArtifactKind,
        report: BackendReport,
    },
    /// Final artifact storage could not be read.
    ArtifactRead {
        artifact: BackendArtifactKind,
        operation: crate::ArtifactSpoolOperation,
        kind: std::io::ErrorKind,
    },
    /// Serialized bytes could not form immutable artifact content.
    InvalidArtifactContent {
        artifact: BackendArtifactKind,
        cause: ArtifactContentBuildError,
    },
}

/// Atomic completion state of one backend operation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum CodegenStatus {
    /// Every requested required artifact was generated and validated.
    Complete(Arc<[BackendArtifactContribution]>),
    /// Generation failed without returning partial artifacts.
    Failed(CodegenFailure),
    /// Cancellation was observed before artifacts were completed.
    Cancelled,
}

/// Immutable result and structured diagnostics from one backend operation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CodegenOutcome {
    status: CodegenStatus,
    diagnostics: DiagnosticBag,
}

impl CodegenOutcome {
    /// Returns a complete outcome from backend-produced contributions.
    pub fn complete(
        contributions: impl IntoIterator<Item = BackendArtifactContribution>,
        diagnostics: DiagnosticBag,
    ) -> Self {
        let mut contributions: Vec<_> = contributions.into_iter().collect();

        contributions.sort_unstable_by(|left, right| left.id().cmp(right.id()));

        Self {
            status: CodegenStatus::Complete(contributions.into()),
            diagnostics,
        }
    }

    /// Creates a failed outcome with exact backend-request context and no partial artifacts.
    pub fn failed(request: CodegenRequest<'_>, failure: CodegenFailure, diagnostics: DiagnosticBag) -> Self {
        let terminal = codegen_failure_diagnostic(request.backend(), request.target().identity(), &failure);

        let is_explained = diagnostics.iter().any(|diagnostic| {
            diagnostic.severity() == SeverityKind::Error
                && diagnostic.kind() == terminal.kind()
                && diagnostic.args() == terminal.args()
        });

        let diagnostics = if is_explained {
            diagnostics
        } else {
            diagnostics.merged(&DiagnosticBag::single(terminal))
        };

        Self {
            status: CodegenStatus::Failed(failure),
            diagnostics,
        }
    }

    /// Creates a cancelled outcome that retains diagnostics completed before cancellation.
    pub const fn cancelled(diagnostics: DiagnosticBag) -> Self {
        Self { status: CodegenStatus::Cancelled, diagnostics }
    }

    /// Returns the atomic completion state.
    pub const fn status(&self) -> &CodegenStatus {
        &self.status
    }

    /// Returns diagnostics produced by the completed or failed operation.
    pub const fn diagnostics(&self) -> &DiagnosticBag {
        &self.diagnostics
    }

    /// Returns the complete artifact set only after successful generation.
    pub fn artifacts(&self) -> Option<&[BackendArtifactContribution]> {
        match &self.status {
            CodegenStatus::Complete(artifacts) => Some(artifacts),
            CodegenStatus::Failed(_) | CodegenStatus::Cancelled => None,
        }
    }
}

/// Exact report a backend library returned for one failed operation or configuration.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BackendReport(Arc<str>);

impl BackendReport {
    /// Returns the exact report.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl bray_diagnostics::DiagnosticForeignSource for BackendReport {
    fn diagnostic_report(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(self.as_str())
    }
}

impl CodegenFailure {
    /// Retains the exact report returned by a backend library operation.
    pub fn backend_library(error: impl std::fmt::Display) -> Self {
        Self::BackendLibrary {
            report: BackendReport(Arc::from(error.to_string())),
        }
    }

    /// Retains an exact backend-configuration rejection report.
    pub fn invalid_configuration(error: impl std::fmt::Debug) -> Self {
        Self::InvalidConfigurationReport {
            report: BackendReport(Arc::from(format!("{error:?}"))),
        }
    }

    /// Retains an exact backend report for an unsupported target.
    pub fn unsupported_target_report(error: impl std::fmt::Display) -> Self {
        Self::UnsupportedTargetReport {
            report: BackendReport(Arc::from(error.to_string())),
        }
    }

    /// Retains an exact value that exceeds one target constraint.
    pub fn unsupported_target_value(
        constraint: bray_diagnostics::DiagnosticTargetConstraint,
        actual: impl TryInto<u128>,
    ) -> Self {
        Self::UnsupportedTargetValue { constraint, actual: exact_natural(actual) }
    }

    /// Retains an exact value that exceeds one code generation resource.
    pub fn resource_limit(resource: bray_diagnostics::DiagnosticCodegenResource, actual: impl TryInto<u128>) -> Self {
        Self::ResourceLimit { resource, actual: exact_natural(actual) }
    }
}

impl CodegenFailure {
    /// Returns the exact limit this failure exceeded, if it is a limit failure.
    pub const fn diagnostic_limit(&self) -> Option<bray_diagnostics::DiagnosticCodegenLimit> {
        use bray_diagnostics::DiagnosticCodegenLimit as Limit;

        match self {
            Self::UnsupportedTargetValue { constraint, actual } => {
                Some(Limit::TargetValue { constraint: *constraint, actual: *actual })
            }
            Self::ResourceLimit { resource, actual } => Some(Limit::Resource { resource: *resource, actual: *actual }),
            Self::InvalidArtifactContent { artifact, cause } => Some(Limit::ArtifactContent {
                artifact: artifact.diagnostic_kind(),
                problem: cause.diagnostic_problem(),
            }),
            _ => None,
        }
    }
}

fn exact_natural(value: impl TryInto<u128>) -> u128 {
    value
        .try_into()
        .unwrap_or_else(|_| panic!("code generation limits retain unsigned values"))
}

/// Returns a structured terminal diagnostic for one exact backend request failure.
pub fn codegen_failure_diagnostics(request: CodegenRequest<'_>, failure: &CodegenFailure) -> DiagnosticBag {
    DiagnosticBag::single(codegen_failure_diagnostic(
        request.backend(),
        request.target().identity(),
        failure,
    ))
}

/// Returns one structured terminal diagnostic for a backend failure with exact backend, target,
/// and affected-artifact context.
pub fn codegen_failure_diagnostic(
    backend: &crate::BackendIdentity,
    target: &bray_target::TargetIdentity,
    failure: &CodegenFailure,
) -> Diagnostic {
    failure_diagnostic(backend, target, failure, SeverityKind::Error)
}

/// Returns the warning for an optional artifact that the backend could not produce. Generation continues without it.
pub fn optional_artifact_failure_diagnostic(request: CodegenRequest<'_>, failure: &CodegenFailure) -> Diagnostic {
    failure_diagnostic(request.backend(), request.target().identity(), failure, SeverityKind::Warning)
}

fn failure_diagnostic(
    backend: &crate::BackendIdentity,
    target: &bray_target::TargetIdentity,
    failure: &CodegenFailure,
    severity: SeverityKind,
) -> Diagnostic {
    let (kind, artifact) = match failure {
        CodegenFailure::UnsupportedTarget | CodegenFailure::UnsupportedTargetReport { .. } => {
            (DiagnosticKind::CodegenUnsupportedTarget, None)
        }
        CodegenFailure::UnsupportedTargetValue { .. }
        | CodegenFailure::ResourceLimit { .. }
        | CodegenFailure::InvalidArtifactContent { .. } => (DiagnosticKind::CodegenLimitExceeded, None),
        CodegenFailure::UnsupportedArtifact(artifact) => (DiagnosticKind::CodegenUnsupportedArtifact, Some(*artifact)),
        CodegenFailure::InvalidConfiguration | CodegenFailure::InvalidConfigurationReport { .. } => {
            (DiagnosticKind::CodegenInvalidConfiguration, None)
        }
        CodegenFailure::ResourceExhausted => (DiagnosticKind::CodegenResourceExhausted, None),
        CodegenFailure::BackendLibrary { .. } => (DiagnosticKind::CodegenBackendLibraryFailed, None),
        CodegenFailure::BackendToolExited { .. } => (DiagnosticKind::CodegenBackendToolExited, None),
        CodegenFailure::ArtifactConstruction(artifact) | CodegenFailure::ArtifactSerialization { artifact, .. } => {
            (DiagnosticKind::CodegenArtifactConstructionFailed, Some(*artifact))
        }
        CodegenFailure::ArtifactRead { artifact, .. } => (DiagnosticKind::CodegenArtifactReadFailed, Some(*artifact)),
    };

    let mut diagnostic = Diagnostic::new(DiagnosticId::new(0), kind, severity)
        .with_arg(DiagnosticArg::codegen_backend_identity(DiagnosticName::of(
            &backend.diagnostic_parts()[0],
        )))
        .with_arg(DiagnosticArg::target_triple(DiagnosticName::of(target)));

    if let Some(artifact) = artifact {
        diagnostic = diagnostic.with_arg(DiagnosticArg::artifact_kind(artifact.diagnostic_kind()));
    }

    match failure {
        CodegenFailure::BackendLibrary { report } | CodegenFailure::InvalidConfigurationReport { report } => {
            diagnostic = diagnostic.with_arg(DiagnosticArg::codegen_backend_report(
                bray_diagnostics::DiagnosticForeignText::of(report),
            ));
        }
        CodegenFailure::UnsupportedTargetReport { report } | CodegenFailure::ArtifactSerialization { report, .. } => {
            diagnostic = diagnostic.with_arg(DiagnosticArg::codegen_backend_report(
                bray_diagnostics::DiagnosticForeignText::of(report),
            ));
        }
        CodegenFailure::UnsupportedTargetValue { .. }
        | CodegenFailure::ResourceLimit { .. }
        | CodegenFailure::InvalidArtifactContent { .. } => {
            let limit = failure.diagnostic_limit().expect("limit failures retain an exact limit");

            diagnostic = diagnostic.with_arg(DiagnosticArg::codegen_limit(limit));
        }
        CodegenFailure::ArtifactRead { kind, .. } => {
            diagnostic = diagnostic.with_arg(DiagnosticArg::io_error_kind((*kind).into()));
        }
        CodegenFailure::BackendToolExited { program, exit } => {
            diagnostic = diagnostic
                .with_arg(DiagnosticArg::file_path(program))
                .with_arg(DiagnosticArg::external_tool_exit(exit.as_ref().clone()));
        }
        _ => {}
    }

    diagnostic
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{DiagnosticBag, DiagnosticKind};
    use bray_testing::assert_goal_state_diagnostic_kind;

    use super::{CodegenFailure, CodegenOutcome, CodegenStatus};
    use crate::test_support::{codegen_request, contribution};

    #[test]
    fn completed_outcomes_retain_backend_produced_artifacts() {
        let fixture = codegen_request();
        let first = contribution(fixture.required_artifact().clone());
        let second = contribution(fixture.optional_artifact().clone());

        let outcome = CodegenOutcome::complete([second, first], DiagnosticBag::new());

        let Some(artifacts) = outcome.artifacts() else {
            panic!("complete outcome must retain backend artifacts");
        };

        assert_eq!(artifacts.len(), 2);
        assert_eq!(artifacts[0].id(), fixture.required_artifact());
        assert_eq!(artifacts[1].id(), fixture.optional_artifact());
    }

    #[test]
    fn failed_and_cancelled_outcomes_cannot_expose_partial_artifacts() {
        let fixture = codegen_request();

        let failed = CodegenOutcome::failed(
            fixture.request(),
            CodegenFailure::backend_library("test backend failure"),
            DiagnosticBag::new(),
        );

        let cancelled = CodegenOutcome::cancelled(DiagnosticBag::new());

        assert!(matches!(failed.status(), CodegenStatus::Failed(_)));
        assert_eq!(failed.artifacts(), None);
        assert!(failed.diagnostics().has_errors());

        assert!(matches!(cancelled.status(), CodegenStatus::Cancelled));
        assert_eq!(cancelled.artifacts(), None);
    }

    #[test]
    fn every_terminal_codegen_failure_publishes_its_exact_diagnostic() {
        let fixture = codegen_request();

        let unsupported_target =
            CodegenOutcome::failed(fixture.request(), CodegenFailure::UnsupportedTarget, DiagnosticBag::new());

        assert_goal_state_diagnostic_kind(unsupported_target.diagnostics(), DiagnosticKind::CodegenUnsupportedTarget);

        let unsupported_artifact = CodegenOutcome::failed(
            fixture.request(),
            CodegenFailure::UnsupportedArtifact(crate::BackendArtifactKind::Assembly),
            DiagnosticBag::new(),
        );

        assert_goal_state_diagnostic_kind(
            unsupported_artifact.diagnostics(),
            DiagnosticKind::CodegenUnsupportedArtifact,
        );

        let invalid_configuration =
            CodegenOutcome::failed(fixture.request(), CodegenFailure::InvalidConfiguration, DiagnosticBag::new());

        assert_goal_state_diagnostic_kind(
            invalid_configuration.diagnostics(),
            DiagnosticKind::CodegenInvalidConfiguration,
        );

        let resource_exhausted =
            CodegenOutcome::failed(fixture.request(), CodegenFailure::ResourceExhausted, DiagnosticBag::new());

        assert_goal_state_diagnostic_kind(resource_exhausted.diagnostics(), DiagnosticKind::CodegenResourceExhausted);

        let backend_library = CodegenOutcome::failed(
            fixture.request(),
            CodegenFailure::backend_library("backend test failure"),
            DiagnosticBag::new(),
        );

        assert_goal_state_diagnostic_kind(backend_library.diagnostics(), DiagnosticKind::CodegenBackendLibraryFailed);

        let backend_tool_exit = CodegenOutcome::failed(
            fixture.request(),
            CodegenFailure::BackendToolExited {
                program: std::path::PathBuf::from("opt"),
                exit: Box::new(bray_diagnostics::DiagnosticExternalToolExit::new(
                    Some(1),
                    &[],
                    b"optimizer failure",
                )),
            },
            DiagnosticBag::new(),
        );

        assert_goal_state_diagnostic_kind(backend_tool_exit.diagnostics(), DiagnosticKind::CodegenBackendToolExited);

        let artifact_construction = CodegenOutcome::failed(
            fixture.request(),
            CodegenFailure::ArtifactConstruction(crate::BackendArtifactKind::BackendBitcode),
            DiagnosticBag::new(),
        );

        assert_goal_state_diagnostic_kind(
            artifact_construction.diagnostics(),
            DiagnosticKind::CodegenArtifactConstructionFailed,
        );
    }

    #[test]
    fn artifact_storage_read_failure_is_operational_and_keeps_io_cause() {
        let diagnostic = super::codegen_failure_diagnostic(
            &crate::BackendIdentity::try_new("llvm", "bray-1", "llvm-22")
                .expect("fixture backend identity must be valid"),
            &bray_target::TargetIdentity::try_new("x86_64-pc-windows-msvc")
                .expect("fixture target identity must be valid"),
            &CodegenFailure::ArtifactRead {
                artifact: crate::BackendArtifactKind::BackendBitcode,
                operation: crate::ArtifactSpoolOperation::Read,
                kind: std::io::ErrorKind::PermissionDenied,
            },
        );

        assert!(diagnostic.args().iter().any(|arg| matches!(
            arg.value(),
            bray_diagnostics::DiagnosticArgValue::IoErrorKind(
                bray_diagnostics::DiagnosticIoErrorKind::PermissionDenied
            )
        )));

        assert!(diagnostic.notes().is_empty());

        assert_goal_state_diagnostic_kind(
            &DiagnosticBag::single(diagnostic),
            DiagnosticKind::CodegenArtifactReadFailed,
        );
    }

    #[test]
    fn payload_bearing_codegen_failures_keep_exact_diagnostic_context() {
        let fixture = codegen_request();

        let outcome = CodegenOutcome::failed(
            fixture.request(),
            CodegenFailure::resource_limit(
                bray_diagnostics::DiagnosticCodegenResource::CallBrArgumentCount,
                usize::MAX,
            ),
            DiagnosticBag::new(),
        );

        assert_goal_state_diagnostic_kind(outcome.diagnostics(), DiagnosticKind::CodegenLimitExceeded);

        let detail = outcome
            .diagnostics()
            .iter()
            .flat_map(|diagnostic| diagnostic.args())
            .find_map(|argument| match argument.value() {
                bray_diagnostics::DiagnosticArgValue::CodegenLimit(limit) => Some(*limit),
                _ => None,
            })
            .expect("resource limits must retain their exact context");

        assert_eq!(
            detail,
            bray_diagnostics::DiagnosticCodegenLimit::Resource {
                resource: bray_diagnostics::DiagnosticCodegenResource::CallBrArgumentCount,
                actual: u128::try_from(usize::MAX).expect("usize fits in u128"),
            },
        );
    }
}
