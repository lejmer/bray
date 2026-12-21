use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArtifactDigest, DiagnosticArtifactDigestAlgorithm, DiagnosticArtifactKind,
    DiagnosticEmissionFailure, DiagnosticExternalToolExit, DiagnosticId, DiagnosticIoErrorKind, DiagnosticKind,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticOutputSink, DiagnosticRuntimeAbiVersion,
    DiagnosticRuntimeArtifactProblem, SeverityKind,
};

use crate::RenderedDiagnosticNoteKind;
use crate::catalog::forbidden_ordinary_diagnostic_term;
use crate::renderer::DiagnosticRenderer;

#[test]
fn required_standard_library_diagnostic_names_the_product_and_recovery() {
    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::NativeProductPreparationFailed,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::actual_product_identity(crate::test_support::name(
        "example.output",
    )))
    .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
        "x86_64-unknown-linux-gnu",
    )))
    .with_arg(DiagnosticArg::native_product_failure_kind(
        bray_diagnostics::DiagnosticNativeProductFailureKind::MissingStandardLibrary,
    ))
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::StandardLibraryDependencyRequired));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert!(rendered.message().contains("example.output"));
    assert!(rendered.message().contains("compiled 'std' package"));

    assert!(rendered.message().contains("no standard-library dependency"));

    assert_eq!(forbidden_ordinary_diagnostic_term(rendered.message()), None);

    let [note] = rendered.notes() else {
        panic!("the missing dependency has one recovery note");
    };

    assert_eq!(note.rendered_kind(), RenderedDiagnosticNoteKind::Help);
    assert!(note.message().contains("standard-library bundle"));
    assert!(note.message().contains("selected target"));
}

#[test]
fn native_artifact_read_failures_identify_output_and_io_cause() {
    let diagnostic = Diagnostic::new(DiagnosticId::new(10), DiagnosticKind::EmissionFailed, SeverityKind::Error)
        .with_arg(DiagnosticArg::actual_product_identity(crate::test_support::name(
            "example.math",
        )))
        .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
            "x86_64-pc-windows-msvc",
        )))
        .with_arg(DiagnosticArg::emission_failure(DiagnosticEmissionFailure::NativeRead {
            path: std::path::PathBuf::from("build/math.lib"),
            kind: bray_diagnostics::DiagnosticIoErrorKind::PermissionDenied,
        }));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert!(rendered.message().contains("example.math"));
    assert!(rendered.message().contains("build/math.lib"));
    assert!(rendered.message().contains("temporary compiler output"));
    assert!(rendered.message().contains("permission denied"));
    assert_eq!(forbidden_ordinary_diagnostic_term(rendered.message()), None);
    assert!(!rendered.message().contains("internal compiler error"));

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(11),
        DiagnosticKind::CodegenArtifactReadFailed,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
        "x86_64-pc-windows-msvc",
    )))
    .with_arg(DiagnosticArg::codegen_backend_identity(crate::test_support::name("llvm")))
    .with_arg(DiagnosticArg::artifact_kind(
        bray_diagnostics::DiagnosticArtifactKind::BackendBitcode,
    ))
    .with_arg(DiagnosticArg::io_error_kind(
        bray_diagnostics::DiagnosticIoErrorKind::PermissionDenied,
    ));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert!(rendered.message().contains("x86_64-pc-windows-msvc"));
    assert!(rendered.message().contains("permission denied"));
    assert!(rendered.message().contains("bitcode"));
    assert!(!rendered.message().contains("LLVM bitcode"));
    assert_eq!(forbidden_ordinary_diagnostic_term(rendered.message()), None);
    assert!(!rendered.message().contains("internal compiler error"));
}

#[test]
fn unsupported_artifacts_read_true_as_errors_and_as_optional_warnings() {
    for severity in [SeverityKind::Error, SeverityKind::Warning] {
        let diagnostic = Diagnostic::new(DiagnosticId::new(12), DiagnosticKind::CodegenUnsupportedArtifact, severity)
            .with_arg(DiagnosticArg::codegen_backend_identity(crate::test_support::name("llvm")))
            .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
                "x86_64-unknown-linux-gnu",
            )))
            .with_arg(DiagnosticArg::artifact_kind(
                bray_diagnostics::DiagnosticArtifactKind::ExecutableModule,
            ));

        let rendered = DiagnosticRenderer::english().render(&diagnostic);

        assert_eq!(
            rendered.message(),
            "native-code generator 'llvm' cannot produce executable module output for target 'x86_64-unknown-linux-gnu'",
            "{severity:?}"
        );
    }
}

#[test]
fn backend_support_program_failures_render_captured_output_as_text() {
    let diagnostic = Diagnostic::new(
        DiagnosticId::new(10),
        DiagnosticKind::CodegenBackendToolExited,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
        "x86_64-pc-windows-msvc",
    )))
    .with_arg(DiagnosticArg::codegen_backend_identity(crate::test_support::name("llvm")))
    .with_arg(DiagnosticArg::file_path("C:/toolchain/opt.exe"))
    .with_arg(DiagnosticArg::external_tool_exit(DiagnosticExternalToolExit::new(
        Some(1),
        &[],
        b"permission denied\n",
    )));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert!(rendered.message().contains("C:/toolchain/opt.exe"));
    assert!(rendered.message().contains("exit code 1"));
    assert!(rendered.message().contains("permission denied"));
    assert!(!rendered.message().contains("[112, 101, 114"));
}

