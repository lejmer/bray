use std::env;
use std::path::PathBuf;

use bray_compilation::SelectedTarget;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticDocumentParseKind, DiagnosticId, DiagnosticIoErrorKind,
    DiagnosticKind, DiagnosticName, DiagnosticNote, DiagnosticNoteKind, DiagnosticProjectCommandFailure,
    DiagnosticProjectOperation, DiagnosticRuntimeAbiVersion, DiagnosticRuntimeArtifactProblem,
    DiagnosticRuntimeArtifactPurpose, DiagnosticSnippet, DiagnosticUnsupportedEmissionReason, SeverityKind,
};
use bray_runtime_interface::{
    RuntimeArtifact, RuntimeArtifactBuildError, RuntimeArtifactMetadataBuildError, RuntimeArtifactMetadataDecodeError,
    RuntimeArtifactPurpose, RuntimeContractBuildError,
};
use bray_symbols::ProductKind;
use bray_tooling::{RuntimeArtifactLoadError, load_runtime_artifact};

use crate::command::{DriverRuntimeProfile, DriverRuntimeSelection};

type RuntimeResolution = Result<Option<RuntimeArtifact>, DiagnosticBag>;

/// Starts loading the runtime so it overlaps the front end's source and package reads.
pub(super) fn spawn_runtime_resolution(
    selection: Option<&DriverRuntimeSelection>,
    target: &SelectedTarget,
    product_kind: ProductKind,
) -> std::thread::JoinHandle<RuntimeResolution> {
    let selection = selection.cloned();
    let target = target.clone();

    std::thread::spawn(move || resolve_runtime(selection.as_ref(), &target, product_kind))
}

/// Waits for a started runtime load, or resolves no runtime when none was started.
pub(super) fn join_runtime_resolution(
    loading: Option<std::thread::JoinHandle<RuntimeResolution>>,
) -> RuntimeResolution {
    loading.map_or(Ok(None), |loading| {
        loading.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

fn resolve_runtime(
    selection: Option<&DriverRuntimeSelection>,
    target: &SelectedTarget,
    product_kind: ProductKind,
) -> Result<Option<RuntimeArtifact>, DiagnosticBag> {
    let Some(selection) = selection else {
        return Ok(None);
    };

    let metadata = match selection {
        DriverRuntimeSelection::Artifact(path) => path.clone(),
        DriverRuntimeSelection::Profile(profile) => {
            let Some(path) = runtime_profile_metadata(target, profile)? else {
                return Err(DiagnosticBag::single(unavailable_runtime_profile(target, profile)));
            };

            path
        }
    };

    load_runtime_artifact(
        &metadata,
        product_kind.into(),
        target.profile().identity(),
        target.runtime_abi(),
    )
    .map(Some)
    .map_err(runtime_load_diagnostics)
}

fn runtime_load_diagnostics(error: RuntimeArtifactLoadError) -> DiagnosticBag {
    let diagnostic = match error {
        RuntimeArtifactLoadError::MetadataRead { path, kind } => {
            { runtime_diagnostic(DiagnosticKind::RuntimeArtifactMetadataReadFailed) }
                .with_arg(DiagnosticArg::artifact_path(path))
                .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(kind)))
        }
        RuntimeArtifactLoadError::InvalidMetadata { path, source } => {
            let diagnostic = { runtime_diagnostic(DiagnosticKind::RuntimeArtifactMetadataInvalid) }
                .with_arg(DiagnosticArg::artifact_path(path))
                .with_arg(DiagnosticArg::runtime_artifact_problem(metadata_problem(&source)));

            match source {
                RuntimeArtifactMetadataDecodeError::Malformed(failure) => diagnostic.with_json_decode_location(failure),
                _ => diagnostic,
            }
        }
        RuntimeArtifactLoadError::InvalidArtifact { path, source } => {
            { runtime_diagnostic(DiagnosticKind::RuntimeArtifactMetadataInvalid) }
                .with_arg(DiagnosticArg::artifact_path(path))
                .with_arg(DiagnosticArg::runtime_artifact_problem(build_problem(source)))
        }
        RuntimeArtifactLoadError::NativeIndex { path, source } => {
            runtime_diagnostic(DiagnosticKind::RuntimeArtifactMetadataInvalid)
                .with_arg(DiagnosticArg::artifact_path(path))
                .with_arg(DiagnosticArg::runtime_artifact_problem(
                    DiagnosticRuntimeArtifactProblem::InvalidNativeArtifact(
                        bray_compilation::diagnostic_native_artifact_cause(&source),
                    ),
                ))
        }
        RuntimeArtifactLoadError::IncompatibleTarget { path, expected, actual } => {
            runtime_diagnostic(DiagnosticKind::RuntimeArtifactTargetMismatch)
                .with_arg(DiagnosticArg::artifact_path(path))
                .with_arg(DiagnosticArg::expected_target_identity(bray_diagnostics::DiagnosticName::of(
                    &expected,
                )))
                .with_arg(DiagnosticArg::actual_target_identity(bray_diagnostics::DiagnosticName::of(
                    &actual,
                )))
        }
        RuntimeArtifactLoadError::IncompatibleRuntimeAbi { path, expected, actual } => {
            runtime_diagnostic(DiagnosticKind::RuntimeArtifactAbiMismatch)
                .with_arg(DiagnosticArg::artifact_path(path))
                .with_arg(DiagnosticArg::expected_runtime_abi(runtime_abi(expected)))
                .with_arg(DiagnosticArg::actual_runtime_abi(runtime_abi(actual)))
        }
    };

    DiagnosticBag::single(diagnostic)
}

fn runtime_diagnostic(kind: DiagnosticKind) -> Diagnostic {
    Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error)
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::RuntimeArtifactMustBeUsable))
}

