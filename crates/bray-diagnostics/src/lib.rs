//! Structured diagnostics and diagnostic rendering data.

#![forbid(unsafe_code)]

mod argument;
mod bag;
mod checking;
mod code;
mod diagnostic;
mod emission;
mod id;
mod inspection;
mod interface;
mod kind;
mod label;
mod linker;
mod mir_rule;
mod note;
mod project;
mod quality;
mod related;
mod result;
mod semantic_value;
mod severity;
mod source_input;
mod storage;
mod suggestion;

pub use storage::{DiagnosticRetainedGenerationProblem, DiagnosticStorageOperation};
mod target_predicate;
mod test_protocol;
mod type_representation;

pub use argument::{
    DiagnosticAlignmentKind, DiagnosticArg, DiagnosticArgName, DiagnosticArgValue, DiagnosticArtifactContentProblem,
    DiagnosticArtifactDigest, DiagnosticArtifactDigestAlgorithm, DiagnosticArtifactKind, DiagnosticArtifactRequirement,
    DiagnosticAssemblySyntaxKind, DiagnosticBorrowKind, DiagnosticCallableAbi, DiagnosticCallableParameter,
    DiagnosticCodegenLimit, DiagnosticCodegenResource, DiagnosticDebugInformationMode, DiagnosticDebugOutputMode,
    DiagnosticDependencyRequirementKind, DiagnosticDependencySubjectKind, DiagnosticDocumentParseKind,
    DiagnosticEmissionArtifactOperation, DiagnosticExternalToolFailureKind, DiagnosticExternalToolOperation,
    DiagnosticForeignSource, DiagnosticForeignText, DiagnosticFrameOperation, DiagnosticIoErrorKind,
    DiagnosticLayoutMeasure, DiagnosticLinkInputKind, DiagnosticLinkInputProvenanceKind,
    DiagnosticLinkOptimizationReportProblem, DiagnosticLinkRequirement, DiagnosticLinkRequirementKind,
    DiagnosticLinkedArtifactKind, DiagnosticLinkedProductKind, DiagnosticModuleTrust, DiagnosticName,
    DiagnosticNameKind, DiagnosticNameSource, DiagnosticNamedType, DiagnosticNativeLinkInputFailure,
    DiagnosticNativeProductFailureDetail, DiagnosticNativeProductFailureKind, DiagnosticNativeResolutionReason,
    DiagnosticOutputSink, DiagnosticProductKind, DiagnosticRuntimeAbiVersion, DiagnosticRuntimeArtifactProblem,
    DiagnosticRuntimeArtifactPurpose, DiagnosticRuntimeCapability, DiagnosticRuntimeRole,
    DiagnosticRuntimeRoleSourceReason, DiagnosticRuntimeSelectionReason, DiagnosticSelectionKind, DiagnosticSnippet,
    DiagnosticSnippetSource, DiagnosticStandardLibraryManifestProblem, DiagnosticTargetConstraint,
    DiagnosticTargetFact, DiagnosticTargetRepresentation, DiagnosticTargetValue, DiagnosticType,
    DiagnosticTypeArgument, DiagnosticVisibility, bounded_snippet,
};
pub use bag::DiagnosticBag;
pub use checking::{
    DiagnosticArrayGeneratorCardinalityProblem, DiagnosticArrayLength, DiagnosticCallableArgumentRejection,
    DiagnosticCallableBehaviorComponent, DiagnosticCallableBehaviorPhase, DiagnosticCallableConstness,
    DiagnosticCallableContractClauseCategory, DiagnosticCallableContractMismatch, DiagnosticCallableContractSurface,
    DiagnosticCallableExecution, DiagnosticCallableOverloadArm, DiagnosticCallableOverloadContext,
    DiagnosticCallableOverloadProblem, DiagnosticCallableParameterMode, DiagnosticCallablePosition,
    DiagnosticCallableTrust, DiagnosticCallbackStateProblem, DiagnosticCondition, DiagnosticConditionProjection,
    DiagnosticConstantOperation, DiagnosticConstraintCategory, DiagnosticConstructionInputRejection,
    DiagnosticContractObligation, DiagnosticContractObligationKind, DiagnosticDirectiveArgumentProblem,
    DiagnosticExecutionProofFailure, DiagnosticExpressionCategory, DiagnosticGenericConstraintMismatch,
    DiagnosticGenericParameterCategory, DiagnosticImplementationFamily, DiagnosticImplementationFamilySubject,
    DiagnosticImplementationOverloadProblem, DiagnosticInlineAssemblyGroup, DiagnosticMemoryOperation,
    DiagnosticNativeLinkDirectiveProblem, DiagnosticNativeLinkKind, DiagnosticNativeSymbolDirectiveProblem,
    DiagnosticOwnedInputChange, DiagnosticPatternCoverage, DiagnosticPatternMissingCase,
    DiagnosticPatternUnreachability, DiagnosticPlatformAbiType, DiagnosticPlatformServiceRole,
    DiagnosticPlatformServiceSignatureProblem, DiagnosticPropagationProblem, DiagnosticReceiverCapability,
    DiagnosticReceiverMode, DiagnosticRefinementCapacity, DiagnosticRefinementCapacitySurface,
    DiagnosticRejectedSelectionCandidate, DiagnosticSelectionCandidate, DiagnosticSelectionCandidateIdentity,
    DiagnosticSelectionCandidateSignature, DiagnosticSelectionCandidates, DiagnosticSelectionCandidatesBuildError,
    DiagnosticSelectionRejectionReason, DiagnosticSelectionRejections, DiagnosticStorageAccess,
    DiagnosticStorageAccessPurpose, DiagnosticStorageProjection, DiagnosticStorageRoot,
    DiagnosticTargetControlParameter, DiagnosticTargetControlProblem, DiagnosticTargetControlRequirement,
    DiagnosticTraitFulfillmentMismatch, DiagnosticUncheckableCondition, DiagnosticWitnessTransfer,
    DiagnosticWitnessTransferKind, DiagnosticYieldCardinality,
};
pub use code::DiagnosticCode;
pub use diagnostic::Diagnostic;
pub use emission::{
    DiagnosticBindingFailure, DiagnosticEmissionArtifact, DiagnosticEmissionCodegenFailure,
    DiagnosticEmissionEvaluationFailure, DiagnosticEmissionFailure, DiagnosticEmissionLinkPlanFailure,
    DiagnosticEmissionPlanningFailure, DiagnosticEmissionStagingFailure, DiagnosticEvaluationFailureDetail,
    DiagnosticFactRuntimeFailure, DiagnosticFailureFact, DiagnosticFailureField, DiagnosticFailureValue,
    DiagnosticForeignQueryFailure, DiagnosticForeignQueryReason, DiagnosticHostEnvironmentVariable,
    DiagnosticInterfaceCapacity, DiagnosticInterfaceSemanticTable, DiagnosticInvalidCompilationReason,
    DiagnosticLlvmToolRole, DiagnosticPackageInterfaceFailure, DiagnosticProductQueryFailure,
    DiagnosticProductQueryReason, DiagnosticSemanticData, DiagnosticSemanticQueryFailure,
    DiagnosticSemanticQueryReason, DiagnosticSemanticValueFailure, DiagnosticSourceRole,
    DiagnosticUnsupportedEmissionReason,
};
pub use id::DiagnosticId;
pub use inspection::{
    DiagnosticBoundInspectionFailure, DiagnosticInspectionFailure, DiagnosticInspectionFailureDetail,
    DiagnosticInspectionFailureReason, DiagnosticInspectionOutputFormat, DiagnosticInspectionResource,
    DiagnosticInspectionTarget, DiagnosticLoweredInspectionFailure, DiagnosticSymbolInspectionFailure,
};
pub use interface::{
    DiagnosticExecutableTemplateField, DiagnosticExecutableTemplateRule, DiagnosticGenericArgumentKind,
    DiagnosticInterfaceCompressionFailure, DiagnosticInterfaceDeclarationIdentity, DiagnosticInterfaceDeclarationRule,
    DiagnosticInterfaceDependency, DiagnosticInterfaceIdentitySurfaceProblem, DiagnosticInterfaceIntegerTarget,
    DiagnosticInterfaceLimit, DiagnosticInterfaceMalformedCause, DiagnosticInterfaceProductKind,
    DiagnosticInterfaceRelationship, DiagnosticInterfaceRelationshipKind, DiagnosticInterfaceSection,
    DiagnosticInterfaceSemanticProblem, DiagnosticInterfaceSemanticRecordKind, DiagnosticInterfaceSemanticRule,
    DiagnosticInterfaceSemanticSubject, DiagnosticInterfaceSymbolGraphProblem, DiagnosticInterfaceSymbolIdentity,
    DiagnosticInterfaceSymbolKind, DiagnosticInterfaceSymbolReference, DiagnosticInterfaceSynthesizedIdentity,
    DiagnosticInterfaceTemplateRule, DiagnosticInterfaceUtf8Failure, DiagnosticInterfaceValidationContext,
    DiagnosticInterfaceValidationFailure, DiagnosticInterfaceValidationField, DiagnosticNativeArtifactCause,
    DiagnosticPackageInterfaceIdentity, DiagnosticSemanticContentProblem, DiagnosticSemanticValueKind,
};
pub use kind::DiagnosticKind;
pub use label::{DiagnosticLabel, DiagnosticLabelKind, DiagnosticLabelStyle};
pub use linker::{
    DiagnosticExternalToolExit, DiagnosticExternalToolStreamCapture, DiagnosticLinkerDriverIdentity,
    DiagnosticLinkerDriverKind,
};
pub use mir_rule::{DiagnosticMirValidationRule, DiagnosticMirValidationSite, DiagnosticMirValidationSubject};
pub use note::{DiagnosticNote, DiagnosticNoteKind};
pub use project::{
    DiagnosticPathRequirement, DiagnosticProfileComparisonProblem, DiagnosticProfileContext,
    DiagnosticProfileDescriptorKind, DiagnosticProfileValidationProblem, DiagnosticProjectCommandFailure,
    DiagnosticProjectDependencyCycleMember, DiagnosticProjectGeneratorFailure, DiagnosticProjectManifestField,
    DiagnosticProjectOperation, DiagnosticProjectProcessFailure, DiagnosticProjectSelectionProblem,
    DiagnosticReusableBuildIdentityPart, DiagnosticTestBatchProblem, DiagnosticTestExecutionPlanProblem,
    DiagnosticTestSchedulingProblem, DiagnosticToolStream,
};
pub use quality::{DiagnosticQualityContract, DiagnosticQualityIssue};
pub use related::{DiagnosticRelatedLocation, DiagnosticRelatedLocationKind};
pub use result::DiagnosticResult;
pub use semantic_value::DiagnosticSemanticValueDefect;
pub use severity::SeverityKind;
pub use source_input::{DiagnosticSourceInput, DiagnosticSourceInputOrigin};
pub use suggestion::{
    DiagnosticSourceEdit, DiagnosticSuggestion, DiagnosticSuggestionApplicability, DiagnosticSuggestionBuildError,
    DiagnosticSuggestionKind,
};
pub use target_predicate::DiagnosticTargetPredicateValueKind;
pub use test_protocol::{
    DiagnosticTestProtocolContext, DiagnosticTestProtocolField, DiagnosticTestProtocolLimit,
    DiagnosticTestProtocolLimitExceeded, DiagnosticTestProtocolMalformed, DiagnosticTestProtocolMalformedCause,
    DiagnosticTestProtocolPart,
};
pub use type_representation::{
    DiagnosticCopyContractProblem, DiagnosticLayoutOption, DiagnosticLayoutProblem, DiagnosticStoredTypeProblem,
    DiagnosticUnionTagProblem,
};