#[test]
fn codegen_limit_failures_name_the_exceeded_quantity_and_value() {
    use bray_diagnostics::{
        DiagnosticArtifactContentProblem, DiagnosticArtifactKind, DiagnosticCodegenLimit, DiagnosticCodegenResource,
        DiagnosticTargetConstraint,
    };

    for (limit, expected) in [
        (
            DiagnosticCodegenLimit::Resource {
                resource: DiagnosticCodegenResource::StaticArrayLength,
                actual: 5_000_000_000,
            },
            "native-code generator 'llvm' cannot compile for target 'x86_64-unknown-linux-gnu': static array length \
             5000000000 exceeds the supported range",
        ),
        (
            DiagnosticCodegenLimit::TargetValue {
                constraint: DiagnosticTargetConstraint::AllocationAlignment,
                actual: 1 << 40,
            },
            "native-code generator 'llvm' cannot compile for target 'x86_64-unknown-linux-gnu': allocation alignment \
             1099511627776 exceeds what the target supports",
        ),
        (
            DiagnosticCodegenLimit::ArtifactContent {
                artifact: DiagnosticArtifactKind::RelocatableObject,
                problem: DiagnosticArtifactContentProblem::LengthExceeded,
            },
            "native-code generator 'llvm' cannot compile for target 'x86_64-unknown-linux-gnu': relocatable object \
             content exceeds the supported artifact length",
        ),
    ] {
        let diagnostic =
            Diagnostic::new(DiagnosticId::new(0), DiagnosticKind::CodegenLimitExceeded, SeverityKind::Error)
                .with_arg(DiagnosticArg::codegen_backend_identity(crate::test_support::name("llvm")))
                .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
                    "x86_64-unknown-linux-gnu",
                )))
                .with_arg(DiagnosticArg::codegen_limit(limit));

        assert_eq!(DiagnosticRenderer::english().render(&diagnostic).message(), expected);
    }
}

#[test]
fn runtime_roles_render_as_catalog_phrases_and_platform_roles_as_spellings() {
    use bray_diagnostics::{
        DiagnosticForeignQueryFailure, DiagnosticForeignQueryReason, DiagnosticNativeProductFailureKind,
        DiagnosticPresentedValue, DiagnosticRuntimeArtifactProblem, DiagnosticRuntimeArtifactPurpose,
        DiagnosticRuntimeRole,
    };

    let ownership = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::RuntimeArtifactMetadataInvalid,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::artifact_path("runtime/bray-runtime.brayrt"))
    .with_arg(DiagnosticArg::runtime_artifact_problem(
        DiagnosticRuntimeArtifactProblem::MissingRoleOwner {
            purpose: DiagnosticRuntimeArtifactPurpose::Product,
            role: DiagnosticRuntimeRole::ExecutionOwnerWorker,
        },
    ));

    assert_eq!(
        DiagnosticRenderer::english().render(&ownership).message(),
        "runtime artifact metadata is invalid: runtime/bray-runtime.brayrt: product runtime surface has no owner for \
         role: current worker ownership check"
    );

    let conflict = DiagnosticForeignQueryFailure::new(DiagnosticForeignQueryReason::ConflictingSourceRoles, [])
        .with_presented_values([
            DiagnosticPresentedValue::RuntimeRole(DiagnosticRuntimeRole::RootCancellationRequest),
            DiagnosticPresentedValue::PlatformRole(crate::test_support::snippet("platform.context.identity")),
        ]);

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::NativeProductPreparationFailed,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::actual_product_identity(crate::test_support::name("example.app")))
    .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
        "x86_64-unknown-linux-gnu",
    )))
    .with_arg(DiagnosticArg::native_product_failure_kind(
        DiagnosticNativeProductFailureKind::EvaluationForeign(conflict),
    ));

    assert_eq!(
        DiagnosticRenderer::english().render(&diagnostic).message(),
        "cannot prepare native product 'example.app' for target 'x86_64-unknown-linux-gnu': the same declaration \
         cannot supply both a runtime role and a platform service. runtime role: root cancellation request. \
         platform role: 'platform.context.identity'"
    );
}

#[test]
fn generator_reports_render_quoted_in_terminal_and_native_product_text() {
    use bray_diagnostics::{
        DiagnosticArtifactKind, DiagnosticForeignText, DiagnosticNativeProductFailureDetail,
        DiagnosticNativeProductFailureKind, DiagnosticPresentedValue,
    };

    let report = DiagnosticForeignText::of(&std::io::Error::other("bitcode writer failed"));

    let terminal = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::CodegenArtifactConstructionFailed,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::codegen_backend_identity(crate::test_support::name("llvm")))
    .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
        "x86_64-unknown-linux-gnu",
    )))
    .with_arg(DiagnosticArg::artifact_kind(DiagnosticArtifactKind::RelocatableObject))
    .with_arg(DiagnosticArg::codegen_backend_report(report.clone()));

    assert_eq!(
        DiagnosticRenderer::english().render(&terminal).message(),
        "native-code generator 'llvm' could not construct relocatable object output for target \
         'x86_64-unknown-linux-gnu' and reported \"bitcode writer failed\""
    );

    let detail = DiagnosticNativeProductFailureDetail::new((), [])
        .with_presented_values([DiagnosticPresentedValue::BackendReport(report)]);

    let native = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::NativeProductPreparationFailed,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::actual_product_identity(crate::test_support::name("example.app")))
    .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
        "x86_64-unknown-linux-gnu",
    )))
    .with_arg(DiagnosticArg::native_product_failure_kind(
        DiagnosticNativeProductFailureKind::CodegenBackendArtifactConstruction(detail),
    ));

    assert_eq!(
        DiagnosticRenderer::english().render(&native).message(),
        "cannot prepare native product 'example.app' for target 'x86_64-unknown-linux-gnu': a requested native \
         artifact could not be constructed. the native-code generator reported \"bitcode writer failed\""
    );
}

