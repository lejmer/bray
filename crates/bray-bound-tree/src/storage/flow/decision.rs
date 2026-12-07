use std::sync::Arc;

use bray_base::{shared_slice, sorted_unique_shared_slice};

use crate::{
    AnyBoundNodeId, BorrowCapabilityId, BoundExpressionId, StorageAccessId, StorageAccessPlan, StorageAccessPurpose,
    StorageScope,
};

/// The checker result for one evaluated storage operation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum StorageOperationStatus {
    /// Control flow cannot reach the operation.
    Unreachable,
    /// The operation satisfies its storage requirements.
    Valid,
    /// Earlier recovery prevents a complete decision.
    Recovered,
    /// The reached storage is not initialized on every incoming path.
    Uninitialized,
    /// The reached storage or substorage was previously moved.
    Moved,
    /// An active overlapping borrow forbids the operation.
    ConflictingBorrow,
    /// The operation requires mutation authority that is not available.
    MissingMutationAuthority,
    /// The operation requires ownership of storage reached only through a borrow.
    MissingOwnership,
    /// The variant that declares the selected payload field may be inactive.
    InactiveUnionPayload,
    /// Any other selected substorage is inactive on this control-flow path.
    InactiveProjection,
    /// The operation requires implicit copying for a non-copyable type.
    NotCopyable,
}

/// One source-correlated checked storage operation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StorageOperationDecision {
    plan: StorageAccessPlan,
    purpose: StorageAccessPurpose,
    borrow: Option<BorrowCapabilityId>,
    status: StorageOperationStatus,
}

impl StorageOperationDecision {
    /// Creates one checked operation decision.
    pub const fn new(
        plan: StorageAccessPlan,
        purpose: StorageAccessPurpose,
        borrow: Option<BorrowCapabilityId>,
        status: StorageOperationStatus,
    ) -> Self {
        Self { plan, purpose, borrow, status }
    }

    /// Returns the control-flow node where this operation takes effect.
    pub const fn node(self) -> AnyBoundNodeId {
        self.plan.node()
    }

    /// Returns the source expression supplying the accessed value.
    pub const fn expression(self) -> BoundExpressionId {
        self.plan.expression()
    }

    /// Returns the semantic storage operation.
    pub const fn purpose(self) -> StorageAccessPurpose {
        self.purpose
    }

    /// Returns the reached storage access.
    pub const fn access(self) -> StorageAccessId {
        self.plan.access()
    }

    /// Returns the exact checked access, including its invocation occurrence.
    pub const fn plan(self) -> StorageAccessPlan {
        self.plan
    }

    /// Returns the capability established by a borrow operation.
    pub const fn borrow(self) -> Option<BorrowCapabilityId> {
        self.borrow
    }

    /// Returns the checker result.
    pub const fn status(self) -> StorageOperationStatus {
        self.status
    }
}

/// Reachability, storage and borrow state immediately before a suspension.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct StorageSuspensionState {
    reachable: bool,
    occurrence: crate::BoundExecutionSite,
    initialization: crate::StorageInitialization,
    active_borrows: Arc<[BorrowCapabilityId]>,
    cleanup_retention: Arc<[crate::BoundDependencySubject]>,
    execution_retention: Arc<[crate::BoundDependencySubject]>,
    unavailable_dependencies: Arc<[(crate::BoundDependencySubject, crate::BoundDependencyRequirementKind)]>,
}

impl StorageSuspensionState {
    /// Creates one normalized suspension-state snapshot.
    pub fn new(
        occurrence: impl Into<crate::BoundExecutionSite>,
        initialization: crate::StorageInitialization,
        active_borrows: impl IntoIterator<Item = BorrowCapabilityId>,
        cleanup_retention: impl IntoIterator<Item = crate::BoundDependencySubject>,
    ) -> Self {
        Self {
            reachable: true,
            occurrence: occurrence.into(),
            initialization,
            active_borrows: sorted_unique_shared_slice(active_borrows),
            cleanup_retention: sorted_unique_shared_slice(cleanup_retention),
            execution_retention: Arc::default(),
            unavailable_dependencies: Arc::default(),
        }
    }

    /// Records that correlated control flow cannot reach this suspension.
    pub fn unreachable(occurrence: impl Into<crate::BoundExecutionSite>) -> Self {
        Self {
            reachable: false,
            ..Self::new(occurrence, Default::default(), [], [])
        }
    }

    /// Whether correlated control flow can reach this suspension.
    pub const fn is_reachable(&self) -> bool {
        self.reachable
    }

    /// Returns the exact suspension phase.
    pub const fn occurrence(&self) -> crate::BoundExecutionSite {
        self.occurrence
    }

    /// Returns which storage can hold a value before suspension.
    pub const fn initialization(&self) -> &crate::StorageInitialization {
        &self.initialization
    }

    /// Returns borrow capabilities active before suspension.
    pub fn active_borrows(&self) -> &[BorrowCapabilityId] {
        &self.active_borrows
    }

    /// Returns dependencies required until pending owners finish cleanup or transfer.
    pub fn cleanup_retention(&self) -> &[crate::BoundDependencySubject] {
        &self.cleanup_retention
    }

    /// Records the execution requirements retained and unavailable across reached paths.
    pub fn with_execution_dependencies(
        mut self,
        retained: impl IntoIterator<Item = crate::BoundDependencySubject>,
        unavailable: impl IntoIterator<Item = (crate::BoundDependencySubject, crate::BoundDependencyRequirementKind)>,
    ) -> Self {
        self.execution_retention = sorted_unique_shared_slice(retained);
        self.unavailable_dependencies = sorted_unique_shared_slice(unavailable);

        self
    }