fn metadata_problem(error: &RuntimeArtifactMetadataDecodeError) -> DiagnosticRuntimeArtifactProblem {
    match error {
        RuntimeArtifactMetadataDecodeError::SizeLimitExceeded => {
            DiagnosticRuntimeArtifactProblem::MetadataSizeLimitExceeded
        }
        RuntimeArtifactMetadataDecodeError::Malformed(failure) => {
            DiagnosticRuntimeArtifactProblem::MalformedMetadata(DiagnosticDocumentParseKind::from(failure.kind()))
        }
        RuntimeArtifactMetadataDecodeError::UnsupportedFormat => DiagnosticRuntimeArtifactProblem::UnsupportedFormat,
        RuntimeArtifactMetadataDecodeError::InvalidRuntimeIdentity => {
            DiagnosticRuntimeArtifactProblem::InvalidRuntimeIdentity
        }
        RuntimeArtifactMetadataDecodeError::InvalidArtifactIdentity => {
            DiagnosticRuntimeArtifactProblem::InvalidArtifactIdentity
        }
        RuntimeArtifactMetadataDecodeError::InvalidTarget => DiagnosticRuntimeArtifactProblem::InvalidTarget,
        RuntimeArtifactMetadataDecodeError::InvalidPanicAbi => DiagnosticRuntimeArtifactProblem::InvalidPanicAbi,
        RuntimeArtifactMetadataDecodeError::UnknownCapability => DiagnosticRuntimeArtifactProblem::UnknownCapability,
        RuntimeArtifactMetadataDecodeError::UnknownRole => DiagnosticRuntimeArtifactProblem::UnknownRole,
        RuntimeArtifactMetadataDecodeError::UnknownPlatformService => {
            DiagnosticRuntimeArtifactProblem::UnknownPlatformService
        }
        RuntimeArtifactMetadataDecodeError::InvalidRoleSymbol => DiagnosticRuntimeArtifactProblem::InvalidRoleSymbol,
        RuntimeArtifactMetadataDecodeError::UnknownRoleImplementation => {
            DiagnosticRuntimeArtifactProblem::UnknownRoleImplementation
        }
        RuntimeArtifactMetadataDecodeError::UnknownComponentPurpose => {
            DiagnosticRuntimeArtifactProblem::UnknownComponentPurpose
        }
        RuntimeArtifactMetadataDecodeError::InvalidComponentIdentity => {
            DiagnosticRuntimeArtifactProblem::InvalidComponentIdentity
        }
        RuntimeArtifactMetadataDecodeError::InvalidNativeIndexDigest => {
            DiagnosticRuntimeArtifactProblem::InvalidNativeIndexDigest
        }
        RuntimeArtifactMetadataDecodeError::InvalidContract(error) => contract_problem(*error),
        RuntimeArtifactMetadataDecodeError::InvalidMetadata(error) => catalog_problem(error),
    }
}