#[test]
fn target_causes_render_what_happened_in_terminal_and_native_product_text() {
    use bray_diagnostics::{
        DiagnosticCodegenLimit, DiagnosticNativeProductFailureDetail, DiagnosticNativeProductFailureKind,
        DiagnosticPresentedValue, DiagnosticTargetConstraint,
    };

    for (kind, expected) in [
        (
            DiagnosticKind::CodegenUnsupportedTarget,
            "native-code generator 'llvm' does not support target 'x86_64-unknown-linux-gnu'",
        ),
        (
            DiagnosticKind::CodegenTargetMachineUnavailable,
            "native-code generator 'llvm' could not create a target machine for target 'x86_64-unknown-linux-gnu'",
        ),
    ] {
        let terminal = Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error)
            .with_arg(DiagnosticArg::codegen_backend_identity(crate::test_support::name("llvm")))
            .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
                "x86_64-unknown-linux-gnu",
            )));

        assert_eq!(DiagnosticRenderer::english().render(&terminal).message(), expected);
    }

    let report = bray_diagnostics::DiagnosticForeignText::of(&std::io::Error::other(
        "No available targets are compatible with triple",
    ));

    let unbuilt = Diagnostic::new(DiagnosticId::new(0), DiagnosticKind::CodegenUnbuiltTarget, SeverityKind::Error)
        .with_arg(DiagnosticArg::codegen_backend_identity(crate::test_support::name("llvm")))
        .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
            "x86_64-unknown-linux-gnu",
        )))
        .with_arg(DiagnosticArg::codegen_backend_report(report.clone()));

    assert_eq!(
        DiagnosticRenderer::english().render(&unbuilt).message(),
        "native-code generator 'llvm' was built without support for target 'x86_64-unknown-linux-gnu' and \
         reported \"No available targets are compatible with triple\""
    );

    let unbuilt = DiagnosticNativeProductFailureDetail::new((), [])
        .with_presented_values([DiagnosticPresentedValue::BackendReport(report)]);

    let limit = DiagnosticNativeProductFailureDetail::new((), []).with_presented_values([
        DiagnosticPresentedValue::CodegenLimit(DiagnosticCodegenLimit::TargetValue {
            constraint: DiagnosticTargetConstraint::AllocationAlignment,
            actual: 1 << 40,
        }),
    ]);

    for (kind, expected) in [
        (
            DiagnosticNativeProductFailureKind::CodegenBackendUnsupportedTarget,
            "the native-code generator does not support the selected target",
        ),
        (
            DiagnosticNativeProductFailureKind::CodegenBackendUnbuiltTarget(unbuilt),
            "the native-code generator was built without support for the selected target. the native-code \
             generator reported \"No available targets are compatible with triple\"",
        ),
        (
            DiagnosticNativeProductFailureKind::CodegenBackendTargetMachineUnavailable,
            "the native-code generator could not create a target machine for the selected target",
        ),
        (
            DiagnosticNativeProductFailureKind::CodegenBackendTargetLimit(limit),
            "native code generation cannot compile for the selected target. allocation alignment 1099511627776 \
             exceeds what the target supports",
        ),
    ] {
        let native = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::NativeProductPreparationFailed,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::actual_product_identity(crate::test_support::name("example.app")))
        .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
            "x86_64-unknown-linux-gnu",
        )))
        .with_arg(DiagnosticArg::native_product_failure_kind(kind));

        let rendered = DiagnosticRenderer::english().render(&native);

        assert_eq!(
            rendered.message(),
            format!("cannot prepare native product 'example.app' for target 'x86_64-unknown-linux-gnu': {expected}")
        );
    }
}

#[test]
fn invalid_library_interfaces_name_the_exact_cause() {
    use bray_diagnostics::{
        DiagnosticInterfaceCapacity, DiagnosticInterfaceSemanticTable, DiagnosticInvalidCompilationReason as Reason,
        DiagnosticPackageInterfaceFailure, DiagnosticPresentedValue,
    };

    for (reason, presented_values, expected) in [
        (
            Reason::Capacity(DiagnosticInterfaceCapacity::Declarations),
            vec![DiagnosticPresentedValue::ActualValue(4_294_967_296)],
            "the library interface exceeds the supported number of exported declarations. actual value: 4294967296",
        ),
        (
            Reason::Capacity(DiagnosticInterfaceCapacity::SemanticTable(
                DiagnosticInterfaceSemanticTable::AbiDependency,
            )),
            Vec::new(),
            "the library interface exceeds the supported number of ABI dependencies",
        ),
        (
            Reason::CompilationNotLibrary,
            Vec::new(),
            "the selected compilation does not build a library",
        ),
        (
            Reason::RequestNotLibrary,
            Vec::new(),
            "the request names a product that is not a library",
        ),
        (
            Reason::PackageMismatch,
            Vec::new(),
            "the request names a package other than the compiled package",
        ),
    ] {
        let diagnostic = Diagnostic::new(DiagnosticId::new(0), DiagnosticKind::EmissionFailed, SeverityKind::Error)
            .with_arg(DiagnosticArg::actual_product_identity(crate::test_support::name(
                "example.math",
            )))
            .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
                "x86_64-unknown-linux-gnu",
            )))
            .with_arg(DiagnosticArg::emission_failure(DiagnosticEmissionFailure::PackageInterface(
                DiagnosticPackageInterfaceFailure::InvalidCompilationCause {
                    reason,
                    context: Box::new([]),
                    presented_values: presented_values.into_boxed_slice(),
                },
            )));

        assert_eq!(
            DiagnosticRenderer::english().render(&diagnostic).message(),
            format!("cannot emit product 'example.math' for target 'x86_64-unknown-linux-gnu': {expected}")
        );
    }
}

