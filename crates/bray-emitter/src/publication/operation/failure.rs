use super::super::diagnostic::{OutputFailure, PublicationError, PublicationErrorKind};

use crate::artifact::content::ContentValidationError;
use crate::{ArtifactRequirement, PlannedArtifact, PlannedArtifactDestination};

pub(in crate::publication) enum ArtifactPublicationFailure {
    Cancelled,
    Failed(ArtifactRequirement, PublicationError),
}

pub(in crate::publication) fn content_failure(
    planned: &PlannedArtifact,
    error: ContentValidationError,
) -> ArtifactPublicationFailure {
    if matches!(error, ContentValidationError::Cancelled) {
        return ArtifactPublicationFailure::Cancelled;
    }

    ArtifactPublicationFailure::Failed(planned.requirement(), publication_content_error(planned, error))
}

pub(super) fn publication_content_error(planned: &PlannedArtifact, error: ContentValidationError) -> PublicationError {
    let kind = match error {
        ContentValidationError::Cancelled => PublicationErrorKind::InvalidContribution,
        ContentValidationError::Read(kind) => PublicationErrorKind::Read(kind),
        ContentValidationError::LengthMismatch { expected, actual } => {
            PublicationErrorKind::LengthMismatch { expected, actual }
        }
        ContentValidationError::DigestMismatch { expected, actual } => {
            PublicationErrorKind::digest_mismatch(expected, actual)
        }
        ContentValidationError::LengthOverflow | ContentValidationError::DigestConstruction => {
            PublicationErrorKind::InvalidContribution
        }
    };

    planned_error(planned, kind)
}

pub(in crate::publication) fn artifact_failure(
    planned: &PlannedArtifact,
    kind: PublicationErrorKind,
) -> ArtifactPublicationFailure {
    ArtifactPublicationFailure::Failed(planned.requirement(), planned_error(planned, kind))
}

/// Fails writing a published artifact to its output sink.
///
/// # Panics
///
/// Panics when `planned` is staged. Only published artifacts reach an output sink.
pub(in crate::publication) fn output_failure(
    planned: &PlannedArtifact,
    failure: OutputFailure,
) -> ArtifactPublicationFailure {
    let PlannedArtifactDestination::Publish(sink) = planned.destination() else {
        panic!(
            "staged artifact {:?} reached output failure {failure:?}: only published artifacts have an output sink",
            planned.id()
        );
    };

    // Publication errors own the destination after the plan borrow ends.
    let kind = PublicationErrorKind::Output { sink: Box::new(sink.clone()), failure };

    artifact_failure(planned, kind)
}

pub(in crate::publication) fn planned_error(planned: &PlannedArtifact, kind: PublicationErrorKind) -> PublicationError {
    // Publication errors own the artifact identity after the plan borrow ends.
    PublicationError::new(planned.id().clone(), kind)
}
