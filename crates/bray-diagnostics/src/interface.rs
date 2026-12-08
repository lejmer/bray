mod compression;
mod context;
mod identity;
mod inventory;
mod native_artifact;
mod problem;
mod semantic_rule;
mod template;
mod validation;

pub use compression::DiagnosticInterfaceCompressionFailure;
pub use context::{DiagnosticInterfaceSemanticRecordKind, DiagnosticInterfaceValidationContext};
pub use identity::{DiagnosticInterfaceDependency, DiagnosticInterfaceProductKind, DiagnosticPackageInterfaceIdentity};
pub use inventory::{DiagnosticInterfaceLimit, DiagnosticInterfaceSection};
pub use native_artifact::DiagnosticNativeArtifactCause;
pub use problem::{
    DiagnosticGenericArgumentKind, DiagnosticInterfaceDeclarationIdentity, DiagnosticInterfaceIdentitySurfaceProblem,
    DiagnosticInterfaceRelationship, DiagnosticInterfaceRelationshipKind, DiagnosticInterfaceSemanticProblem,
    DiagnosticInterfaceSymbolGraphProblem, DiagnosticInterfaceSymbolIdentity, DiagnosticInterfaceSymbolKind,
    DiagnosticInterfaceSymbolReference, DiagnosticInterfaceSynthesizedIdentity, DiagnosticSemanticContentProblem,
    DiagnosticSemanticValueKind,
};
pub use semantic_rule::{
    DiagnosticExecutableTemplateRule, DiagnosticInterfaceDeclarationRule, DiagnosticInterfaceSemanticRule,
    DiagnosticInterfaceSemanticSubject, DiagnosticInterfaceTemplateRule,
};
pub use template::DiagnosticExecutableTemplateField;
pub use validation::{
    DiagnosticInterfaceIntegerTarget, DiagnosticInterfaceMalformedCause, DiagnosticInterfaceUtf8Failure,
    DiagnosticInterfaceValidationFailure, DiagnosticInterfaceValidationField,
};
