//! Compiler-known and recognized standard-library catalog contracts.

#![forbid(unsafe_code)]

#[macro_use]
mod closed;

mod availability;
mod catalog;
#[cfg(any(test, feature = "generation"))]
mod catalog_digest;
mod catalog_revision;
mod implementation;
mod iteration;
mod numeric;
mod operation;
mod representation;

pub use availability::AvailabilityRule;
#[cfg(any(test, feature = "generation"))]
pub use catalog::generator_input_inventory;
pub use catalog::{
    CATALOG_GRAMMAR_REVISION, CATALOG_SOURCE_DIGEST, COMPILER_KNOWN_CATALOG, CatalogDeclarationKind,
    CatalogDeclarationSignature, CatalogDeclarationSurface, CatalogDeclarationSurfaceSyntax, CatalogGenericParameter,
    CatalogGenericParameterKind, CatalogImplementationParameterCandidate, CatalogPath, CatalogScopeLocation,
    CatalogSourceAnchor, CatalogSourceId, CatalogSurfaceContext, CatalogSurfaceElement, CatalogSurfaceToken,
    CatalogTokenSpelling, CatalogTypeSurface, CatalogTypeSurfaceSyntax, CompilerKnownCatalog,
    CompilerKnownCatalogRoleRegistry, CompilerKnownDeclarationDescriptor, CompilerKnownDeclarationId,
    CompilerKnownDeclarationKey, CompilerKnownDeclarationOwner, CompilerKnownImplementationBinding,
    CompilerKnownIterationBinding, CompilerKnownOperationBinding, CompilerKnownRepresentationBinding,
    CompilerKnownRepresentationTarget, CompilerKnownScopeDescriptor, CompilerKnownScopeId, CompilerKnownScopeKey,
    CompilerKnownValueDescriptor, CompilerKnownValueId, CompilerKnownValueKey,
    RecognizedStandardLibraryDeclarationDescriptor, RecognizedStandardLibraryDeclarationId,
    RecognizedStandardLibraryDeclarationIdentity, RecognizedStandardLibraryDeclarationKey,
    RecognizedStandardLibraryDeclarationOwner, RecognizedStandardLibraryScopeDescriptor,
    RecognizedStandardLibraryScopeId, RecognizedStandardLibraryScopeKey,
};
#[cfg(any(test, feature = "generation"))]
pub use catalog::{
    CatalogBuildResult, CatalogDiagnostic, CatalogDiagnosticKind, CatalogDiagnostics, CatalogEntryKind,
    CatalogExpectation, CatalogField, CatalogFragmentValidator, CatalogKeyDomain, CatalogKind, CatalogMetadataKind,
    CatalogRelatedKey, CatalogSource, CatalogSourceInventory, build_catalog,
};
#[cfg(feature = "generation")]
pub use catalog::{CatalogGenerationError, GeneratedCatalogOutput, generate_catalog_output};
pub use catalog_revision::CatalogGrammarRevision;
pub use implementation::ImplementationHook;
pub use iteration::CompilerKnownIterationRole;
pub use operation::CompilerKnownOperationRole;
pub use representation::{IntegerRepresentation, NumericRepresentationKind, RepresentationRole};

pub use numeric::ScalarShape;
