mod builder;
mod capture;
mod cleanup;
mod flow;
mod guard;
pub use guard::{PathGuard, PathGuarded};
mod initialization;
pub use initialization::{StorageInitialization, StorageMoves};
mod liveness;
mod model;
mod observation;
mod parts;
mod path;
pub use path::StoragePath;
mod reference;
pub use reference::{StorageReferencePath, StorageReferenceStep};
mod plan;
mod query;
mod replacement;
mod retention;
mod scope;
mod shape;
mod target;
mod transition;
mod value;

pub use capture::{
    StorageCapturedEffects, StorageCapturedTransition, StorageCapturedValue, StorageContents, StorageDeferredProducer,
    StorageDeferredTransition, StorageDischarge, StorageEffect, StorageEffectRow, merge_storage_bindings,
    merge_storage_contents, selected_storage_values, storage_selector_parent, storage_value_subtree,
};
pub use value::{
    ReportDependencies, StorageAddressValue, StorageDependencyCompleteness, StorageMutationTarget,
    StorageTargetRetirement, StorageValueBinding, StorageValueRetirement,
};

pub use target::{StorageOrigin, StorageTarget};
pub use transition::{
    StorageSnapshotRoot, StorageValueBoundary, StorageValueCapture, StorageValueDestination, StorageValueInput,
    StorageValueTransition, StorageWriteInput, merge_storage_value_captures, merge_storage_value_transitions,
};

pub use builder::{StoragePlanBuildError, StoragePlanBuilder};
pub use flow::{
    AnalysisEdgeId, AnalysisOperationId, StorageCleanupEntry, StorageCleanupRemainder, StorageCleanupSchedule,
    StorageExitDecision, StorageExitPoint, StorageFlow, StorageFlowBuildError, StorageOperationDecision,
    StorageOperationStatus, StorageOutcomeRows, StorageStateTarget, StorageSuspensionState,
};
pub use liveness::{LastUse, LiveAcrossScope, LiveAcrossSuspension, Liveness, LivenessBuildError, OwnerRetention};
pub use model::{
    BorrowCapabilityId, StorageAccess, StorageAccessId, StorageAccessRoot, StorageAlternativeId, StorageIdentity,
    StorageIdentityId, StorageProjection, StorageRelationship,
};
pub use observation::{
    SnapshotObservations, StablePointeeObservations, StorageCleanupAction, StorageCleanupActionKind, StorageCompletion,
    StorageFailureWrites, StorageMutation, StorageObservationKind, StorageObservationTransition, StorageObservedTarget,
    StorageTaskOutcome,
};
pub use parts::{StorageCleanupPart, StorageCleanupProjection, StorageCleanupProjectionKind, StorageProtocolCall};
pub use plan::{
    BorrowCapabilityOrigin, PlannedBorrowCapability, StorageAccessPlan, StorageAccessPlanRole, StorageAccessPurpose,
    StorageAlternative, StorageBinding, StorageBindingTarget, StoragePlan, StorageValueConsumptionPhase,
};
pub use replacement::{StorageReplacementDecision, StorageReplacementState};
pub use scope::{
    StorageScope, StorageScopeBuildError, StorageScopeOwners, scoped_exit_completes_result,
    storage_expression_republishes_destructor_receiver, storage_identity_is_destructor_receiver,
    storage_identity_transfers_at_unit_exit,
};
pub use shape::StorageCleanupType;
