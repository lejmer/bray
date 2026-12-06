//! Semantic identities and canonical values for Bray programs.

#![forbid(unsafe_code)]

// rust-style: allow(non-thin-lib-root, reason = "derived semantic values name this crate by its own name, here and in other crates")
extern crate self as bray_symbols;

mod allocator;
mod availability;
mod build;
mod collection;
mod compiler_known;
mod diagnostic;
mod error;
mod external;
mod graph;
mod id;
mod imported;
mod inference;
mod interface;
mod key;
mod kind;
mod local;
mod member;
mod name;
mod observation;
mod origin;
mod product;
mod provider;
mod recognized;
mod record;
mod relationship;
mod runtime_default;
mod semantic;
mod surface_kind;
#[cfg(test)]
mod test_support;
mod value;
mod version;

#[cfg(feature = "test-support")]
pub mod testing;

pub use compiler_known::{
    AvailableCompilerKnownSymbols, CompilerKnownCatalogAudit, CompilerKnownCatalogAuditError,
    CompilerKnownCatalogAuditReport, CompilerKnownDeclarationSemantics,
    CompilerKnownIterationProtocol, CompilerKnownOperationContract,
    CompilerKnownOrderingRepresentation, CompilerKnownResultRepresentation,
    CompilerKnownRunResultRepresentation, CompilerKnownScopeSymbolId, CompilerKnownSemanticKey,
    CompilerKnownSymbolBuildError, CompilerKnownSymbolProvider, CompilerKnownSymbolRoleRegistry,
    CompilerKnownTargetProfile,
};
pub use diagnostic::{
    ProductLocalName,
    diagnostic_callable_abi, diagnostic_callable_execution, diagnostic_callable_parameter,
    diagnostic_callable_constness, diagnostic_callable_trust, diagnostic_callable_position,
    diagnostic_callable_parameter_mode, diagnostic_external_symbol_identity,
    diagnostic_symbol_identity, diagnostic_symbol_kind, diagnostic_symbol_relationship_kind,
};
pub use error::SymbolGraphBuildError;
pub use graph::{SymbolGraph, SymbolGraphRoots};