#[test]
fn runtime_capabilities_and_selection_causes_render_as_phrases() {
    use bray_diagnostics::{
        DiagnosticNativeProductFailureDetail, DiagnosticNativeProductFailureKind as Kind, DiagnosticPresentedValue,
        DiagnosticRuntimeArtifactProblem, DiagnosticRuntimeArtifactPurpose, DiagnosticRuntimeCapability,
        DiagnosticRuntimeRole, DiagnosticRuntimeSelectionReason as Reason,
    };

    let ownership = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::RuntimeArtifactMetadataInvalid,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::artifact_path("runtime/bray-runtime.brayrt"))
    .with_arg(DiagnosticArg::runtime_artifact_problem(
        DiagnosticRuntimeArtifactProblem::MissingCapabilityOwner {
            purpose: DiagnosticRuntimeArtifactPurpose::Product,
            capability: DiagnosticRuntimeCapability::Reactor,
        },
    ));

    assert_eq!(
        DiagnosticRenderer::english().render(&ownership).message(),
        "runtime artifact metadata is invalid: runtime/bray-runtime.brayrt: product runtime surface has no owner for \
         capability: external event reactor"
    );

    for (kind, expected) in [
        (
            Kind::RuntimeSelectionIncompatible(
                DiagnosticNativeProductFailureDetail::new(Reason::MissingCapability, []).with_presented_values([
                    DiagnosticPresentedValue::RuntimeCapability(DiagnosticRuntimeCapability::LocalLanes),
                ]),
            ),
            "the selected runtime lacks a required capability. runtime capability: thread-local task lanes",
        ),
        (
            Kind::RuntimeSelectionIncompatible(DiagnosticNativeProductFailureDetail::new(Reason::TargetMismatch, [])),
            "the selected runtime targets another platform",
        ),
        (
            Kind::RuntimeSelectionIncompatible(
                DiagnosticNativeProductFailureDetail::new(Reason::FrameAbiMismatch, []).with_presented_values([
                    DiagnosticPresentedValue::FrameOperation(bray_diagnostics::DiagnosticFrameOperation::Resume),
                ]),
            ),
            "the selected runtime uses a different task execution interface. task execution operation: task \
             resumption",
        ),
        (
            Kind::CodegenBackendArtifactContentLimit(
                DiagnosticNativeProductFailureDetail::new((), []).with_presented_values([
                    DiagnosticPresentedValue::CodegenLimit(bray_diagnostics::DiagnosticCodegenLimit::ArtifactContent {
                        artifact: bray_diagnostics::DiagnosticArtifactKind::RelocatableObject,
                        problem: bray_diagnostics::DiagnosticArtifactContentProblem::LengthExceeded,
                    }),
                ]),
            ),
            "native code generation cannot produce a requested artifact. relocatable object content exceeds the \
             supported artifact length",
        ),
        (
            Kind::RuntimeSelectionMissingRoleOwner(
                DiagnosticNativeProductFailureDetail::new((), []).with_presented_values([
                    DiagnosticPresentedValue::RuntimeRole(DiagnosticRuntimeRole::SchedulerAdmission),
                ]),
            ),
            "the selected runtime has no owner for a required role. runtime role: scheduler admission",
        ),
    ] {
        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::NativeProductPreparationFailed,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::actual_product_identity(crate::test_support::name("example.app")))
        .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
            "x86_64-unknown-linux-gnu",
        )))
        .with_arg(DiagnosticArg::native_product_failure_kind(kind));

        assert_eq!(
            DiagnosticRenderer::english().render(&diagnostic).message(),
            format!("cannot prepare native product 'example.app' for target 'x86_64-unknown-linux-gnu': {expected}")
        );
    }
}

#[test]
fn renderer_localizes_structured_emission_diagnostics() {
    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::EmissionArtifactWriteFailed,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::artifact_kind(DiagnosticArtifactKind::PackageInterface))
    .with_arg(DiagnosticArg::artifact_ordinal(0))
    .with_arg(DiagnosticArg::output_sink(DiagnosticOutputSink::Memory(
        crate::test_support::snippet("host.output"),
    )))
    .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::Other));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert_eq!(
        rendered.message(),
        "could not write package interface artifact 0 output memory collector 'host.output': other I/O error"
    );
}

#[test]
fn renderer_localizes_artifact_digest_mismatch_context() {
    let expected = DiagnosticArtifactDigest::new(DiagnosticArtifactDigestAlgorithm::Sha256, [0_u8; 32]);

    let actual = DiagnosticArtifactDigest::new(DiagnosticArtifactDigestAlgorithm::Sha256, [1_u8; 32]);

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::EmissionArtifactDigestMismatch,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::artifact_kind(DiagnosticArtifactKind::PackageInterface))
    .with_arg(DiagnosticArg::artifact_ordinal(0))
    .with_arg(DiagnosticArg::expected_artifact_digest(expected))
    .with_arg(DiagnosticArg::actual_artifact_digest(actual));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    let expected = format!(
        "package interface artifact 0 declared digest SHA-256 {}, but content digest was SHA-256 {}",
        "00".repeat(32),
        "01".repeat(32)
    );

    assert_eq!(rendered.message(), expected);
}

