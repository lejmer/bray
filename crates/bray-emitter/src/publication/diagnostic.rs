use std::io;

use bray_codegen::ArtifactDigest;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticIoErrorKind, DiagnosticKind, SeverityKind,
};

use crate::{ArtifactId, EmissionFailure, EmissionOutcome, EmittedArtifactSet, OutputSink};

pub(super) struct PublicationDiagnostics {
    pending: Vec<PendingDiagnostic>,
}

impl PublicationDiagnostics {
    pub(super) const fn new() -> Self {
        Self { pending: Vec::new() }
    }

    pub(super) fn warning(&mut self, error: PublicationError) {
        self.pending.push(PendingDiagnostic { error, severity: SeverityKind::Warning });
    }

    pub(super) fn failed(mut self, artifacts: EmittedArtifactSet, error: PublicationError) -> EmissionOutcome {
        // Failed outcomes retain the Arc-backed artifact identity after diagnostics consume error.
        let artifact = error.artifact().clone();
        let failure = error.failure().with_artifact(artifact);

        self.pending.push(PendingDiagnostic { error, severity: SeverityKind::Error });

        EmissionOutcome::failed(failure, artifacts, self.into_bag())
    }

    pub(super) fn cancelled(self, artifacts: EmittedArtifactSet) -> EmissionOutcome {
        EmissionOutcome::cancelled(artifacts, self.into_bag())
    }

    pub(super) fn into_bag(mut self) -> DiagnosticBag {
        self.pending
            .sort_by(|left, right| left.error.artifact().cmp(right.error.artifact()));

        let mut bag = DiagnosticBag::with_capacity(self.pending.len());
        let mut next_id = 0_u32;

        for pending in self.pending {
            let id = DiagnosticId::new(next_id);

            let (_, diagnostic) = pending.error.into_diagnostic(id, pending.severity);

            bag.add(diagnostic);

            if let Some(id) = next_id.checked_add(1) {
                next_id = id;
            }
        }

        bag
    }
}

struct PendingDiagnostic {
    error: PublicationError,
    severity: SeverityKind,
}

#[derive(Debug)]
pub(super) struct PublicationError {
    artifact: ArtifactId,
    kind: PublicationErrorKind,
}

impl PublicationError {
    pub(super) const fn new(artifact: ArtifactId, kind: PublicationErrorKind) -> Self {
        Self { artifact, kind }
    }

    pub(super) fn into_diagnostic(self, id: DiagnosticId, severity: SeverityKind) -> (ArtifactId, Diagnostic) {
        if let PublicationErrorKind::Storage(error) = self.kind {
            return (self.artifact, error.into_diagnostic(id, severity));
        }

        let diagnostic = Diagnostic::new(id, self.kind.diagnostic_kind(), severity)
            .with_arg(DiagnosticArg::artifact_kind(self.artifact.kind().diagnostic_kind()))
            .with_arg(DiagnosticArg::artifact_ordinal(self.artifact.ordinal()));

        (self.artifact, self.kind.with_detail_args(diagnostic))
    }

    pub(super) const fn failure(&self) -> PublicationFailureKind {
        self.kind.failure()
    }

    pub(super) const fn artifact(&self) -> &ArtifactId {
        &self.artifact
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum PublicationErrorKind {
    Storage(Box<crate::StorageError>),
    MissingContribution,
    InvalidContribution,
    Read(io::ErrorKind),
    LengthMismatch {
        expected: u64,
        actual: u64,
    },
    DigestMismatch(Box<ArtifactDigestMismatch>),
    /// Only a published artifact reaches its output, so only it has a sink to name.
    Output {
        sink: Box<OutputSink>,
        failure: OutputFailure,
    },
}

/// Failure while writing a published artifact to its output sink.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum OutputFailure {
    Open(io::ErrorKind),
    Write(io::ErrorKind),
    Flush(io::ErrorKind),
    Commit(io::ErrorKind),
    ManagedPublicationUnsupported,
    GenerationCollision,
    InvalidGenerationManifest,
}

impl OutputFailure {
    const fn diagnostic_kind(self) -> DiagnosticKind {
        match self {
            Self::Open(_) => DiagnosticKind::EmissionArtifactOpenFailed,
            Self::Write(_) => DiagnosticKind::EmissionArtifactWriteFailed,
            Self::Flush(_) => DiagnosticKind::EmissionArtifactFlushFailed,
            Self::Commit(_) => DiagnosticKind::EmissionArtifactCommitFailed,
            Self::ManagedPublicationUnsupported => DiagnosticKind::EmissionManagedPublicationUnsupported,
            Self::GenerationCollision => DiagnosticKind::EmissionGenerationCollision,
            Self::InvalidGenerationManifest => DiagnosticKind::EmissionGenerationManifestInvalid,
        }
    }