    pub fn execution_retention(&self) -> &[crate::BoundDependencySubject] {
        &self.execution_retention
    }

    pub fn unavailable_dependencies(
        &self,
    ) -> &[(crate::BoundDependencySubject, crate::BoundDependencyRequirementKind)] {
        &self.unavailable_dependencies
    }
}

/// One lexical scope exit proven reachable by checked control flow.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StorageExitPoint {
    scope: StorageScope,
    exit: AnyBoundNodeId,
}

impl StorageExitPoint {
    /// Creates one lowering-reachable scope exit.
    pub const fn new(scope: StorageScope, exit: AnyBoundNodeId) -> Self {
        Self { scope, exit }
    }

    /// Returns the lexical scope being exited.
    pub const fn scope(self) -> StorageScope {
        self.scope
    }

    /// Returns the bound node that exits the scope.
    pub const fn exit(self) -> AnyBoundNodeId {
        self.exit
    }
}

/// Storage and borrow state that remains relevant at one lexical scope exit.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct StorageExitDecision {
    point: StorageExitPoint,
    scoped_exit: Option<BoundExpressionId>,
    cancellation_broadcast: Arc<[crate::StorageAccessId]>,
    lifecycle: crate::StorageCleanupSchedule,
    cleanup_recoveries: Arc<[crate::AsyncStorageExitDecision]>,
    initialization: crate::StorageInitialization,
    active_borrows: Arc<[BorrowCapabilityId]>,
    is_recovered: bool,
}

impl StorageExitDecision {
    /// Creates one normalized scope-exit decision.
    pub fn new(
        scope: StorageScope,
        exit: AnyBoundNodeId,
        initialization: crate::StorageInitialization,
        active_borrows: impl IntoIterator<Item = BorrowCapabilityId>,
        is_recovered: bool,
    ) -> Self {
        Self {
            point: StorageExitPoint::new(scope, exit),
            scoped_exit: None,
            cancellation_broadcast: Arc::from([]),
            lifecycle: crate::StorageCleanupSchedule::Fixed(Arc::from([])),
            cleanup_recoveries: Arc::from([]),
            initialization,
            active_borrows: sorted_unique_shared_slice(active_borrows),
            is_recovered,
        }
    }

    /// Returns the identity of this reached scope exit.
    pub const fn point(&self) -> StorageExitPoint {
        self.point
    }

    /// Returns the lexical scope being exited.
    pub const fn scope(&self) -> StorageScope {
        self.point.scope()
    }

    /// Returns the bound node whose completion or transfer exits the scope.
    pub const fn exit(&self) -> AnyBoundNodeId {
        self.point.exit()
    }

    /// Records the protocol exit that precedes this scope's lifecycle actions.
    pub fn with_scoped_exit(mut self, expression: Option<BoundExpressionId>) -> Self {
        assert!(
            expression.is_none_or(|expression| self.scope().unit() == expression.unit()),
            "scoped exit belongs to its lexical scope unit"
        );

        self.scoped_exit = expression;

        self
    }

    /// Returns the with expression whose entry owns this exit.
    pub const fn scoped_exit(&self) -> Option<BoundExpressionId> {
        self.scoped_exit
    }

    /// Retains the work and recovery selected by the reached cleanup phases.
    pub fn with_cleanup_selection(
        mut self,
        broadcast: impl IntoIterator<Item = StorageAccessId>,
        lifecycle: crate::StorageCleanupSchedule,
        recoveries: impl IntoIterator<Item = crate::AsyncStorageExitDecision>,
    ) -> Self {
        self.cancellation_broadcast = shared_slice(broadcast);
        self.lifecycle = lifecycle;
        self.cleanup_recoveries = sorted_unique_shared_slice(recoveries);

        self
    }

    /// Returns the ordered accesses from the reached cancellation phase.
    pub fn cancellation_broadcast(&self) -> &[crate::StorageAccessId] {
        &self.cancellation_broadcast
    }

    /// Returns accesses selected on at least one path into lifecycle resolution.
    pub fn lifecycle_resolution(&self) -> &[StorageAccessId] {
        self.lifecycle.accesses()
    }

    /// Returns the checked lifecycle schedule.
    pub fn lifecycle_schedule(&self) -> &crate::StorageCleanupSchedule {
        &self.lifecycle
    }

    /// Iterates scheduled accesses in phase order. An access can occur in both phases.
    pub fn cleanup_accesses(&self) -> impl Iterator<Item = StorageAccessId> + '_ {
        self.cancellation_broadcast.iter().chain(self.lifecycle.accesses()).copied()
    }

    /// Whether this scope runs an exit protocol or has scheduled storage cleanup.
    pub fn has_cleanup(&self) -> bool {
        self.scoped_exit.is_some() || self.cleanup_accesses().next().is_some()
    }

    /// Returns the affected identities and their recovery causes from either phase.
    pub fn cleanup_recoveries(&self) -> &[crate::AsyncStorageExitDecision] {
        &self.cleanup_recoveries
    }

    /// Returns which storage can hold a value when lifecycle resolution starts.
    pub const fn initialization(&self) -> &crate::StorageInitialization {
        &self.initialization
    }

    /// Returns borrows still active at the exit.
    pub fn active_borrows(&self) -> &[BorrowCapabilityId] {
        &self.active_borrows
    }

    /// Returns whether recovery affected the exit state.
    pub const fn is_recovered(&self) -> bool {
        self.is_recovered
    }
}