#[test]
fn renderer_localizes_standard_library_artifact_and_abi_failures() {
    let length = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::StandardLibraryArtifactLengthMismatch,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::file_path("targets/test/1.0/libstd.a"))
    .with_arg(DiagnosticArg::actual_byte_count(7))
    .with_arg(DiagnosticArg::expected_byte_count(9));

    let abi = Diagnostic::new(
        DiagnosticId::new(1),
        DiagnosticKind::StandardLibraryRuntimeAbiMismatch,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::target_triple(crate::test_support::name("test-target")))
    .with_arg(DiagnosticArg::expected_runtime_abi(DiagnosticRuntimeAbiVersion::new(2, 1)))
    .with_arg(DiagnosticArg::actual_runtime_abi(DiagnosticRuntimeAbiVersion::new(1, 4)));

    let renderer = DiagnosticRenderer::english();

    assert_eq!(
        renderer.render(&length).message(),
        "standard library artifact targets/test/1.0/libstd.a has 7 bytes but expected 9"
    );

    assert_eq!(
        renderer.render(&abi).message(),
        "target 'test-target' requires runtime ABI 2.1 but the standard library provides 1.4"
    );
}

#[test]
fn renderer_localizes_typed_runtime_metadata_failures_and_recovery() {
    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::RuntimeArtifactMetadataInvalid,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::artifact_path("runtime/bray-runtime.brayrt"))
    .with_arg(DiagnosticArg::runtime_artifact_problem(
        DiagnosticRuntimeArtifactProblem::InvalidNativeIndexes,
    ))
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::RuntimeArtifactMustBeUsable));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert_eq!(
        rendered.message(),
        "runtime artifact metadata is invalid: runtime/bray-runtime.brayrt: runtime native indexes do not cover each product category once"
    );

    let [note] = rendered.notes() else {
        panic!("expected one rendered note: {rendered:?}");
    };

    assert_eq!(note.rendered_kind(), RenderedDiagnosticNoteKind::Help);

    assert_eq!(
        note.message(),
        "select a readable runtime artifact built for the selected target and runtime ABI"
    );
}

#[test]
fn renderer_localizes_dependency_interface_context() {
    let diagnostic = Diagnostic::new(DiagnosticId::new(0), DiagnosticKind::InterfaceInvalidMagic, SeverityKind::Error)
        .with_arg(DiagnosticArg::interface_validation_failure(
            bray_diagnostics::DiagnosticInterfaceValidationFailure::InvalidMagic { actual: [0; 8] },
        ))
        .with_note(
            DiagnosticNote::new(DiagnosticNoteKind::InterfaceDependencyContext)
                .with_arg(DiagnosticArg::expected_package_identity(crate::test_support::name(
                    "example.dependency",
                )))
                .with_arg(DiagnosticArg::expected_product_identity(crate::test_support::name("library")))
                .with_arg(DiagnosticArg::artifact_path("dependency.brayi")),
        );

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    let [note] = rendered.notes() else {
        panic!("expected one rendered note: {rendered:?}");
    };

    assert_eq!(note.rendered_kind(), RenderedDiagnosticNoteKind::Note);

    assert_eq!(
        note.message(),
        "while loading package 'example.dependency' product 'library' from dependency.brayi"
    );
}

#[test]
fn contract_integer_capacity_identifies_the_product_and_both_widths() {
    let diagnostic = Diagnostic::new(
        DiagnosticId::new(10),
        DiagnosticKind::NativeProductPreparationFailed,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::actual_product_identity(crate::test_support::name(
        "example.math.app",
    )))
    .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
        "x86_64-pc-windows-msvc",
    )))
    .with_arg(DiagnosticArg::native_product_failure_kind(
        bray_diagnostics::DiagnosticNativeProductFailureKind::CodegenExactIntegerCapacity {
            minimum_bits: 65536,
            maximum_bits: 65535,
        },
    ));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert!(rendered.message().contains("example.math.app"));
    assert!(rendered.message().contains("contract arithmetic"));
    assert!(rendered.message().contains("65536"));
    assert!(rendered.message().contains("65535"));
    assert!(!rendered.message().contains("internal compiler error"));
    assert_eq!(forbidden_ordinary_diagnostic_term(rendered.message()), None);
}

#[test]
fn compiler_capacity_labels_identify_the_affected_source_construct() {
    let span = bray_source::SourceSpan::new(
        bray_source::SourceId::new(0),
        bray_source::TextRange::new(bray_source::TextSize::ZERO, bray_source::TextSize::new(1)),
    );

    let diagnostic = Diagnostic::new(
        DiagnosticId::new(1),
        DiagnosticKind::CheckingCapacityExceeded,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::emission_failure(DiagnosticEmissionFailure::Evaluation(
        bray_diagnostics::DiagnosticEmissionEvaluationFailure::SemanticQuery(
            bray_diagnostics::DiagnosticSemanticQueryFailure::new(
                bray_diagnostics::DiagnosticSemanticQueryReason::CapacityExceeded(
                    bray_diagnostics::DiagnosticSemanticData::GenericConstraint,
                ),
                [],
            ),
        ),
    )))
    .with_label(bray_diagnostics::DiagnosticLabel::primary(
        bray_diagnostics::DiagnosticLabelKind::CompilerCapacityExceeded,
        span,
    ));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert_eq!(rendered.labels().len(), 1);

    assert_eq!(
        rendered.labels()[0].message(),
        "this construct exceeds the supported compiler limit"
    );

    assert_eq!(
        rendered.message(),
        "this construct exceeds the supported number of generic constraints"
    );

    assert_eq!(forbidden_ordinary_diagnostic_term(rendered.message()), None);
    assert!(!rendered.message().contains("internal compiler error"));
}