fn contract_problem(error: RuntimeContractBuildError) -> DiagnosticRuntimeArtifactProblem {
    match error {
        RuntimeContractBuildError::DuplicateRole(role) => {
            DiagnosticRuntimeArtifactProblem::DuplicateContractRole(role.diagnostic_role())
        }
        RuntimeContractBuildError::CompilerOwnedRole(role) => {
            DiagnosticRuntimeArtifactProblem::CompilerOwnedRole(role.diagnostic_role())
        }
        RuntimeContractBuildError::MissingCooperativeExecution => {
            DiagnosticRuntimeArtifactProblem::MissingCooperativeExecution
        }
    }
}

fn catalog_problem(error: &RuntimeArtifactMetadataBuildError) -> DiagnosticRuntimeArtifactProblem {
    match error {
        RuntimeArtifactMetadataBuildError::InvalidNativeIndexFileName => {
            DiagnosticRuntimeArtifactProblem::InvalidNativeIndexFileName
        }
        RuntimeArtifactMetadataBuildError::InvalidNativeIndexes => {
            DiagnosticRuntimeArtifactProblem::InvalidNativeIndexes
        }
        RuntimeArtifactMetadataBuildError::DuplicateComponent(component) => {
            DiagnosticRuntimeArtifactProblem::DuplicateComponent(bray_diagnostics::DiagnosticName::of(&component))
        }
        RuntimeArtifactMetadataBuildError::UnknownComponentRole(role) => {
            DiagnosticRuntimeArtifactProblem::UnknownComponentRole(role.diagnostic_role())
        }
        RuntimeArtifactMetadataBuildError::UnknownComponentCapability(capability) => {
            DiagnosticRuntimeArtifactProblem::UnknownComponentCapability((*capability).into())
        }
        RuntimeArtifactMetadataBuildError::TestRoleInProductComponent(component) => {
            DiagnosticRuntimeArtifactProblem::TestRoleInProductComponent(bray_diagnostics::DiagnosticName::of(
                &component,
            ))
        }
        RuntimeArtifactMetadataBuildError::MissingRoleOwner { purpose, role } => {
            DiagnosticRuntimeArtifactProblem::MissingRoleOwner {
                purpose: diagnostic_purpose(*purpose),
                role: role.diagnostic_role(),
            }
        }
        RuntimeArtifactMetadataBuildError::DuplicateRoleOwner { purpose, role } => {
            DiagnosticRuntimeArtifactProblem::DuplicateRoleOwner {
                purpose: diagnostic_purpose(*purpose),
                role: role.diagnostic_role(),
            }
        }
        RuntimeArtifactMetadataBuildError::MissingCapabilityOwner { purpose, capability } => {
            DiagnosticRuntimeArtifactProblem::MissingCapabilityOwner {
                purpose: diagnostic_purpose(*purpose),
                capability: (*capability).into(),
            }
        }
        RuntimeArtifactMetadataBuildError::DuplicateCapabilityOwner { purpose, capability } => {
            DiagnosticRuntimeArtifactProblem::DuplicateCapabilityOwner {
                purpose: diagnostic_purpose(*purpose),
                capability: (*capability).into(),
            }
        }
        RuntimeArtifactMetadataBuildError::DuplicatePlatformServiceOwner { purpose, .. } => {
            DiagnosticRuntimeArtifactProblem::DuplicatePlatformServiceOwner { purpose: diagnostic_purpose(*purpose) }
        }
    }
}

const fn diagnostic_purpose(purpose: RuntimeArtifactPurpose) -> DiagnosticRuntimeArtifactPurpose {
    match purpose {
        RuntimeArtifactPurpose::Product => DiagnosticRuntimeArtifactPurpose::Product,
        RuntimeArtifactPurpose::TestRunner => DiagnosticRuntimeArtifactPurpose::TestRunner,
    }
}

const fn build_problem(error: RuntimeArtifactBuildError) -> DiagnosticRuntimeArtifactProblem {
    match error {
        RuntimeArtifactBuildError::InvalidNativeTarget => DiagnosticRuntimeArtifactProblem::InvalidNativeTarget,
        RuntimeArtifactBuildError::IncompatibleIndexTarget => DiagnosticRuntimeArtifactProblem::IncompatibleIndexTarget,
    }
}

