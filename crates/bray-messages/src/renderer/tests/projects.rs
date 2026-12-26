use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticNote, DiagnosticNoteKind, DiagnosticProjectManifestField,
    DiagnosticTargetPredicateValueKind, DiagnosticUnavailableCpu, SeverityKind,
};

use crate::RenderedDiagnosticNoteKind;
use crate::renderer::DiagnosticRenderer;

#[test]
fn renderer_explains_valid_project_initialization_identities() {
    let diagnostic = Diagnostic::new(DiagnosticKind::ProjectInitializationIdentityInvalid, SeverityKind::Error)
        .with_arg(DiagnosticArg::referenced_name(crate::test_support::name("Invalid Package")))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::PackageIdentityMustBeValid));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert_eq!(rendered.message(), "cannot use 'Invalid Package' as a Bray package identity");

    let [note] = rendered.notes() else {
        panic!("expected package identity help: {rendered:?}");
    };

    assert_eq!(note.rendered_kind(), RenderedDiagnosticNoteKind::Help);

    assert_eq!(
        note.message(),
        concat!(
            "use a non-reserved lowercase name or dot-separated names, starting each name ",
            "with a letter and using only letters, digits, underscores, or hyphens",
        )
    );
}

#[test]
fn renderer_preserves_both_target_predicate_failure_shapes() {
    let unknown = Diagnostic::new(
        DiagnosticKind::ProjectManifestUnknownTargetPredicateProperty,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::file_path("bray-package.json"))
    .with_arg(DiagnosticArg::project_manifest_field(
        DiagnosticProjectManifestField::TargetPredicate,
    ))
    .with_arg(DiagnosticArg::referenced_name(crate::test_support::name("target.unknown")));

    let mismatch = Diagnostic::new(
        DiagnosticKind::ProjectManifestTargetPredicateValueKindMismatch,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::file_path("bray-package.json"))
    .with_arg(DiagnosticArg::project_manifest_field(
        DiagnosticProjectManifestField::TargetPredicate,
    ))
    .with_arg(DiagnosticArg::referenced_name(crate::test_support::name("target.pointer.BITS")))
    .with_arg(DiagnosticArg::expected_target_predicate_value_kind(
        DiagnosticTargetPredicateValueKind::UnsignedInteger,
    ))
    .with_arg(DiagnosticArg::actual_target_predicate_value_kind(
        DiagnosticTargetPredicateValueKind::String,
    ));

    let renderer = DiagnosticRenderer::english();

    assert_eq!(
        renderer.render(&unknown).message(),
        "target predicate property 'target.unknown' is not defined for target predicate in bray-package.json"
    );

    assert_eq!(
        renderer.render(&mismatch).message(),
        "target predicate property 'target.pointer.BITS' in target predicate of bray-package.json accepts unsigned integer values, but received a string value"
    );
}

#[test]
fn unavailable_cpus_name_the_choices_of_the_target() {
    let diagnostic = Diagnostic::new(DiagnosticKind::ProjectManifestUnknownCpu, SeverityKind::Error)
        .with_arg(DiagnosticArg::file_path("bray-workspace.json"))
        .with_arg(DiagnosticArg::unavailable_cpu(DiagnosticUnavailableCpu {
            cpu: crate::test_support::snippet("native"),
            target: crate::test_support::name("x86_64-unknown-linux-gnu"),
            available: ["x86-64", "x86-64-v2"].map(crate::test_support::name).into(),
        }));

    assert_eq!(
        DiagnosticRenderer::english().render(&diagnostic).message(),
        "bray-workspace.json: CPU 'native' is not available for target 'x86_64-unknown-linux-gnu'. Select one of these CPUs: 'x86-64', 'x86-64-v2'"
    );
}

#[test]
fn test_host_file_failures_preserve_the_path_and_specific_cause() {
    use bray_diagnostics::DiagnosticProjectCommandFailure as Failure;

    for (failure, expected) in [
        (
            Failure::DuplicateTestCatalogEntry {
                path: "tests.braytest".into(),
                identity: crate::test_support::name("sample/tests::checks.works"),
            },
            "test 'sample/tests::checks.works' appears more than once in the test product data at tests.braytest",
        ),
        (
            Failure::TestCatalogResultMismatch {
                path: "tests.braytest".into(),
                identity: crate::test_support::name("sample/tests::checks.works"),
            },
            "test 'sample/tests::checks.works' has a result type that disagrees with its recoverable error type in the test product data at tests.braytest",
        ),
        (
            Failure::MalformedTestCatalog {
                path: "tests.braytest".into(),
                failure: bray_diagnostics::DiagnosticTestProtocolMalformed {
                    context: bray_diagnostics::DiagnosticTestProtocolContext::CatalogEntry { index: 3 },
                    cause: bray_diagnostics::DiagnosticTestProtocolMalformedCause::Empty {
                        field: bray_diagnostics::DiagnosticTestProtocolField::TestName,
                    },
                },
            },
            "entry 3 of the test catalog at tests.braytest has an empty test name",
        ),
        (
            Failure::UnsupportedTestCatalogVersion {
                path: "tests.braytest".into(),
                actual: 2,
                supported: 1,
            },
            "the test catalog at tests.braytest uses format version 2, but this compiler supports version 1",
        ),
        (
            Failure::TestCatalogCapacityExceeded {
                path: "tests.braytest".into(),
                limit: bray_diagnostics::DiagnosticTestProtocolLimitExceeded {
                    context: bray_diagnostics::DiagnosticTestProtocolContext::Record,
                    limit: bray_diagnostics::DiagnosticTestProtocolLimit::Items(
                        bray_diagnostics::DiagnosticTestProtocolField::Entries,
                    ),
                    actual: 1_000_001,
                    maximum: 1_000_000,
                },
            },
            "the test catalog at tests.braytest has an entry list with 1000001 items, but at most 1000000 are supported",
        ),
        (
            Failure::TestHostChanged { path: "tests.exe".into() },
            "the test host file at tests.exe changed before execution",
        ),
    ] {
        let diagnostic = failure.diagnostic();

        assert_eq!(
            DiagnosticRenderer::english().render(&diagnostic).message(),
            format!("project command failed: {expected}")
        );
    }
}