#[test]
fn runtime_role_abi_failure_preserves_the_rejected_entry_and_signature_context() {
    use bray_diagnostics::{
        DiagnosticNativeProductFailureDetail, DiagnosticNativeProductFailureKind, DiagnosticPresentedValue,
        DiagnosticRuntimeRoleSourceReason,
    };

    for (reason, expected) in [
        (
            DiagnosticRuntimeRoleSourceReason::Binding,
            "a runtime role source signature does not match the required native ABI",
        ),
        (
            DiagnosticRuntimeRoleSourceReason::Contract,
            "a runtime role source function does not satisfy its entry contract",
        ),
    ] {
        let detail = DiagnosticNativeProductFailureDetail::new(reason, []).with_presented_values([
            DiagnosticPresentedValue::RuntimeRole(bray_diagnostics::DiagnosticRuntimeRole::SchedulerAdmission),
            DiagnosticPresentedValue::ExpectedPanicReportContext(false),
            DiagnosticPresentedValue::ActualPanicReportContext(true),
        ]);

        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::NativeProductPreparationFailed,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::actual_product_identity(crate::test_support::name(
            "example.runtime",
        )))
        .with_arg(DiagnosticArg::target_triple(crate::test_support::name(
            "x86_64-unknown-linux-gnu",
        )))
        .with_arg(DiagnosticArg::native_product_failure_kind(
            DiagnosticNativeProductFailureKind::CodegenInvalidAbiMapping(Some(detail)),
        ));

        let rendered = DiagnosticRenderer::english().render(&diagnostic);

        assert_eq!(
            rendered.message(),
            format!(
                "cannot prepare native product 'example.runtime' for target 'x86_64-unknown-linux-gnu': {expected}. \
                 runtime role: scheduler admission. expected panic report context: false. actual panic report \
                 context: true"
            )
        );
    }
}