fn runtime_profile_metadata(
    target: &SelectedTarget,
    profile: &DriverRuntimeProfile,
) -> Result<Option<PathBuf>, DiagnosticBag> {
    let executable = env::current_exe().map_err(|error| {
        DiagnosticBag::single(
            DiagnosticProjectCommandFailure::CurrentExecutable {
                operation: DiagnosticProjectOperation::ToolchainExecutable,
                error: DiagnosticIoErrorKind::from(error.kind()),
            }
            .diagnostic(DiagnosticId::new(0)),
        )
    })?;

    let metadata = executable
        .ancestors()
        .map(|ancestor| {
            ancestor
                .join("runtimes")
                .join(target.profile().identity().as_str())
                .join(profile.as_str())
                .join("bray-runtime.brayrt")
        })
        .find(|path| path.is_file());

    Ok(metadata)
}

fn runtime_abi(version: bray_runtime_interface::RuntimeAbiVersion) -> DiagnosticRuntimeAbiVersion {
    DiagnosticRuntimeAbiVersion::new(version.major(), version.minor())
}

fn unavailable_runtime_profile(target: &SelectedTarget, profile: &DriverRuntimeProfile) -> Diagnostic {
    Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::RequestUnsupportedProductEmission,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::target_triple(DiagnosticName::of(target.profile().identity())))
    .with_arg(DiagnosticArg::unsupported_emission_reason(
        DiagnosticUnsupportedEmissionReason::RuntimeProfileUnavailable(DiagnosticSnippet::of(profile)),
    ))
}

#[cfg(test)]
mod tests {
    use bray_compilation::SelectedTarget;
    use bray_diagnostics::{
        DiagnosticArg, DiagnosticIoErrorKind, DiagnosticKind, DiagnosticRuntimeArtifactProblem,
        DiagnosticRuntimeArtifactPurpose,
    };
    use bray_runtime_interface::{
        RuntimeAbiRole, RuntimeAbiVersion, RuntimeArtifactBuildError, RuntimeArtifactId,
        RuntimeArtifactMetadataBuildError, RuntimeArtifactMetadataDecodeError, RuntimeArtifactPurpose,
        RuntimeCapability, RuntimeContractBuildError,
    };
    use bray_symbols::ProductKind;
    use bray_target::TargetIdentity;
    use bray_tooling::RuntimeArtifactLoadError;

    use super::{resolve_runtime, runtime_load_diagnostics};
    use crate::command::DriverRuntimeSelection;

