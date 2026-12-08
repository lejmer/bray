mod artifact;
mod dependency;
mod document;
mod emission;
mod external;
mod identity;
mod interface;
mod linking;
mod model;
mod project;
mod protocol;
mod runtime;
mod semantic;
mod source;
mod standard_library;
mod target;
mod text;

pub use artifact::{
    DiagnosticArtifactDigest, DiagnosticArtifactDigestAlgorithm, DiagnosticArtifactKind, DiagnosticFrameOperation,
    DiagnosticOutputSink, DiagnosticRuntimeArtifactProblem, DiagnosticRuntimeArtifactPurpose,
    DiagnosticRuntimeCapability, DiagnosticRuntimeRole,
};
pub use dependency::{DiagnosticDependencyRequirementKind, DiagnosticDependencySubjectKind};
pub use document::DiagnosticDocumentParseKind;
pub use emission::{
    DiagnosticArtifactContentProblem, DiagnosticArtifactRequirement, DiagnosticAssemblySyntaxKind,
    DiagnosticCodegenLimit, DiagnosticCodegenResource, DiagnosticDebugInformationMode, DiagnosticDebugOutputMode,
    DiagnosticEmissionArtifactOperation, DiagnosticLinkInputProvenanceKind, DiagnosticNativeLinkInputFailure,
    DiagnosticNativeProductFailureDetail, DiagnosticNativeProductFailureKind, DiagnosticNativeResolutionReason,
    DiagnosticProductKind, DiagnosticRuntimeRoleSourceReason, DiagnosticRuntimeSelectionReason,
    DiagnosticTargetConstraint,
};
pub use external::{DiagnosticExternalToolFailureKind, DiagnosticExternalToolOperation, DiagnosticIoErrorKind};
pub use linking::{
    DiagnosticLinkInputKind, DiagnosticLinkOptimizationReportProblem, DiagnosticLinkRequirement,
    DiagnosticLinkRequirementKind, DiagnosticLinkedArtifactKind, DiagnosticLinkedProductKind,
};
pub use model::DiagnosticArg;
pub use protocol::{DiagnosticArgName, DiagnosticArgValue};
pub use runtime::DiagnosticRuntimeAbiVersion;
pub use semantic::{
    DiagnosticAlignmentKind, DiagnosticBorrowKind, DiagnosticCallableAbi, DiagnosticCallableParameter,
    DiagnosticNamedType, DiagnosticSelectionKind, DiagnosticType, DiagnosticTypeArgument,
};
pub use source::{DiagnosticModuleTrust, DiagnosticNameKind, DiagnosticVisibility};
pub use standard_library::DiagnosticStandardLibraryManifestProblem;
pub use target::{
    DiagnosticLayoutMeasure, DiagnosticTargetFact, DiagnosticTargetRepresentation, DiagnosticTargetValue,
};
pub use text::{
    DiagnosticForeignSource, DiagnosticForeignText, DiagnosticName, DiagnosticNameSource, DiagnosticSnippet,
    DiagnosticSnippetSource, bounded_snippet,
};

#[cfg(test)]
mod tests;