#[test]
fn executable_template_failures_name_their_field_and_values() {
    use bray_diagnostics::{
        DiagnosticExecutableTemplateField as Field, DiagnosticInterfaceMalformedCause as Cause,
        DiagnosticInterfaceValidationContext as Context, DiagnosticInterfaceValidationFailure as Failure,
        DiagnosticInterfaceValidationField,
    };

    let malformed = |cause| Failure::Malformed { context: Context::ExecutableTemplate, cause };
    let field = DiagnosticInterfaceValidationField::ExecutableTemplate;

    let cases = [
        (
            malformed(Cause::InvalidDiscriminant { field: field(Field::BinaryOperator), actual: 21 }),
            "executable template has unknown binary operator value 21",
        ),
        (
            malformed(Cause::ValueMismatch {
                field: field(Field::FormatVersion),
                expected: 1,
                actual: 2,
            }),
            "executable template has format version value 2, but 1 is required",
        ),
        (
            malformed(Cause::InvalidReference {
                field: DiagnosticInterfaceValidationField::Type,
                index: 40,
                available: 12,
            }),
            "executable template has type reference 40, but only 12 entries are available",
        ),
        (
            malformed(Cause::InvalidReference {
                field: DiagnosticInterfaceValidationField::Type,
                index: 4,
                available: 1,
            }),
            "executable template has type reference 4, but only 1 entry is available",
        ),
        (
            malformed(Cause::InvalidReference {
                field: DiagnosticInterfaceValidationField::Type,
                index: 0,
                available: 0,
            }),
            "executable template has type reference 0, but no entries are available",
        ),
        (
            malformed(Cause::PositionPastSequence {
                field: field(Field::InlineAssemblyRuntimeInputPosition),
                position: 2,
                count: 2,
            }),
            "executable template has inline assembly runtime input position 2, which is past the 2 positions in its \
             sequence",
        ),
        (
            malformed(Cause::UndeclaredReference {
                field: DiagnosticInterfaceValidationField::Type,
                index: 40,
            }),
            "executable template has undeclared type reference 40",
        ),
        (
            malformed(Cause::Unsupported { field: field(Field::TextValue) }),
            "executable template has unsupported text value",
        ),
        (
            malformed(Cause::Unsupported { field: field(Field::CleanupEntryBlock) }),
            "executable template has unsupported cleanup block as its entry block",
        ),
        (
            malformed(Cause::OrderingViolation {
                field: field(Field::PanicSourceRange),
                previous: 10,
                actual: 7,
            }),
            "executable template has out-of-order panic source range values 10 then 7",
        ),
        (
            malformed(Cause::MissingAt { field: field(Field::OperationOwner), index: 3 }),
            "executable template is missing required operation owner at index 3",
        ),
        (
            malformed(Cause::InvalidValueAt { field: field(Field::BlockParameter), index: 3 }),
            "executable template has invalid block parameter at index 3",
        ),
        (
            malformed(Cause::ValueMismatch {
                field: field(Field::FrameDescriptorRuntimeMajorVersion),
                expected: 1,
                actual: 2,
            }),
            "executable template has protected frame layout runtime ABI major version value 2, but 1 is required",
        ),
        (
            malformed(Cause::NumericOverflow {
                field: field(Field::InlineAssemblyOperandCount),
                value: 300,
                target: bray_diagnostics::DiagnosticInterfaceIntegerTarget::U16,
            }),
            "executable template has inline assembly operand count value 300, which does not fit a 16-bit unsigned integer",
        ),
        (
            malformed(Cause::InvalidSemanticValue {
                field: field(Field::SemanticValue),
                defect: bray_diagnostics::DiagnosticSemanticValueDefect::EmptySymbolName,
            }),
            "executable template has semantic value with an empty symbol name",
        ),
        (
            malformed(Cause::UnitRule {
                rule: bray_diagnostics::DiagnosticMirValidationRule::CleanupTargetEntry,
                site: bray_diagnostics::DiagnosticMirValidationSite::Unit,
                subject: None,
            }),
            "executable template declares a cleanup continuation that starts at the entry block",
        ),
        (
            malformed(Cause::UnitRule {
                rule: bray_diagnostics::DiagnosticMirValidationRule::EdgeArgumentType,
                site: bray_diagnostics::DiagnosticMirValidationSite::BlockEnd(3),
                subject: Some(bray_diagnostics::DiagnosticMirValidationSubject::Block(7)),
            }),
            "executable template passes an argument whose type differs from the target block's parameter type, \
             at the end of block 3, concerning block 7",
        ),
        (
            malformed(Cause::UnitRule {
                rule: bray_diagnostics::DiagnosticMirValidationRule::UnknownValue,
                site: bray_diagnostics::DiagnosticMirValidationSite::Block(2),
                subject: Some(bray_diagnostics::DiagnosticMirValidationSubject::Value(9)),
            }),
            "executable template refers to a value that does not exist, in block 2, concerning value 9",
        ),
        (
            malformed(Cause::UnitRule {
                rule: bray_diagnostics::DiagnosticMirValidationRule::MemoryOperandType,
                site: bray_diagnostics::DiagnosticMirValidationSite::Operation(5),
                subject: Some(bray_diagnostics::DiagnosticMirValidationSubject::Operand(1)),
            }),
            "executable template gives a memory operation an operand whose type differs from the declared type, \
             at operation 5, concerning operand 1",
        ),
        (
            malformed(Cause::UnitRule {
                rule: bray_diagnostics::DiagnosticMirValidationRule::ValueOriginOperation,
                site: bray_diagnostics::DiagnosticMirValidationSite::Value(6),
                subject: Some(bray_diagnostics::DiagnosticMirValidationSubject::Operation(2)),
            }),
            "executable template defines a value by an operation that produces a different value, \
             in the definition of value 6, concerning operation 2",
        ),
        (
            malformed(Cause::UnitRule {
                rule: bray_diagnostics::DiagnosticMirValidationRule::FrameCompletionDuplicate,
                site: bray_diagnostics::DiagnosticMirValidationSite::Storage(3),
                subject: None,
            }),
            "executable template declares more than one frame completion storage, in the declaration of storage 3",
        ),
        (
            malformed(Cause::UnitRule {
                rule: bray_diagnostics::DiagnosticMirValidationRule::UnknownBlock,
                site: bray_diagnostics::DiagnosticMirValidationSite::FrameState(2),
                subject: Some(bray_diagnostics::DiagnosticMirValidationSubject::Block(40)),
            }),
            "executable template refers to a block that does not exist, in frame state 2, concerning block 40",
        ),
        (
            malformed(Cause::UnitRule {
                rule: bray_diagnostics::DiagnosticMirValidationRule::HostEntryOutOfOrder,
                site: bray_diagnostics::DiagnosticMirValidationSite::Operation(7),
                subject: Some(bray_diagnostics::DiagnosticMirValidationSubject::HostEntry(1)),
            }),
            "executable template runs a host entry step out of order, at operation 7, concerning host entry 1",
        ),
        (
            malformed(Cause::UnitRule {
                rule: bray_diagnostics::DiagnosticMirValidationRule::UnknownStorage,
                site: bray_diagnostics::DiagnosticMirValidationSite::Unit,
                subject: Some(bray_diagnostics::DiagnosticMirValidationSubject::Storage(4)),
            }),
            "executable template refers to a storage that does not exist, concerning storage 4",
        ),
        (
            malformed(Cause::UnitRule {
                rule: bray_diagnostics::DiagnosticMirValidationRule::SwitchCaseDuplicate,
                site: bray_diagnostics::DiagnosticMirValidationSite::BlockEnd(1),
                subject: Some(bray_diagnostics::DiagnosticMirValidationSubject::Case(2)),
            }),
            "executable template switches on two cases with the same value, at the end of block 1, concerning case 2",
        ),
        (
            malformed(Cause::UnitRule {
                rule: bray_diagnostics::DiagnosticMirValidationRule::UnknownFrameState,
                site: bray_diagnostics::DiagnosticMirValidationSite::Operation(0),
                subject: Some(bray_diagnostics::DiagnosticMirValidationSubject::FrameState(5)),
            }),
            "executable template refers to a frame state that its protected frame layout does not declare, \
             at operation 0, concerning frame state 5",
        ),
        (
            malformed(Cause::InvalidDiscriminant { field: field(Field::Operation), actual: 99 }),
            "executable template has unknown operation kind value 99",
        ),
        (
            malformed(Cause::ExecutableTemplateRule {
                rule: bray_diagnostics::DiagnosticExecutableTemplateRule::InlineAssemblyConstraintKind,
                subject: Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::Operand(2)),
            }),
            "executable template gives an inline assembly operand a constraint of another kind than the operand, \
             concerning operand 2",
        ),
        (
            Failure::Truncated {
                context: Context::ExecutableTemplate,
                field: field(Field::BlockKind),
                offset: 8,
                expected_length: 1,
                actual_length: 0,
            },
            "executable template ends while reading block kind at byte 8: 1 byte is required, but none remain",
        ),
        (
            Failure::TrailingBytes {
                context: Context::ExecutableTemplate,
                offset: 8,
                count: 1,
            },
            "executable template has 1 trailing byte starting at byte 8",
        ),
        (
            Failure::Malformed {
                context: Context::Artifact,
                cause: Cause::TargetPropertyValueKind {
                    property: "target.pointer.BITS",
                    expected: bray_diagnostics::DiagnosticTargetPredicateValueKind::UnsignedInteger,
                    actual: bray_diagnostics::DiagnosticTargetPredicateValueKind::Boolean,
                },
            },
            "package interface gives target property 'target.pointer.BITS' a Boolean value, but that property \
             takes an unsigned integer",
        ),
        (
            malformed(Cause::ExecutableTemplateRule {
                rule: bray_diagnostics::DiagnosticExecutableTemplateRule::BlockParameterFromOperation,
                subject: Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::Value(3)),
            }),
            "executable template lists a value that an operation produces as a block parameter, concerning value 3",
        ),
        (
            Failure::Malformed {
                context: Context::Section(bray_diagnostics::DiagnosticInterfaceSection::Dependencies),
                cause: Cause::SectionMissing,
            },
            "package-interface dependencies section is missing from the artifact",
        ),
        (
            Failure::InvalidPackageVersion { context: Context::Artifact, text: "1.02".into() },
            "package interface has package version '1.02', which is not a semantic version",
        ),
        (
            Failure::Truncated {
                context: Context::ExecutableTemplate,
                field: DiagnosticInterfaceValidationField::RuntimeAbiVersion,
                offset: 2,
                expected_length: 2,
                actual_length: 1,
            },
            "executable template ends while reading runtime ABI version at byte 2: 2 bytes are required, but 1 remains",
        ),
        (
            Failure::ExecutableTemplateTargetMismatch { expected: [0x11; 32], actual: [0x22; 32] },
            "executable template was lowered for target contract 0x2222222222222222222222222222222222222222222222222222222222222222, but target contract 0x1111111111111111111111111111111111111111111111111111111111111111 is required",
        ),
    ];

    for (failure, expected) in cases {
        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::InterfaceValidationFailed,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::interface_validation_failure(failure));

        assert_eq!(DiagnosticRenderer::english().render(&diagnostic).message(), expected);
    }
}

