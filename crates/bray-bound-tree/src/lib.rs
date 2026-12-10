//! Source-correlated semantic trees after name binding.

#![forbid(unsafe_code)]

mod asynchronous;
mod behavior;
mod bound_unit;
mod control;
mod declared_type;
mod dependency;
mod dependency_table;
mod identity;
mod lifecycle;
mod literal;
mod memory;
mod node;
mod origin;
mod pattern;
mod refinement;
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
    AsyncAnalysisBuildError, AsyncCleanupPhases, AsyncStorageCleanupRequirement, AsyncStorageExitDecision,
    AsyncStorageExitDisposition, AsyncStorageExitRecoveryCause, AsyncStorageRequirement, AsyncSuspensionKind,
    AsyncSuspensionPoint, AsyncTaskOperation, AsyncTaskOperationKind, CheckedAsync,
};
pub use behavior::{
    BodyBehaviorCall, BodyBehaviorContributions, BodyBehaviorPhase, CheckedBodyBehavior, TrustedCapabilityUse,
};
pub use bound_unit::{BoundUnit, BoundUnitRoot};
pub use control::{CheckedControlFlow, ControlCompletion, ControlCompletionKind};
pub use declared_type::{
    DeclaredValueTypeConstraint, DeclaredValueTypeConstraintKind, DeclaredValueTypeEvidence,
    DeclaredValueTypeTemplates, DeclaredValueTypeTerm,
};
pub use dependency::{
    BoundDependencyContract, BoundDependencyContractId, BoundDependencyGuard, BoundDependencyRequirement,
    BoundDependencyRequirementKind, BoundDependencySubject, DependencyContractInstantiationContext,
    DependencyContractInstantiationError, GuardedBoundDependencyRequirement, LifecycleObligationId, ScopedCapabilityId,
};
pub use dependency_table::{
    BoundCallDependencyContracts, BoundCallFailure, BoundCallReference, BoundCallReport, BoundCallReportPart,
    BoundCallReports, BoundCallStorage, BoundDeferredCallable, BoundReturnedValue, CallReportOutput,
    CheckedDependencyContracts, ConditionCallReferences, DependencyContractsBuildError,
};
pub use lifecycle::{CompletedFinalizer, LifecycleAction, LifecycleCallable, LifecyclePhase};
pub use literal::{CheckedLiteralValueEntry, CheckedLiteralValueTableBuildError, CheckedLiteralValues};
pub use memory::{
    AtomicFetchKind, CheckedMemoryOperation, CheckedMemoryOperationKind, CheckedMemoryOperations,
    CheckedMemoryOperationsBuildError, InlineAssemblyConstraint, InlineAssemblyConstraintError, InlineAssemblyContract,
    InlineAssemblyContractError, InlineAssemblyEmptyEntry, InlineAssemblyOperand, InlineAssemblyOperandKind,
    InlineAssemblyOperandPart, InlineAssemblyOrdinalSequence, InlineAssemblySymbol, InlineAssemblyTypeMismatch,
    MAX_INLINE_ASSEMBLY_OPERANDS, MemoryAddressKind, MemoryCopyKind, MemoryLayoutQueryKind, MemoryOffsetUnit,
    MemoryOperationDecision, MemoryOperationStatus, MemoryOrder, MemoryReadKind, PointerAddressComparison,
    VolatileAddressSpace,
};
pub use node::{
    AnyBoundNodeId, BoundAnonymousCallableExpression, BoundArgument, BoundAssignmentExpression,
    BoundAssignmentOperator, BoundAwaitExpression, BoundAwaitResolution, BoundBinaryExpression, BoundBlock,
    BoundBlockExpression, BoundBlockId, BoundBlockItem, BoundBoxConstructionExpression, BoundCallExpression,
    BoundCallResolution, BoundCallResult, BoundCallableBody, BoundCallableBodyId, BoundCallableBodyKind,
    BoundCallableTarget, BoundControlTransferExpression, BoundControlTransferKind, BoundConversionExpression,
    BoundErrorCallExpression, BoundErrorCallableBody, BoundErrorConversionExpression, BoundErrorExpression,
    BoundExecutionSite, BoundExpression, BoundExpressionId, BoundForExpression, BoundFutureComposition,
    BoundFutureConstruction, BoundGeneratorExpression, BoundGenericArgument, BoundIterationSource,
    BoundLeadingDotVariantExpression, BoundLiteralExpression, BoundLiteralKind, BoundLocalBinding, BoundLocalConstant,
    BoundMatchArm, BoundMatchExpression, BoundMemberAccessExpression, BoundMemberSelector, BoundNameExpression,
    BoundNodeKind, BoundOperator, BoundPattern, BoundPatternEntry, BoundPatternEntryKind, BoundPatternId,
    BoundPatternKind, BoundPatternLiteral, BoundPatternMode, BoundPatternReferenceExpression, BoundPatternTarget,
    BoundReferenceTarget, BoundResolvedCall, BoundSliceBounds, BoundStructConstructionExpression,
    BoundStructFieldInitializer, BoundStructuredExpression, BoundStructuredExpressionKind,
    BoundTraitQualifiedMemberExpression, BoundTypeReference, BoundUnaryExpression, BoundUnqualifiedVariantExpression,
    BoundUnresolvedReferenceExpression, BoundUnresolvedReferenceKind, ExactBoundNodeId, IterationSourceMode,
};
pub use origin::{BoundNodeOrdinal, BoundNodeOrigin, BoundSynthesisRole, SynthesizedBoundNodeOrigin};
pub use pattern::{
    CheckedPatterns, MatchCoverageEntry, PatternBindingTypeEntry, PatternCheckEntry, PatternLiteralPredicate,
    PatternOperation, PatternPredicate, PatternProjection, PatternRefutability,
};
pub use refinement::{
    CheckedRefinements, Refinement, RefinementKind, RefinementOccurrence, RefinementSetBuildError, StorageInvalidation,
    StorageMutationScope, StoragePointeeChange,
};
pub use selection::{
    CallableCandidateTemplate, CallableCandidateTemplateState, CallableCandidateTemplates,
    CallableDeclarationCandidateTemplate, CallableDeclarationTemplate, CallableParameterDefaultTemplate,
    CallableValueCandidateTemplate, CandidateAbsence, CheckedSemanticSelections, ConstructionInputId,
    ConstructionTarget, ConversionTarget, ExpressionCandidateSet, IndexTarget, MemberTarget, OperationCandidateSource,
    OperatorTarget, PredicateCandidateTemplate, SelectedArgument, SelectedCall, SelectedCompoundAssignment,
    SelectedConstruction, SelectedConstructionInput, SelectedConversion, SelectedImplementationWitness, SelectedInput,
    SelectedIterationProtocolOperation, SelectedIterationSource, SelectedIterationTypes, SelectedOperation,
    SelectedPredicateApplication, SelectedPredicateArgument, SelectedPropagation, SelectedPropagationBoundary,
    SelectedReceiver, SelectedScopedUse, SelectionKind, SemanticSelection, SemanticSelectionEntry,
    SemanticSelectionTableBuildError,
};
pub use semantic::{
    CheckedBodySemantics, CheckedExpressionSemantics, SemanticSnapshotBuildError, SemanticSnapshotInputKind,
};
pub use storage::{
    AnalysisEdgeId, AnalysisOperationId, BorrowCapabilityId, BorrowCapabilityOrigin, LastUse, LiveAcrossScope,
    LiveAcrossSuspension, Liveness, LivenessBuildError, OwnerRetention, PathGuard, PathGuarded,
    PlannedBorrowCapability, ReportDependencies, SnapshotObservations, StablePointeeObservations, StorageAccess,
    StorageAccessId, StorageAccessPlan, StorageAccessPlanRole, StorageAccessPurpose, StorageAccessRoot,
    StorageAddressValue, StorageAlternative, StorageAlternativeId, StorageBinding, StorageBindingTarget,
    StorageCapturedEffects, StorageCapturedTransition, StorageCapturedValue, StorageCleanupAction,
    StorageCleanupActionKind, StorageCleanupEntry, StorageCleanupPart, StorageCleanupProjection,
    StorageCleanupProjectionKind, StorageCleanupRemainder, StorageCleanupSchedule, StorageCleanupType,
    StorageCompletion, StorageContents, StorageDeferredProducer, StorageDeferredTransition,
    StorageDependencyCompleteness, StorageDischarge, StorageEffect, StorageEffectRow, StorageExitDecision,
    StorageExitPoint, StorageFailureWrites, StorageFlow, StorageFlowBuildError, StorageIdentity, StorageIdentityId,
    StorageInitialization, StorageMoves, StorageMutation, StorageMutationTarget, StorageObservationKind,
    StorageObservationTransition, StorageObservedTarget, StorageOperationDecision, StorageOperationStatus,
    StorageOrigin, StorageOutcomeRows, StoragePath, StoragePlan, StoragePlanBuildError, StoragePlanBuilder,
    StorageProjection, StorageProtocolCall, StorageReferencePath, StorageReferenceStep, StorageRelationship,
    StorageReplacementDecision, StorageReplacementState, StorageScope, StorageScopeBuildError, StorageScopeOwners,
    StorageSnapshotRoot, StorageStateTarget, StorageSuspensionState, StorageTarget, StorageTargetRetirement,
    StorageTaskOutcome, StorageValueBinding, StorageValueBoundary, StorageValueCapture, StorageValueConsumptionPhase,
    StorageValueDestination, StorageValueInput, StorageValueRetirement, StorageValueTransition, StorageWriteInput,
    merge_storage_bindings, merge_storage_contents, merge_storage_value_captures, merge_storage_value_transitions,
    scoped_exit_completes_result, selected_storage_values, storage_expression_republishes_destructor_receiver,
    storage_identity_is_destructor_receiver, storage_identity_transfers_at_unit_exit, storage_selector_parent,
    storage_value_subtree,
};
pub use template::{
    CheckedTemplate, CheckedTemplateBehavior, CheckedTemplateCapability, CheckedTemplateConstantUsage,
    CheckedTemplateDispatch, CheckedTemplateEffect, CheckedTemplateExecution, CheckedTemplateExecutionRequirement,
    CheckedTemplateIndexCall, CheckedTemplateInput, CheckedTemplateInputId, CheckedTemplateInputKind,
    CheckedTemplateKind, CheckedTemplateLoopBody, CheckedTemplateNode, CheckedTemplateNodeId, CheckedTemplateOperation,
    CheckedTemplatePostcondition, CheckedTemplateShortCircuitKind, CheckedTemplateTemporary,
    CheckedTemplateTemporaryId, CheckedTemplateTrustedObligation, CheckedTemplateWitness,
};
pub use tree::{
    BoundTree, BoundTreeBuildError, BoundTreeBuilder, BoundTreeCheckpoint, BoundWalkControl, BoundWalkEvent,
    BoundWalkOutcome, walk_bound_tree, walk_bound_unit_view,
};
pub use typing::{CheckedExpressionTypes, ExpressionTypeEntry, ExpressionTypeResult, ExpressionTypeStatus};
pub use unit::{
    AnonymousCallableUnitKey, BoundSourceAnchor, BoundUnitId, BoundUnitIdentity, BoundUnitKey, BoundUnitKeyData,
    BoundUnitKind, DeclaredBoundUnitKey,
};
pub use view::BoundUnitView;

pub use unwind::{CheckedUnwind, UnwindBehavior};

mod generator;
pub use generator::GeneratorObservations;
