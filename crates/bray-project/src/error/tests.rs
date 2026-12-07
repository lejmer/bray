use std::io::ErrorKind;
use std::path::PathBuf;

use bray_diagnostics::{DiagnosticBag, DiagnosticDocumentParseKind, DiagnosticId, DiagnosticKind};

use super::ProjectLoadError;

#[test]
fn project_load_errors_preserve_their_diagnostic_categories() {
    let manifest = PathBuf::from("bray-workspace.json");

    let read = diagnostic_bag(ProjectLoadError::ReadManifest { path: manifest.clone(), kind: ErrorKind::NotFound });

    bray_testing::assert_goal_state_diagnostic_kind(&read, DiagnosticKind::ProjectManifestReadFailed);

    let parse = diagnostic_bag(ProjectLoadError::ParseManifest {
        path: manifest.clone(),
        kind: DiagnosticDocumentParseKind::Syntax,
        line: 1,
        column: 2,
    });

    bray_testing::assert_goal_state_diagnostic_kind(&parse, DiagnosticKind::ProjectManifestParseFailed);
}

#[test]
fn manifest_parse_failures_always_name_their_position() {
    let path = PathBuf::from("bray-workspace.json");

    let sources = [
        ("{", DiagnosticDocumentParseKind::UnexpectedEnd),
        ("{\"format\": 1,,}", DiagnosticDocumentParseKind::Syntax),
        ("{\"format\": \"one\"}", DiagnosticDocumentParseKind::Schema),
        ("{\"format\": 1}", DiagnosticDocumentParseKind::Schema),
        (
            "{\"format\": 1, \"output_root\": \"out\", \"targets\": [], \"packages\": [], \"extra\": 0}",
            DiagnosticDocumentParseKind::Schema,
        ),
        ("{\"format\": 1}\n{}", DiagnosticDocumentParseKind::Syntax),
    ];

    for (source, expected) in sources {
        let error = crate::canonicalize_workspace_manifest(source, &path)
            .expect_err("malformed manifest text must fail to decode");

        let ProjectLoadError::ParseManifest { kind, line, .. } = &error else {
            panic!("{source:?} must fail to parse: {error:?}");
        };

        assert_eq!(*kind, expected, "{source:?}");
        assert!(*line > 0, "{source:?}");

        bray_testing::assert_goal_state_diagnostic_kind(
            &diagnostic_bag(error),
            DiagnosticKind::ProjectManifestParseFailed,
        );
    }
}

fn diagnostic_bag(error: ProjectLoadError) -> DiagnosticBag {
    DiagnosticBag::single(error.into_diagnostic(DiagnosticId::new(0)))
}

#[test]
fn generator_load_failures_preserve_their_execution_cause() {
    let diagnostics = diagnostic_bag(ProjectLoadError::Generator {
        path: PathBuf::from("bray-package.json"),
        generator: crate::GeneratorIdentity {
            package: bray_symbols::PackageIdentity::try_new("sample").expect("fixture package identity must be valid"),
            name: std::sync::Arc::from("bindings"),
        },
        failure: bray_diagnostics::DiagnosticProjectGeneratorFailure::ExecutionFailed { code: Some(7) },
    });

    bray_testing::assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::ProjectGeneratorFailed);
}