pub use external::{ExternalDeclarationIdentity, ExternalSymbolKey, ExternalSymbolKeyData};
pub use id::{
    AnySymbolId, CallableContractSymbolId, CallableOverloadSymbolId, AnyConstantDefinitionId,
    CallableParameterDefaultProviderSymbolId, CallableParameterSymbolId, CallableSymbolId,
    CompilerKnownEnvironmentSymbolId, ConstantSymbolId, ConstructorSymbolId, DestructorSymbolId,
    ExactSymbolId, SemanticSymbol, FinalizerSymbolId, FunctionSymbolId,
    GenericConstParameterSymbolId, GenericParameterSymbolId, GenericTypeParameterSymbolId,
    ImplementationOverloadSymbolId, ImplementationSymbolId, InherentImplementationSymbolId,
    InherentTypeMemberSymbolId, ModuleOwnerId, ModuleSymbolId, NamedTraitImplementationSymbolId,
    NamedTypeSymbolId, PackageSymbolId, ParameterSymbolId, PredicateDefinitionSymbolId,
    PredicateParameterSymbolId, PredicateSymbolId, ReceiverParameterSymbolId, ScopeEnterSymbolId,
    ScopeExitSymbolId, StaticSymbolId, StructFieldDefaultProviderSymbolId, StructFieldSymbolId,
    StructSymbolId, SymbolId, SymbolRootId, TraitCallableFulfillmentSymbolId,
    TraitCallableMemberSymbolId, TraitConstantFulfillmentSymbolId, TraitConstantMemberSymbolId,
    TraitDestructorRequirementSymbolId, TraitFinalizerRequirementSymbolId,
    TraitPredicateFulfillmentSymbolId, TraitPredicateMemberSymbolId,
    TraitScopeEnterFulfillmentSymbolId, TraitScopeEnterRequirementSymbolId,
    TraitScopeExitFulfillmentSymbolId, TraitScopeExitRequirementSymbolId, TraitSymbolId,
    TraitTypeFulfillmentSymbolId, TraitTypeMemberSymbolId, TrustedCapabilitySymbolId,
    TypeCallableMemberSymbolId, UnionPayloadDefaultProviderSymbolId, UnionPayloadFieldSymbolId,
    UnionSymbolId, UnionVariantSymbolId, UnnamedTraitImplementationSymbolId,
};
pub use imported::{
    ImportedIdentitySurfaceError, ImportedLookupEdge, ImportedPackageIdentitySurface,
    ImportedSemanticAddress, ImportedSemanticKey, ImportedSymbolIdentity,
    ImportedSymbolIdentityInput, ImportedSymbolRelationship, ImportedSymbolSkeleton,
    ImportedSymbolSkeletonBuildError, ImportedSymbolSkeletonInput,
};
pub use interface::{ImportedInterfaceId, InterfaceSymbolId};
pub use key::{
    ModulePathKey, PackageIdentity, SymbolKey, SymbolKeyData, SymbolOrdinal, SymbolRootKey,
    SynthesizedSymbolKey, SynthesizedSymbolRole,
};
pub use kind::{SymbolKind, SymbolRelationshipKind};
pub use local::{
    AnonymousCallableParameterSymbol, AnonymousCallableParameterSymbolId, AnonymousCallableSymbol,
    AnonymousCallableSymbolId, AnyLocalSymbolId, LocalBindingSymbol, LocalBindingSymbolId,
    LocalConstantSymbol, LocalConstantSymbolId, LocalScope, LocalScopeBoundary, LocalScopeId,
    LocalSymbolBuildError, LocalSymbolKey, LocalSymbolRegionId, LocalSymbolRegionKey,
    LocalSymbolRegionRole, LocalSymbolSnapshot, LocalSymbolSnapshotBuilder,
    LocalSymbolSnapshotCheckpoint, PostconditionResultSymbol, PostconditionResultSymbolId,
};
pub use member::{
    MemberCollectionBuildError, MemberEntry, MemberLookupIndex, MemberLookupResult, MemberValidity,
    MemberVisibility, NameAccess, TypedMemberCollection,
};
pub use name::SymbolName;
pub use origin::SymbolOrigin;
pub use product::{
    ProductIdentity, ProductKind, ProductSemantics, ProductTestEntry, TestExecutionConstraint,
    TestResultShape,
};
pub use provider::{SymbolProvider, SymbolRecordId};
pub use recognized::{RecognizedStandardLibraryDeclarationMatch, RecognizedStandardLibraryDeclarations};
pub use record::{
    CallableContractSymbol, CallableOverloadSymbol, CallableParameterDefaultProviderSymbol,
    CallableParameterSymbol, CompilerKnownEnvironmentSymbol, ConstantSymbol, ConstructorSymbol,
    DestructorSymbol, FinalizerSymbol, FunctionSymbol, GenericConstParameterSymbol,
    GenericTypeParameterSymbol, ImplementationOverloadSymbol, InherentImplementationSymbol,
    InherentTypeMemberSymbol, ModuleSymbol, NamedTraitImplementationSymbol, PackageSymbol,
    PredicateParameterSymbol, PredicateSymbol, ReceiverParameterSymbol, ScopeEnterSymbol,
    ScopeExitSymbol, StaticSymbol, StructFieldDefaultProviderSymbol, StructFieldSymbol,
    StructSymbol, TraitCallableFulfillmentSymbol, TraitCallableMemberSymbol,
    TraitConstantFulfillmentSymbol, TraitConstantMemberSymbol, TraitDestructorRequirementSymbol,
    TraitFinalizerRequirementSymbol, TraitPredicateFulfillmentSymbol, TraitPredicateMemberSymbol,
    TraitScopeEnterFulfillmentSymbol, TraitScopeEnterRequirementSymbol,
    TraitScopeExitFulfillmentSymbol, TraitScopeExitRequirementSymbol, TraitSymbol,
    TraitTypeFulfillmentSymbol, TraitTypeMemberSymbol, TrustedCapabilitySymbol,
    TypeCallableMemberSymbol, UnionPayloadDefaultProviderSymbol, UnionPayloadFieldSymbol,
    UnionSymbol, UnionVariantSymbol, UnnamedTraitImplementationSymbol,
};
pub use relationship::RuntimeDefaultPresence;
pub use runtime_default::DefaultValueProvider;
pub use semantic::CallableSignatureTemplateError;
pub use semantic::{
    CallableCapabilityRequirement, CallableContractClause, CallableContractClauseKind,
    CallableContractClauseValue, CallableContractExpressionTemplate, CallableContractSet,
    CallableContractTemplate, CallableContractTemplateQuery, CallableContractTypeQuery,
    CallableContractsQuery, CallableEffectRequirement, CallableExecutionContract,
    CallableExecutionDomain, CallableExecutionEvidence, CallableExecutionObligation,
    CallableExecutionOrigin, CallableExecutionPromise, CallableExecutionRequirement,
    CallableExecutionTarget, CallableInvocation, CallableOverloadTemplateQuery,
    CallableParameterDefaultQuery, CallableParameterDefaultSurface,
    CallableParameterDefaultTemplateQuery, CallableParameterDefaultValue,
    CallableParameterSignature, CallableParameterTypeTemplate, CallablePhaseBehavior,
    CallablePhaseBehaviors, CallablePredicateContractsQuery, CallableResultDependenciesQuery,
    CallableSignature, CallableSignatureQuery, CallableSignatureTemplate, CallableTypeDirectiveKey,
    CallableTypeTemplate, CheckedCallableParameterDefault, CheckedConstraint,
    CheckedConstraintKind, CheckedStructFieldDefault, CheckedUnionPayloadDefault,
    ConstantDeclaredTypeQuery, ConstantDefinition, ConstantDefinitionQuery,
    ConstantDefinitionState, ConstantExpressionExpectedType, ConstantExpressionOccurrence,
    ConstantExpressionOccurrenceKey, ConstantInstanceKey, CurrentRunCancellation,
    DeclarationCapabilityTemplate, DeclarationDirectivesQuery, DeclarationExpressionTemplate,
    DeclarationPredicateClauseKind, DeclaredCopyContract, DeclaredLayoutMode, DeclaredStorageShape,
    DeclaredStructStorageMember, DeclaredTypeRepresentation, DeclaredUnionStorageMember,
    DeclaredUnionStorageVariant, DeclaredUnionTag, DirectiveArgumentName,
    DirectiveArgumentTemplate, DirectiveAttachment, DirectiveKind, DirectiveSurface,
    DirectiveTemplate, EXECUTION_CONDITION_WORK_LIMIT, ErrorCallableParameterDefault,
    ErrorConstantDefinition, ErrorStructFieldDefault, ErrorUnionPayloadDefault,
    ExecutionProofFailure, ExecutionProofKey, ExecutionProperty, ForeignCallableContract,
    ForeignCallableDirection, ForeignStaticContract, GenericArgumentTemplate,
    GenericConstParameterDeclaredTypeQuery, GenericConstraintObligationKey,
    GenericConstraintSatisfactionQuery, GenericConstraintSet, GenericConstraintTemplate,
    GenericConstraintsQuery, GenericDeclarationTemplate, GenericDeclarationTemplateQuery,
    GenericTypeConstraintsQuery, ImplementationAmbiguity, ImplementationAmbiguityError,
    ImplementationCandidate, ImplementationCandidateError, ImplementationCandidateSet,
    ImplementationCandidateSetError, ImplementationCandidateSetQuery,
    ImplementationCoherenceDomainKey, ImplementationCoherenceEvidence,
    ImplementationCoherenceEvidenceError, ImplementationCoherenceKey,
    ImplementationCoherenceParticipant, ImplementationCoherenceQuery, ImplementationHeadTemplate,
    ImplementationHeadTemplateQuery, ImplementationOverloadTemplateQuery,
    ImplementationParticipationEvidence, ImplementationParticipationKind,
    ImplementationParticipationQuery, ImplementationParticipationSet,
    ImplementationParticipationSetError, ImplementationRequirementKey, ImplementationSelection,
    ImplementationSelectionCandidate, ImplementationSelectionQuery, ImplementationSubject,
    ImplementationSubjectQuery, ImplementationSubjectTemplate, ImplementedTraitApplicationQuery,
    InherentTypeMemberValueQuery, ModuleContributionGate, ModuleReExport, ModuleSurface,
    ModuleSurfaceQuery, ModuleUsing, NativeLinkKind, NativeLinkRequirement, NativeSymbolBinding,
    NativeSymbolContract, NativeSymbolIdentity, NativeSymbolPresence, NeverCancelSymbolCompletion,
    OverloadArmTemplate, OverloadSignatureTemplate, ParticipatingImplementation,
    PredicateDefinitionQuery, PredicateDefinitionState, PredicateDomain,
    PredicateParameterTemplate, PredicateSemanticSummary, PredicateSignatureTemplate,
    PredicateSignatureTemplateQuery, ProofOutcome, ReceiverMode, ReceiverParameterSignature,
    RuntimeDefaultBehavior, RuntimeDefaultCapabilityRequirement, RuntimeDefaultEffectRequirement,
    RuntimeDefaultGenericArguments, RuntimeDefaultGenericContext, RuntimeDefaultOwnership,
    RuntimeDefaultProviderInput, RuntimeDefaultTemplateReference, RuntimeDefaultTrustedObligation,
    SemanticQueryContract, SourceCallableContractTemplate, StaticDeclaredTypeQuery,
    StaticInstanceKey, StaticInstanceTemplate, StaticInstanceTemplateId,
    StaticInstanceTemplateQuery, StaticReferenceSelection, StaticStorageDuration,
    StructFieldDefaultQuery, StructFieldDefaultSurface, StructFieldDefaultTemplateQuery,
    StructFieldDefaultValue, StructFieldTypeQuery, SymbolCompletionEvaluator,
    SymbolCompletionLevel, SymbolCompletionPlan, SymbolCompletionPlanError, SymbolCompletionQuery,
    SymbolCompletionUnit, SymbolQueryContract, SymbolQueryKind, SymbolQueryRequest,
    TargetDependency, TargetInput, TargetInputs, TargetLayoutDependency, TargetPropertyDependency, TargetTrailingLayout, TraitApplicationTemplate, TraitConstantFulfillmentDeclaredTypeQuery,
    TraitConstantFulfillmentDefinitionQuery, TraitConstantMemberDeclaredTypeQuery,
    TraitConstantMemberDefinitionQuery, TraitConstraintDispatch, TraitImplementationConformance,
    TraitImplementationConformanceQuery, TraitMemberFulfillmentId, TraitMemberRequirementId,
    TraitPredicateFulfillmentDefinitionQuery, TraitPredicateMemberDefinitionQuery,
    TraitRequirementConformance, TraitRequirementResolution, TraitTypeFulfillmentValueQuery,
    TrustedCapabilityRequirement, TypeAssociatedImplementation, TypeAssociatedLifecycleMember,
    TypeAssociatedLifecycleSlot, TypeAssociatedMember, TypeAssociatedMemberOrigin,
    TypeAssociatedSurface, TypeAssociatedSurfaceBuildError, TypeExpressionTemplate, TypeLifecycle,
    UnevaluatedDefaultTemplate, UnionPayloadDefaultSurface, UnionPayloadDefaultValue,
    UnionPayloadFieldDefaultQuery, UnionPayloadFieldDefaultTemplateQuery,
    UnionPayloadFieldTypeQuery, check_execution_proof_dependencies,
};
pub use surface_kind::catalog_declaration_symbol_kind;
pub use value::{
    common_cell_changes, CapturedCallable, CapturedDeferredInvocation, CapturedFailureOutcome,
    CapturedReportPayload, CapturedValueOutcome, CapturedValueOperation, CapturedValueTemplate,
    DependencyFailureKind, FailureOutcome, NormalOutcome, StorageEffect, BorrowKind, CallableAbi,
    CallableConstness, CallableDefinitionId, CallableDependencyContracts, CallableExecution,
    CallableInstanceData, CallableInstanceId, CallableParameterData, CallableParameterMode,
    CallableParameterName, CallablePosition, CallableTrust, CallableTypeData,
    ConstantBinaryOperation, ConstantProjection, ConstantProjectionKind, ConstantTermData,
    ConstantTermId, ConstantUnaryOperation, ConstantValueData, ConstantValueId, ConstantValueKind,
    DependencyBorrowRelation, DependencyCallInput, DependencyCallOutput,
    DependencyContractTemplateData, DependencyContractTemplateId, DependencyEffectOutcomes,
    DependencyGuard, DependencyMutationKind, DependencyOwnedResult, DependencyOwnedTransfer,
    DependencyValuePreservation, DependencyProjection, DependencyReferenceKind,
    DependencyReferenceProvenance, DependencyRequirement, DependencyRequirementKind,
    DependencyEffectInvocation, DependencyStorageEffect, DependencyStoredValue,
    DependencyStoredValuePath, DependencySubject, DependencySubjectRoot, DependencyWitnessCarrier,
    DependencyWitnessSupport, GenericArgument, GenericArgumentKind, GenericBinding, GenericOwnerId,
    GenericSubstitutionData, GenericSubstitutionId, GenericSubstitutionShapeError,
    GuardedDependencyRequirement, ImplementationInstanceData, ImplementationInstanceId,
    IntegerConstant, IntegerSign, LifecycleObligationKind, NumericTruncation,
    PredicateInstanceData, RealConstantBits, IdMap, SelfTypeContext, SemanticDecoder,
    SemanticFamily, SemanticId, SemanticIds, SemanticValue, SemanticValueKind, SemanticValueStore,
    SemanticValueStoreCreateError, SemanticReference, SemanticVisitor, SymbolIds, UncheckedIds,
    SemanticValueStoreError, SemanticValueStoreId, TargetSizedIntegerType, TraitApplicationData,
    StaticReferenceId, TraitApplicationId, TypeData, TypeId,
};
pub use version::PackageVersion;

pub use bray_symbols_derive::SemanticValue;