    #[test]
    fn explicit_missing_runtime_preserves_path_and_io_category() {
        let directory = bray_testing::temporary_directory();
        let metadata = directory.path().join("missing-runtime.brayrt");
        let selection = DriverRuntimeSelection::Artifact(metadata.clone());

        let diagnostics = match resolve_runtime(Some(&selection), &SelectedTarget::baseline(), ProductKind::Executable)
        {
            Ok(_) => panic!("missing runtime metadata must fail"),
            Err(diagnostics) => diagnostics,
        };

        assert_eq!(
            diagnostics.by_kind(DiagnosticKind::RuntimeArtifactMetadataReadFailed).count(),
            1
        );

        assert_eq!(
            diagnostics.by_kind(DiagnosticKind::RequestUnsupportedProductEmission).count(),
            0
        );

        let diagnostic = diagnostics
            .by_kind(DiagnosticKind::RuntimeArtifactMetadataReadFailed)
            .next()
            .unwrap_or_else(|| panic!("missing runtime diagnostic must exist"));

        assert!(diagnostic.args().contains(&DiagnosticArg::artifact_path(metadata)));

        assert!(
            diagnostic
                .args()
                .contains(&DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::NotFound))
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &diagnostics,
            DiagnosticKind::RuntimeArtifactMetadataReadFailed,
        );
    }

    #[test]
    fn invalid_runtime_metadata_preserves_typed_decode_and_build_failures() {
        let path = std::path::PathBuf::from("runtime.brayrt");

        let component = RuntimeArtifactId::try_new("runtime.scheduler")
            .unwrap_or_else(|| panic!("test component identity must be valid"));

        let decode_cases = [
            (
                RuntimeArtifactMetadataDecodeError::Malformed(bray_base::JsonDecodeFailure::from(
                    &serde_json::from_slice::<serde_json::Value>(b"{").expect_err("an unterminated object must fail"),
                )),
                DiagnosticRuntimeArtifactProblem::MalformedMetadata(
                    bray_diagnostics::DiagnosticDocumentParseKind::UnexpectedEnd,
                ),
            ),
            (
                RuntimeArtifactMetadataDecodeError::UnsupportedFormat,
                DiagnosticRuntimeArtifactProblem::UnsupportedFormat,
            ),
            (
                RuntimeArtifactMetadataDecodeError::UnknownCapability,
                DiagnosticRuntimeArtifactProblem::UnknownCapability,
            ),
            (
                RuntimeArtifactMetadataDecodeError::InvalidNativeIndexDigest,
                DiagnosticRuntimeArtifactProblem::InvalidNativeIndexDigest,
            ),
            (
                RuntimeArtifactMetadataDecodeError::InvalidContract(RuntimeContractBuildError::DuplicateRole(
                    RuntimeAbiRole::Wake,
                )),
                DiagnosticRuntimeArtifactProblem::DuplicateContractRole(bray_diagnostics::DiagnosticRuntimeRole::Wake),
            ),
            (
                RuntimeArtifactMetadataDecodeError::InvalidMetadata(
                    RuntimeArtifactMetadataBuildError::DuplicateComponent(component.clone()),
                ),
                DiagnosticRuntimeArtifactProblem::DuplicateComponent(bray_testing::diagnostic_name(
                    "runtime.scheduler",
                )),
            ),
            (
                RuntimeArtifactMetadataDecodeError::InvalidMetadata(
                    RuntimeArtifactMetadataBuildError::MissingCapabilityOwner {
                        purpose: RuntimeArtifactPurpose::TestRunner,
                        capability: RuntimeCapability::Reactor,
                    },
                ),
                DiagnosticRuntimeArtifactProblem::MissingCapabilityOwner {
                    purpose: DiagnosticRuntimeArtifactPurpose::TestRunner,
                    capability: bray_diagnostics::DiagnosticRuntimeCapability::Reactor,
                },
            ),
        ];

        for (source, expected) in decode_cases {
            let diagnostics =
                runtime_load_diagnostics(RuntimeArtifactLoadError::InvalidMetadata { path: path.clone(), source });

            bray_testing::assert_goal_state_diagnostic_kind(
                &diagnostics,
                DiagnosticKind::RuntimeArtifactMetadataInvalid,
            );

            assert_runtime_problem(&diagnostics, expected);
        }

        let build_cases = [
            (
                RuntimeArtifactBuildError::InvalidNativeTarget,
                DiagnosticRuntimeArtifactProblem::InvalidNativeTarget,
            ),
            (
                RuntimeArtifactBuildError::IncompatibleIndexTarget,
                DiagnosticRuntimeArtifactProblem::IncompatibleIndexTarget,
            ),
        ];

        for (source, expected) in build_cases {
            let diagnostics =
                runtime_load_diagnostics(RuntimeArtifactLoadError::InvalidArtifact { path: path.clone(), source });

            assert_runtime_problem(&diagnostics, expected);
        }
    }

    fn assert_runtime_problem(
        diagnostics: &bray_diagnostics::DiagnosticBag,
        expected: DiagnosticRuntimeArtifactProblem,
    ) {
        let diagnostic = diagnostics
            .by_kind(DiagnosticKind::RuntimeArtifactMetadataInvalid)
            .next()
            .unwrap_or_else(|| panic!("invalid runtime metadata diagnostic must exist"));

        assert!(diagnostic.args().contains(&DiagnosticArg::runtime_artifact_problem(expected)));
    }

    #[test]
    fn incompatible_runtime_metadata_preserves_target_and_abi_context() {
        let path = std::path::PathBuf::from("runtime.brayrt");

        let expected_target = TargetIdentity::try_new("x86_64-unknown-linux-gnu")
            .unwrap_or_else(|| panic!("test target identity must be valid"));

        let actual_target = TargetIdentity::try_new("aarch64-unknown-linux-gnu")
            .unwrap_or_else(|| panic!("test target identity must be valid"));

        let target_diagnostics = runtime_load_diagnostics(RuntimeArtifactLoadError::IncompatibleTarget {
            path: path.clone(),
            expected: expected_target,
            actual: actual_target,
        });

        bray_testing::assert_goal_state_diagnostic_kind(
            &target_diagnostics,
            DiagnosticKind::RuntimeArtifactTargetMismatch,
        );

        let abi_diagnostics = runtime_load_diagnostics(RuntimeArtifactLoadError::IncompatibleRuntimeAbi {
            path,
            expected: RuntimeAbiVersion::new(1, 0),
            actual: RuntimeAbiVersion::new(2, 0),
        });

        bray_testing::assert_goal_state_diagnostic_kind(&abi_diagnostics, DiagnosticKind::RuntimeArtifactAbiMismatch);
    }
}