    const fn io_error_kind(self) -> Option<io::ErrorKind> {
        match self {
            Self::Open(kind) | Self::Write(kind) | Self::Flush(kind) | Self::Commit(kind) => Some(kind),
            Self::ManagedPublicationUnsupported | Self::GenerationCollision | Self::InvalidGenerationManifest => None,
        }
    }
}

impl PublicationErrorKind {
    pub(super) fn digest_mismatch(expected: ArtifactDigest, actual: ArtifactDigest) -> Self {
        Self::DigestMismatch(Box::new(ArtifactDigestMismatch { expected, actual }))
    }

    const fn diagnostic_kind(&self) -> DiagnosticKind {
        match self {
            Self::Storage(_) => DiagnosticKind::BuildStorageIoFailed,
            Self::MissingContribution => DiagnosticKind::EmissionMissingContribution,
            Self::InvalidContribution => DiagnosticKind::EmissionInvalidContribution,
            Self::Read(_) => DiagnosticKind::EmissionArtifactReadFailed,
            Self::LengthMismatch { .. } => DiagnosticKind::EmissionArtifactLengthMismatch,
            Self::DigestMismatch(_) => DiagnosticKind::EmissionArtifactDigestMismatch,
            Self::Output { failure, .. } => failure.diagnostic_kind(),
        }
    }

    const fn failure(&self) -> PublicationFailureKind {
        match self {
            Self::MissingContribution => PublicationFailureKind::MissingContribution,
            Self::InvalidContribution | Self::Read(_) | Self::LengthMismatch { .. } | Self::DigestMismatch(_) => {
                PublicationFailureKind::InvalidContribution
            }
            Self::Storage(_) | Self::Output { .. } => PublicationFailureKind::Publication,
        }
    }

