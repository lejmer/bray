use std::io;
use std::path::Path;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArtifactKind, DiagnosticIoErrorKind, DiagnosticKind, SeverityKind,
};

pub(super) fn artifact_write_failure(artifact: DiagnosticArtifactKind, path: &Path, kind: io::ErrorKind) -> Diagnostic {
    Diagnostic::new(DiagnosticKind::PackageArtifactWriteFailed, SeverityKind::Error)
        .with_arg(DiagnosticArg::artifact_kind(artifact))
        .with_arg(DiagnosticArg::file_path(path))
        .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(kind)))
}
