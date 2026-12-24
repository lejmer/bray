//! Source-correlated semantic trees after name binding.

#![forbid(unsafe_code)]

mod asynchronous;
mod behavior;
mod bound_unit;
mod declared_type;
mod identity;
mod lifecycle;
mod literal;
mod memory;
mod node;
mod origin;
mod pattern;
mod selection;
mod semantic;
mod storage;
mod template;
#[cfg(test)]
mod test_support;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
mod tree;
mod typing;
mod unit;
mod unwind;
mod view;

pub use asynchronous::{
    AsyncCleanupPhases, AsyncStorageCleanupRequirement, AsyncStorageExitRecoveryCause, AsyncStorageRequirement,
    AsyncTaskOperationKind,
};
pub use behavior::{BodyBehaviorCall, BodyBehaviorContributions, BodyBehaviorPhase, CheckedBodyBehavior};
pub use bound_unit::{BoundUnit, BoundUnitRoot};
pub use declared_type::{
    DeclaredValueTypeConstraint, DeclaredValueTypeConstraintKind, DeclaredValueTypeEvidence,
    DeclaredValueTypeTemplates, DeclaredValueTypeTerm,
};
pub use lifecycle::{LifecycleAction, LifecycleCallable, LifecyclePhase, SlotBufferLifecycle};
pub use literal::{CheckedLiteralValueEntry, CheckedLiteralValues};
pub use memory::{
    AtomicFetchKind, CheckedMemoryOperation, CheckedMemoryOperationKind, CheckedMemoryOperations,
    InlineAssemblyConstraint, InlineAssemblyConstraintError, InlineAssemblyContract, InlineAssemblyContractError,
    InlineAssemblyOperand, InlineAssemblyOperandKind, InlineAssemblyOperandPart, InlineAssemblyOrdinalSequence,
    InlineAssemblySymbol, InlineAssemblyTypeMismatch, MAX_INLINE_ASSEMBLY_OPERANDS, MemoryAddressKind, MemoryCopyKind,
    MemoryLayoutQueryKind, MemoryOffsetUnit, MemoryOrder, MemoryReadKind, PointerAddressComparison,
    VolatileAddressSpace,
};
pub(crate) use node::ExactBoundNodeId;
pub use node::{
    AnyBoundNodeId, BoundAnonymousCallableExpression, BoundArgument, BoundAssignmentExpression,
    BoundAssignmentOperator, BoundAwaitExpression, BoundAwaitResolution, BoundBinaryExpression, BoundBlock,
    BoundBlockExpression, BoundBlockId, BoundBlockItem, BoundBoxConstructionExpression, BoundCallExpression,
    BoundCallResult, BoundCallableBody, BoundCallableBodyId, BoundCallableBodyKind, BoundCallableTarget,
    BoundControlTransferExpression, BoundControlTransferKind, BoundConversionExpression, BoundErrorCallExpression,
    BoundErrorConversionExpression, BoundErrorExpression, BoundExecutionSite, BoundExpression, BoundExpressionId,
    BoundForExpression, BoundFutureConstruction, BoundGeneratorExpression, BoundGenericArgument, BoundIterationSource,
    BoundLeadingDotVariantExpression, BoundLiteralExpression, BoundLiteralKind, BoundLocalBinding, BoundLocalConstant,
    BoundMatchArm, BoundMatchExpression, BoundMemberAccessExpression, BoundMemberSelector, BoundNameExpression,
    BoundNodeKind, BoundOperator, BoundPattern, BoundPatternEntry, BoundPatternEntryKind, BoundPatternId,
    BoundPatternKind, BoundPatternLiteral, BoundPatternMode, BoundPatternReferenceExpression, BoundPatternTarget,
    BoundReferenceTarget, BoundResolvedCall, BoundSliceBounds, BoundStructConstructionExpression,
    BoundStructFieldInitializer, BoundStructuredExpression, BoundStructuredExpressionKind,
    BoundTraitQualifiedMemberExpression, BoundTypeReference, BoundUnaryExpression, BoundUnqualifiedVariantExpression,
    BoundUnresolvedReferenceExpression, BoundUnresolvedReferenceKind, EntryInput, IterationSourceMode,
};
pub use origin::{BoundNodeOrdinal, BoundNodeOrigin, BoundSynthesisRole};
pub use pattern::{
    CheckedPatterns, MatchCoverageEntry, PatternBindingTypeEntry, PatternCheckEntry, PatternLiteralPredicate,
    PatternOperation, PatternPredicate, PatternProjection, PatternRefutability,
};
pub use selection::{
    CallableCandidateTemplate, CallableCandidateTemplateState, CallableCandidateTemplates,
    CallableDeclarationCandidateTemplate, CallableDeclarationTemplate, CallableParameterDefaultTemplate,
    CallableValueCandidateTemplate, CandidateAbsence, CheckedSemanticSelections, ConstructionInputId,
    ConstructionTarget, ConversionTarget, ExpressionCandidateSet, IndexTarget, MemberTarget, OperationCandidateSource,
    OperatorTarget, PredicateCandidateTemplate, SelectedArgument, SelectedCall, SelectedCallableReference,
    SelectedCompoundAssignment, SelectedConstruction, SelectedConstructionInput, SelectedConversion,
    SelectedImplementationWitness, SelectedInput, SelectedIterationProtocolOperation, SelectedIterationSource,
    SelectedIterationTypes, SelectedOperation, SelectedPropagation, SelectedPropagationBoundary, SelectedReceiver,
    SelectedScopedUse, SelectedTraitView, SelectionKind, SemanticSelection, SemanticSelectionEntry, TraitViewDispatch,
};
pub use semantic::CheckedExpressionSemantics;
pub use storage::{
    BorrowCapabilityId, BorrowCapabilityOrigin, CheckedStorageCleanup, PlannedBorrowCapability, RawPlaceAccess,
    StorageAccess, StorageAccessId, StorageAccessPlan, StorageAccessPurpose, StorageAccessRoot, StorageAlternative,
    StorageBinding, StorageBindingTarget, StorageCleanupPart, StorageCleanupProjection, StorageCleanupProjectionKind,
    StorageCleanupType, StorageIdentity, StorageIdentityId, StoragePath, StoragePlan, StoragePlanBuilder,
    StorageProjection, StorageProtocolCall, StorageReferencePath, StorageReferenceStep, StorageRelationship,
    StorageScope, StorageScopeOwners, StorageValueConsumptionPhase, scoped_exit_completes_result,
    storage_expression_republishes_destructor_receiver, storage_identity_is_destructor_receiver,
    storage_identity_transfers_at_unit_exit,
};
pub(crate) use storage::{StorageAccessPlanRole, StorageAlternativeId};
pub use template::{
    CheckedTemplate, CheckedTemplateBehavior, CheckedTemplateConstantUsage, CheckedTemplateDispatch,
    CheckedTemplateExecution, CheckedTemplateExecutionRequirement, CheckedTemplateIndexCall, CheckedTemplateInput,
    CheckedTemplateInputId, CheckedTemplateInputKind, CheckedTemplateKind, CheckedTemplateLoopBody,
    CheckedTemplateNode, CheckedTemplateNodeId, CheckedTemplateOperation, CheckedTemplateShortCircuitKind,
    CheckedTemplateTemporary, CheckedTemplateTemporaryId,
};
pub use tree::{
    BoundTree, BoundTreeBuildError, BoundTreeBuilder, BoundTreeCheckpoint, BoundWalkControl, BoundWalkEvent,
    BoundWalkOutcome, walk_bound_tree, walk_bound_unit_view,
};
pub use typing::{CheckedExpressionTypes, ExpressionTypeEntry, ExpressionTypeResult, ExpressionTypeStatus};
pub use unit::{BoundUnitId, BoundUnitIdentity, BoundUnitKey, BoundUnitKeyData, BoundUnitKind};
pub use view::BoundUnitView;

mod generator;
pub use generator::GeneratorObservations;
