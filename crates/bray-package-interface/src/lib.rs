//! Deterministic wire encoding and bounded validation for compiled package interfaces.
//!
//! MIR construction authority stays with `bray-mir-construction`, so this crate does not reexport
//! it and a crate without that dependency cannot name it here.
//!
//! ```compile_fail
//! // Fails to compile while the capability stays unreachable through this crate.
//! use bray_package_interface::MirConstructionCapability;
//! ```

#![forbid(unsafe_code)]

mod artifact;
mod construction;
mod decode;
mod diagnostic;
mod encoding;
mod export;
mod external_key;
mod framing;
mod hash;
mod header;
mod implementation;
mod input;
mod inspection;
mod limits;
mod presentation;
mod section;
mod semantic;
mod surface;
mod tag;
mod validation;
mod wire;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use artifact::{InterfaceArtifact, InterfaceArtifactIntegrityError};
pub use construction::{
    ImportedInterfaceSymbolResolver, ImportedSymbolConstructionError, LoadedInterfaceSurface,
    construct_imported_symbol_skeletons,
};
pub use diagnostic::{
    InterfaceCompressionFailure, InterfaceIntegerTarget, InterfaceMalformedCause, InterfaceUtf8Failure,
    InterfaceValidationContext, InterfaceValidationError, InterfaceValidationField,
};
pub use encoding::InterfaceSectionEncoding;
pub use export::{
    ExportLookupInput, ExportRelationshipInput, ExportSymbolInput, ExportSymbolReferenceInput,
    PackageInterfaceExportBuildError, PackageInterfaceExportBundle, PackageInterfaceExportSurfaceError,
    build_package_interface_surface, encode_package_interface,
};
pub use hash::{InterfaceArtifactHash, InterfaceContentHash, InterfaceSectionHash};
pub use header::{
    CURRENT_FORMAT_REVISION, InterfaceFormatRevision, InterfaceHeader, InterfaceLanguageRevision,
    InterfaceRequiredFlags,
};
pub use implementation::{
    CURRENT_MIR_SCHEMA_REVISION, CURRENT_TEMPLATE_SCHEMA_REVISION, ExecutableTemplateDecodeError,
    ExecutableTemplateEncodeContext, ExecutableTemplateEncodeError, ExecutableTemplateField,
    ExecutableTemplateReferences, ExecutableTemplateSlots, ImplementationAccessStatistics,
    ImplementationExternalSymbolIdentity, ImplementationMirSchemaRevision, ImplementationSpecializationArgument,
    ImplementationSpecializationArgumentKind, ImplementationSpecializationWitness,
    ImplementationTemplateSchemaRevision, InterfaceConstantCallableBody, InterfaceExecutableTemplate,
    InterfaceNativeBinding, InterfaceNativeBoundary, InterfaceNativeBoundaryKind, InterfacePreSpecializedMir,
    PackageImplementationArtifact, PackageImplementationArtifactBuildError, PackageImplementationConfiguration,
    PackageImplementationIdentity, PackageImplementationSpecializationKey, PackageImplementationTargetProperties,
    PackageImplementationTargetProperty, PackageImplementationTargetPropertyValue, PackageNativeArtifactError,
    PreSpecializedMirDecodeError, decode_executable_template, encode_codegen_mir, encode_executable_template,
    encode_pre_specialized_mir, executable_template_references,
};
pub use input::{PackageArtifactInput, PackageArtifactLoadError};
pub use inspection::{
    InterfaceInspectionRecord, InterfaceInspectionRecordKind, InterfaceInspectionSection, InterfaceSectionIndexEntry,
    PackageInterfaceInspection,
};
pub use limits::{InterfaceLimit, InterfaceValidationLimits, InterfaceValidationPolicy};
pub use section::{
    InterfaceSectionCompatibility, InterfaceSectionRevision, InterfaceSectionTag, ValidatedInterfaceSection,
};
pub use semantic::{
    EncodedSemanticSection, ImportedAbiDependency, ImportedCallFacts, ImportedCallableContract,
    ImportedCallableParameterDefault, ImportedCallableSignature, ImportedConstraint, ImportedDeclarationTemplate,
    ImportedDeclaredType, ImportedGenericDeclaration, ImportedImplementation, ImportedPredicateDefinition,
    ImportedRuntimeRequirement, ImportedSemanticRecord, ImportedSemantics, ImportedSourceProvenance,
    ImportedTargetProperty, ImportedTypeRequirements, InterfaceAbiDependency, InterfaceCallFacts,
    InterfaceCallableContract, InterfaceCallableInstance, InterfaceCallableInstanceId,
    InterfaceCallableParameterDefault, InterfaceCallableSignature, InterfaceCheckedTemplate,
    InterfaceCheckedTemplateBehavior, InterfaceCheckedTemplateDispatch, InterfaceCheckedTemplateInputKind,
    InterfaceCheckedTemplateNode, InterfaceCheckedTemplateOperation, InterfaceCoherenceRecord,
    InterfaceConstantProjection, InterfaceConstantTerm, InterfaceConstantTermId, InterfaceConstantValue,
    InterfaceConstantValueId, InterfaceConstantValueKind, InterfaceConstraint, InterfaceDeclarationTemplate,
    InterfaceDeclaredType, InterfaceDependencyContract, InterfaceDependencyContractId, InterfaceFailureOutcome,
    InterfaceGenericArgument, InterfaceGenericDeclaration, InterfaceGenericSubstitution,
    InterfaceGenericSubstitutionId, InterfaceIds, InterfaceImplementationInstance, InterfaceImplementationInstanceId,
    InterfaceImplementationRecord, InterfaceNormalOutcome, InterfacePredicateDefinition, InterfaceRuntimeRequirement,
    InterfaceSemanticCommitError, InterfaceSemanticIdRemap, InterfaceSemanticInternError, InterfaceSemanticRecord,
    InterfaceSemanticRecordKind, InterfaceSemanticTableKind, InterfaceSemantics, InterfaceSourceProvenance,
    InterfaceStaticReference, InterfaceStorageEffect, InterfaceSymbolResolver, InterfaceTargetPropertyDependency,
    InterfaceTraitApplication, InterfaceTraitApplicationId, InterfaceType, InterfaceTypeId,
    InterfaceTypeRepresentation, InterfaceTypeRequirements, commit_interface_semantic_fragments, decode_semantics,
    encode_semantics,
};
pub use surface::{
    CompilerKnownReferenceError, CompilerKnownSymbolReference, DependencyInterfaceId, ExportedLookupEdge,
    ExportedLookupKind, InterfaceDependency, InterfaceProductIdentity, InterfaceProductKind, InterfacePublicSurface,
    InterfaceSymbolReference, PackageInterfaceIdentity, PackageInterfaceSurface, PackageInterfaceSurfaceBuildError,
    SymbolRelationship, SymbolRelationshipKind, diagnostic_surface_problem,
};
pub use validation::ValidatedPackageInterface;
