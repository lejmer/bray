mod artifact;
mod codec;
mod executable;
mod family;
mod hash;
mod identity;
mod model;
mod payload;
mod specialization;

pub(crate) use codec::missing;
pub(crate) use family::invalid_executable_template_family;

pub use artifact::{ImplementationAccessStatistics, PackageImplementationArtifact, PackageNativeArtifactError};
pub(crate) use executable::TemplateTable;
pub use executable::{
    ExecutableTemplateDecodeError, ExecutableTemplateEncodeContext, ExecutableTemplateEncodeError,
    ExecutableTemplateField, ExecutableTemplateReferences, ExecutableTemplateSlots, decode_executable_template,
    encode_codegen_mir, encode_executable_template, encode_pre_specialized_mir, executable_template_references,
};
pub use identity::{
    CURRENT_TEMPLATE_SCHEMA_REVISION, ImplementationTemplateSchemaRevision, PackageImplementationConfiguration,
    PackageImplementationIdentity, PackageImplementationTargetProperties, PackageImplementationTargetProperty,
    PackageImplementationTargetPropertyValue,
};
pub use model::{
    InterfaceConstantCallableBody, InterfaceConstantCode, InterfaceExecutableTemplate, InterfaceNativeBinding,
    InterfaceNativeBoundary, InterfaceNativeBoundaryKind, PackageImplementationArtifactBuildError,
};
pub use specialization::{
    CURRENT_MIR_SCHEMA_REVISION, ImplementationExternalSymbolIdentity, ImplementationMirSchemaRevision,
    ImplementationSpecializationArgument, ImplementationSpecializationArgumentKind,
    ImplementationSpecializationWitness, InterfacePreSpecializedMir, PackageImplementationSpecializationKey,
    PreSpecializedMirDecodeError,
};
