//! Backend-independent Bray mid-level intermediate representation.
//!
//! MIR construction authority stays with `bray-mir-construction`, so this crate does not reexport
//! it and a crate without that dependency cannot name it here.
//!
//! ```compile_fail
//! // Fails to compile while the capability stays unreachable through this crate.
//! use bray_ir::MirConstructionCapability;
//! ```

#![forbid(unsafe_code)]

mod block;
mod continuation;
mod control;
mod effect;
mod frame;
mod helper;
mod id;
mod nullable;
mod operation;
mod predicate;
mod reference;
mod source;
mod storage;
mod target;
#[cfg(test)]
mod test_support;
mod types;
mod unit;
mod value;
mod walk;

pub use block::{MirBlock, MirBlockKind};
pub use bray_bound_tree::{
    BoundUnitKey, ConstructionInputId, ConstructionTarget, ConversionTarget, PatternOperation, PatternPredicate,
    PatternProjection, SelectedConversion,
};
pub use continuation::MirCleanupContinuation;
pub use control::{
    MirCallReportEdge, MirCleanupCollection, MirCleanupEdge, MirCleanupPhase, MirCleanupState, MirEdge,
    MirInlineAssemblyTerminator, MirPatternPredicate, MirRunResultEdges, MirRunResultVariants, MirSuspensionKind,
    MirSwitchCase, MirTerminator, MirTerminatorKind,
};
pub use effect::{MirPlaceEffect, MirSuccessor};
pub use frame::{MirFrameComposition, MirFrameDescriptor, MirFrameReference, MirFrameRetention, MirFrameState};
pub use helper::{MirHelperReference, MirStandardLibraryHelper};
pub use id::{MirBlockId, MirFrameStateId, MirOperationId, MirStorageId, MirUnitId, MirValueId};
pub use nullable::{MirNullableQuery, MirNullableQueryKind};
pub use operation::{
    MirAggregate, MirAggregateKind, MirAsyncOperation, MirBinaryOperator, MirConstruction, MirConstructionInput,
    MirFrameInitializer, MirHostOperation, MirMemoryOperation, MirNumericConversionKind, MirOperation,
    MirOperationCommit, MirOperationContract, MirOperationKind, MirOutgoingOwner, MirPanicCause, MirStoreKind,
    MirTaskTerminalState, MirTextOperation, MirTextOperationKind, MirUnaryOperator,
};
pub use predicate::{MirPredicateKey, MirPredicateReference};
pub use reference::{
    MirAnonymousCallableReference, MirCall, MirCallArgument, MirCallTarget, MirCallableReference, MirCallableSelection,
    MirConstantCall, MirDefaultOwner, MirFieldReference, MirHiddenOwner, MirRuntimeReference, MirTraitViewEntry,
};
pub use source::{MirSourceAnchor, MirSourceOrigin};
pub use storage::{MirPlace, MirProjection, MirProjectionKind, MirStorage, MirStorageKind, named_place};
pub use target::MirTargetContract;
pub use unit::{
    MakeEndCalls, MirCapacityError, MirCleanupExit, MirCleanupPlan, MirCleanupReport, MirCleanupScalars, MirDropFlag,
    MirDropFlagStep, MirElementEnds, MirEndAction, MirExecutableTemplateId, MirExitCleanup, MirFrameStorages,
    MirGeneratedLifecycleKey, MirGeneratedLifecycleRole, MirImportedExecutableKey, MirInlineParameters, MirMatchedEnds,
    MirReconstructionMappings, MirRequiredProof, MirReverseLoop, MirScopeEnd, MirUnit, MirUnitBuilder, MirUnitKey,
    MirUnitKind, MirValidationError, MirValidationSite, MirValidationSubject, MirValueEnd, ReachOwnedTarget,
    append_cleanup_continuation, awaited_calls, complete_awaited_calls, directly_completing_body, elaborate_cleanup,
    enter_directly, inline_call, join_moved_slots, merge_awaited_call, possible_routes, predicate_borrows,
    propagated_slots, prune_cleanup, reachable_blocks, reconstruct_reachable, reconstruct_with_edits,
    suspends_only_in_awaited_calls, unobservable_shields,
};
pub use value::{MirImmediateValue, MirOperand, MirValue, MirValueOrigin};
pub use walk::{MirVisitControl, MirVisitor, for_each_operation_storage, for_each_terminator_storage, walk_mir_unit};
