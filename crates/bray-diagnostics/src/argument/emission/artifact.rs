use super::super::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue};

impl DiagnosticArg {
    /// Creates the backend artifact requirement that could not be satisfied.
    pub const fn artifact_requirement(kind: DiagnosticArtifactRequirement) -> Self {
        Self::new(
            DiagnosticArgName::ArtifactRequirement,
            DiagnosticArgValue::ArtifactRequirement(kind),
        )
    }
}

/// Locale-neutral strength of one backend artifact requirement.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticArtifactRequirement {
    Required,
    Optional,
}

impl DiagnosticArtifactRequirement {
    /// Returns the stable machine key for this requirement strength.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Required => "required",
            Self::Optional => "optional",
        }
    }
}