    fn with_detail_args(self, diagnostic: Diagnostic) -> Diagnostic {
        match self {
            Self::LengthMismatch { expected, actual } => diagnostic
                .with_arg(DiagnosticArg::expected_byte_count(expected))
                .with_arg(DiagnosticArg::actual_byte_count(actual)),
            Self::DigestMismatch(mismatches) => diagnostic
                .with_arg(DiagnosticArg::expected_artifact_digest(mismatches.expected.diagnostic_digest()))
                .with_arg(DiagnosticArg::actual_artifact_digest(mismatches.actual.diagnostic_digest())),
            Self::Read(kind) => diagnostic.with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(kind))),
            Self::Output { sink, failure } => {
                let diagnostic = diagnostic.with_arg(DiagnosticArg::output_sink(sink.diagnostic_sink()));

                match failure.io_error_kind() {
                    Some(kind) => diagnostic.with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(kind))),
                    None => diagnostic,
                }
            }
            Self::Storage(_) | Self::MissingContribution | Self::InvalidContribution => diagnostic,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ArtifactDigestMismatch {
    expected: ArtifactDigest,
    actual: ArtifactDigest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PublicationFailureKind {
    MissingContribution,
    InvalidContribution,
    Publication,
}

impl PublicationFailureKind {
    pub(super) const fn with_artifact(self, artifact: ArtifactId) -> EmissionFailure {
        match self {
            Self::MissingContribution => EmissionFailure::MissingContribution(artifact),
            Self::InvalidContribution => EmissionFailure::InvalidContribution(artifact),
            Self::Publication => EmissionFailure::Publication(artifact),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::PathBuf;

    use bray_diagnostics::{
        DiagnosticArg, DiagnosticArgName, DiagnosticBag, DiagnosticId, DiagnosticKind, SeverityKind,
    };
    use bray_testing::assert_goal_state_diagnostic_kind;

    use super::{OutputFailure, PublicationError, PublicationErrorKind};
    use crate::test_support::product_identity;
    use crate::{ArtifactId, ArtifactKind, ManagedArtifactPath, OutputSink, OutputSinkId};

    fn publication_diagnostics(kind: PublicationErrorKind) -> DiagnosticBag {
        let artifact = ArtifactId::new(product_identity(), ArtifactKind::Executable, 0);

        let (_, diagnostic) =
            PublicationError::new(artifact, kind).into_diagnostic(DiagnosticId::new(0), SeverityKind::Error);

        DiagnosticBag::single(diagnostic)
    }

    #[test]
    fn content_failures_name_no_output_sink() {
        let cases = [
            (
                PublicationErrorKind::MissingContribution,
                DiagnosticKind::EmissionMissingContribution,
            ),
            (
                PublicationErrorKind::InvalidContribution,
                DiagnosticKind::EmissionInvalidContribution,
            ),
            (
                PublicationErrorKind::Read(io::ErrorKind::NotFound),
                DiagnosticKind::EmissionArtifactReadFailed,
            ),
            (
                PublicationErrorKind::LengthMismatch { expected: 1, actual: 2 },
                DiagnosticKind::EmissionArtifactLengthMismatch,
            ),
        ];

        for (kind, expected) in cases {
            let diagnostics = publication_diagnostics(kind);

            assert_goal_state_diagnostic_kind(&diagnostics, expected);

            assert!(
                diagnostics
                    .iter()
                    .flat_map(|diagnostic| diagnostic.args())
                    .all(|arg| arg.name() != DiagnosticArgName::OutputSink)
            );
        }
    }

    /// Pins every output failure with every sink that can reach it.
    ///
    /// Managed-generation failures reach only managed filesystem sinks. Open, write, flush, and
    /// commit failures reach every sink kind.
    #[test]
    fn output_failures_name_their_published_sink() {
        let managed = OutputSink::ManagedFilesystem {
            root: PathBuf::from("out"),
            artifact: ManagedArtifactPath::try_new("application.out")
                .unwrap_or_else(|| panic!("test managed artifact path must be valid")),
            published: PathBuf::from("out/application.out"),
        };

        let collector = OutputSinkId::try_new("host.output").unwrap_or_else(|| panic!("test sink must be valid"));

        let memory = OutputSink::Memory {
            collector: collector.clone(),
            artifact: ArtifactId::new(product_identity(), ArtifactKind::Executable, 0),
        };

        let sinks = [
            managed.clone(),
            OutputSink::Filesystem(PathBuf::from("application.out")),
            memory,
            OutputSink::Stream(collector),
        ];

        let io_failures = [
            (
                OutputFailure::Open(io::ErrorKind::NotFound),
                DiagnosticKind::EmissionArtifactOpenFailed,
            ),
            (
                OutputFailure::Write(io::ErrorKind::StorageFull),
                DiagnosticKind::EmissionArtifactWriteFailed,
            ),
            (
                OutputFailure::Flush(io::ErrorKind::BrokenPipe),
                DiagnosticKind::EmissionArtifactFlushFailed,
            ),
            (
                OutputFailure::Commit(io::ErrorKind::AlreadyExists),
                DiagnosticKind::EmissionArtifactCommitFailed,
            ),
        ];

        let managed_failures = [
            (
                OutputFailure::ManagedPublicationUnsupported,
                DiagnosticKind::EmissionManagedPublicationUnsupported,
            ),
            (OutputFailure::GenerationCollision, DiagnosticKind::EmissionGenerationCollision),
            (
                OutputFailure::InvalidGenerationManifest,
                DiagnosticKind::EmissionGenerationManifestInvalid,
            ),
        ];

        let names_sink = |diagnostics: &DiagnosticBag, sink: &OutputSink| {
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.args().contains(&DiagnosticArg::output_sink(sink.diagnostic_sink())))
        };

        for sink in &sinks {
            for (failure, expected) in io_failures {
                let diagnostics =
                    publication_diagnostics(PublicationErrorKind::Output { sink: Box::new(sink.clone()), failure });

                assert_goal_state_diagnostic_kind(&diagnostics, expected);
                assert!(names_sink(&diagnostics, sink));
            }
        }

        for (failure, expected) in managed_failures {
            let diagnostics =
                publication_diagnostics(PublicationErrorKind::Output { sink: Box::new(managed.clone()), failure });

            assert_goal_state_diagnostic_kind(&diagnostics, expected);
            assert!(names_sink(&diagnostics, &managed));
        }
    }
}