#[test]
fn generator_failures_identify_the_generator_and_preserve_each_specific_cause() {
    use bray_diagnostics::{DiagnosticIoErrorKind, DiagnosticProjectGeneratorFailure as Failure};

    for (failure, expected) in [
        (
            Failure::UnknownReference {
                name: crate::test_support::snippet("bindings/types.bray"),
            },
            "'bindings/types.bray' does not name a declared generator or output",
        ),
        (
            Failure::ToolNotExecutable {
                tool: crate::test_support::name("sample/tool/native"),
            },
            "tool 'sample/tool/native' must name a declared executable product with executable output",
        ),
        (
            Failure::ToolTargetMismatch {
                target: crate::test_support::name("other"),
                host_target: Some(crate::test_support::name("x86_64-unknown-linux-gnu")),
            },
            "tool target 'other' does not match compiler host target 'x86_64-unknown-linux-gnu'",
        ),
        (
            Failure::ToolTargetMismatch {
                target: crate::test_support::name("other"),
                host_target: None,
            },
            "the compiler host cannot execute tool target 'other'",
        ),
        (
            Failure::InvalidEnvironment { name: crate::test_support::snippet("BAD=NAME") },
            "environment variable 'BAD=NAME' has a name or value that cannot be passed to a process",
        ),
        (
            Failure::OutputCollision { path: crate::test_support::snippet("types.bray") },
            "output 'types.bray' collides with another declared or written output",
        ),
        (
            Failure::InvalidOutput {
                path: crate::test_support::snippet("../types.bray"),
            },
            "output '../types.bray' must be a portable relative file path with the exact .bray extension",
        ),
        (
            Failure::UndeclaredOutput { path: crate::test_support::snippet("extra.bray") },
            "output 'extra.bray' is not declared",
        ),
        (
            Failure::MissingOutput { path: crate::test_support::snippet("types.bray") },
            "declared output 'types.bray' was not produced",
        ),
        (
            Failure::NonUtf8Output {
                path: crate::test_support::snippet("types.bray"),
                byte_offset: 3,
            },
            "output 'types.bray' is not UTF-8 source text: invalid byte at offset 3",
        ),
        (
            Failure::InputNotRegular { path: crate::test_support::snippet("schema.json") },
            "input 'schema.json' must be a regular file beneath its package with no symbolic links",
        ),
        (
            Failure::InputIo {
                path: crate::test_support::snippet("schema.json"),
                kind: DiagnosticIoErrorKind::NotFound,
            },
            "cannot read input 'schema.json': not found",
        ),
        (
            Failure::DependencyCycle,
            "product, host-tool, and generated-source dependencies form a cycle",
        ),
        (Failure::ExecutorUnavailable, "the host has not supplied a sandbox executor"),
        (
            Failure::ToolUnavailable {
                tool: crate::test_support::name("sample/tool/native"),
            },
            "the host has not supplied the exact tool artifact 'sample/tool/native'",
        ),
        (Failure::Cancelled, "generation was cancelled before publication"),
        (
            Failure::SandboxUnavailable,
            "the executor cannot enforce the required filesystem and network isolation",
        ),
        (
            Failure::AccessDenied { resource: crate::test_support::snippet("network") },
            "the sandbox denied access to 'network'",
        ),
        (Failure::ExecutionFailed { code: Some(7) }, "the generator exited with code 7"),
        (
            Failure::ExecutionFailed { code: None },
            "the generator was terminated without an exit code",
        ),
        (
            Failure::ExecutorIo { kind: DiagnosticIoErrorKind::NotFound },
            "the sandbox executor failed: not found",
        ),
    ] {
        let diagnostic = Diagnostic::new(DiagnosticKind::ProjectGeneratorFailed, SeverityKind::Error)
            .with_arg(DiagnosticArg::file_path("bray-package.json"))
            .with_arg(DiagnosticArg::referenced_name(crate::test_support::name("sample/bindings")))
            .with_arg(DiagnosticArg::project_generator_failure(failure));

        assert_eq!(
            DiagnosticRenderer::english().render(&diagnostic).message(),
            format!("source generator 'sample/bindings' in bray-package.json failed: {expected}")
        );
    }
}