#[test]
fn every_interface_validation_field_renders_as_an_english_phrase() {
    use bray_diagnostics::{
        DiagnosticExecutableTemplateField, DiagnosticInterfaceMalformedCause, DiagnosticInterfaceValidationContext,
        DiagnosticInterfaceValidationFailure, DiagnosticInterfaceValidationField,
    };

    let fields = DiagnosticInterfaceValidationField::INTERFACE_FIELDS.iter().copied().chain(
        DiagnosticExecutableTemplateField::ALL
            .iter()
            .map(|&field| DiagnosticInterfaceValidationField::ExecutableTemplate(field)),
    );

    let mut phrases = std::collections::BTreeMap::new();
    let mut keys = std::collections::BTreeMap::new();

    for field in fields {
        let failure = DiagnosticInterfaceValidationFailure::Malformed {
            context: DiagnosticInterfaceValidationContext::ExecutableTemplate,
            cause: DiagnosticInterfaceMalformedCause::Missing { field },
        };

        let diagnostic = Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::InterfaceValidationFailed,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::interface_validation_failure(failure));

        let message = DiagnosticRenderer::english().render(&diagnostic).message().to_owned();

        let phrase = message
            .strip_prefix("executable template is missing required ")
            .unwrap_or_else(|| panic!("field {field:?} must render in the missing-field sentence: {message}"));

        assert!(!phrase.trim().is_empty(), "field {field:?} renders no phrase");

        assert_eq!(
            phrases.insert(phrase.to_owned(), field),
            None,
            "field {field:?} repeats the phrase {phrase}"
        );

        assert_eq!(keys.insert(field.as_str(), field), None, "field {field:?} repeats its JSON key");
        assert!(!phrase.contains('_'), "field {field:?} renders its machine key: {phrase}");
    }
}

#[test]
fn output_failures_read_as_sentences_with_each_sink_kind() {
    let output = |kind, sink| {
        Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error)
            .with_arg(DiagnosticArg::artifact_kind(DiagnosticArtifactKind::Executable))
            .with_arg(DiagnosticArg::artifact_ordinal(0))
            .with_arg(DiagnosticArg::output_sink(sink))
            .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::Other))
    };

    let published = || DiagnosticOutputSink::Filesystem("out/application".into());

    let cases = [
        (
            output(
                DiagnosticKind::EmissionArtifactFlushFailed,
                DiagnosticOutputSink::Stream(crate::test_support::snippet("host.stream")),
            ),
            "could not flush executable artifact 0 output stream 'host.stream': other I/O error",
        ),
        (
            output(DiagnosticKind::EmissionManagedPublicationUnsupported, published()),
            "executable artifact 0 targets filesystem output out/application, which does not support atomic managed product publication",
        ),
        (
            output(DiagnosticKind::EmissionGenerationCollision, published()),
            "executable artifact 0 conflicts with different content at out/application",
        ),
        (
            output(DiagnosticKind::EmissionGenerationManifestInvalid, published()),
            "managed generation manifest for executable artifact 0 is invalid at out/application",
        ),
    ];

    for (diagnostic, expected) in cases {
        assert_eq!(DiagnosticRenderer::english().render(&diagnostic).message(), expected);
    }
}
