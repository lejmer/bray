use std::sync::Arc;

use bray_base::{shared_slice, sorted_unique_shared_slice};

use crate::{
    BodyBehaviorCall, BoundDependencySubject, BoundExpressionId, BoundUnitId, BoundUnitKind, StorageAccessId,
    StorageIdentityId, StorageScope,
};

/// A language-defined operation on an owned future or task.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum AsyncTaskOperationKind {
    /// Transfer an inactive future into an independently scheduled task.
    Start,
    /// Transfer a task into a lazy joining computation.
    Join,
    /// Transfer a task into a lazy cancellation computation.
    Cancel,
}

/// The language operation that suspends one protected frame.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum AsyncSuspensionKind {
    /// Wait for one future expression to complete.
    Await {
        operand: BoundExpressionId,
    },
    /// Yield execution so another ready task can run.
    Yield,
    /// Drive the selected asynchronous scoped lifecycle invocation.
    ScopedCall,
    /// Resolve pending owners under the enclosing frame's cleanup shield.
    Cleanup,
}

/// One suspension point and the semantic state it retains.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AsyncSuspensionPoint {
    occurrence: crate::BoundExecutionSite,
    kind: AsyncSuspensionKind,
    deferred_calls: Arc<[BodyBehaviorCall]>,
    retained_subjects: Arc<[BoundDependencySubject]>,
    is_recovered: bool,
}

impl AsyncSuspensionPoint {
    /// Combines retained subjects from control-flow paths reaching the same selected suspension.
    pub fn merge_path(&mut self, other: &Self) {
        assert_eq!(
            self.occurrence, other.occurrence,
            "merged suspension paths retain the same occurrence"
        );

        assert_eq!(self.kind, other.kind, "merged suspension paths retain the same execution kind");

        *self = Self::new(
            self.occurrence,
            self.kind,
            self.deferred_calls.iter().chain(other.deferred_calls.iter()).cloned(),
            self.retained_subjects.iter().chain(other.retained_subjects.iter()).copied(),
            self.is_recovered || other.is_recovered,
        );
    }

    /// Creates one normalized suspension point.
    pub fn new(
        occurrence: impl Into<crate::BoundExecutionSite>,
        kind: AsyncSuspensionKind,
        deferred_calls: impl IntoIterator<Item = BodyBehaviorCall>,
        retained_subjects: impl IntoIterator<Item = BoundDependencySubject>,
        is_recovered: bool,
    ) -> Self {
        Self {
            occurrence: occurrence.into(),
            kind,
            deferred_calls: sorted_unique_shared_slice(deferred_calls),
            retained_subjects: sorted_unique_shared_slice(retained_subjects),
            is_recovered,
        }
    }

    /// Returns the exact source or implicit lifecycle phase that suspends.
    pub const fn occurrence(&self) -> crate::BoundExecutionSite {
        self.occurrence
    }

    /// Returns the language operation that causes suspension.
    pub const fn kind(&self) -> AsyncSuspensionKind {
        self.kind
    }

    /// Returns deferred callable bodies that can execute at this await.
    pub fn deferred_calls(&self) -> &[BodyBehaviorCall] {
        &self.deferred_calls
    }

    /// Returns semantic subjects retained while the current run is suspended.
    pub fn retained_subjects(&self) -> &[BoundDependencySubject] {
        &self.retained_subjects
    }

    /// Returns whether recovery prevented a complete suspension decision.
    pub const fn is_recovered(&self) -> bool {
        self.is_recovered
    }
}

/// The ordered cleanup phases selected for one initialized storage identity.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum AsyncCleanupPhases {
    /// Broadcast cancellation without a later lifecycle operation.
    Cancellation,
    /// Resolve lifecycle state without a preceding cancellation broadcast.
    Lifecycle,
    /// Broadcast cancellation before resolving lifecycle state.
    CancellationThenLifecycle,
}

impl AsyncCleanupPhases {
    /// Returns whether cleanup starts with task cancellation broadcast.
    pub const fn includes_cancellation(self) -> bool {
        matches!(self, Self::Cancellation | Self::CancellationThenLifecycle)
    }

    /// Returns whether cleanup resolves lifecycle state.
    pub const fn includes_lifecycle(self) -> bool {
        matches!(self, Self::Lifecycle | Self::CancellationThenLifecycle)
    }
}

/// Cleanup selected for one storage identity at a scope exit.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum AsyncStorageExitDisposition {
    /// The identity requires no cancellation or lifecycle operation.
    NoCleanup,
    /// The identity requires ordered cleanup through its root access.
    Cleanup {
        /// The root access used by both cleanup phases.
        access: StorageAccessId,
        /// The ordered phases required by the checked type representation.
        phases: AsyncCleanupPhases,
    },
    /// Earlier recovery prevented a complete disposition.
    Recovered(AsyncStorageExitRecoveryCause),
}

/// The exact missing analysis that prevented one storage disposition.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum AsyncStorageExitRecoveryCause {
    /// Storage planning did not publish the identity's root access.
    UnavailableRootAccess,
    /// Recovery prevented the checker from deciding the cleanup shape.
    UnavailableCleanupShape,
    /// Partial represented storage has no complete codegen-ready cleanup plan.
    UnavailablePartialCleanup,
    /// Cleanup dependencies do not admit a complete lifecycle order.
    UnavailableCleanupOrder,
}

/// Type-driven cleanup work required when an owned initialized identity leaves its scope.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum AsyncStorageCleanupRequirement {
    /// The stored type requires no cleanup phase.
    None,
    /// The stored type requires these ordered cleanup phases.
    Cleanup(AsyncCleanupPhases),
    /// Recovery prevented a complete cleanup requirement.
    Recovered(AsyncStorageExitRecoveryCause),
}

/// Independently checked ownership, transfer, and cleanup facts for one live identity.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AsyncStorageRequirement {
    identity: StorageIdentityId,
    owner: Option<StorageScope>,
    transfers: bool,
    cleanup: AsyncStorageCleanupRequirement,
    parts: Option<Arc<[crate::StorageCleanupPart]>>,
}

impl AsyncStorageRequirement {
    /// Creates one checked storage requirement.
    pub const fn new(
        identity: StorageIdentityId,
        owner: Option<StorageScope>,
        transfers: bool,
        cleanup: AsyncStorageCleanupRequirement,
    ) -> Self {
        Self { identity, owner, transfers, cleanup, parts: None }
    }

    /// Selects represented-part cleanup instead of whole-value cleanup for this identity.
    pub fn with_parts(mut self, parts: impl IntoIterator<Item = crate::StorageCleanupPart>) -> Self {
        self.parts = Some(shared_slice(parts));

        self
    }

    /// Returns the complete checked partition when this identity needs represented-part cleanup.
    pub fn parts(&self) -> Option<&[crate::StorageCleanupPart]> {
        self.parts.as_deref()
    }

    /// Selects the contiguous part range below a checked destination path.
    pub fn parts_below(
        &self,
        prefix: &[crate::StorageProjection],
    ) -> Option<(Arc<[crate::StorageCleanupPart]>, std::ops::Range<usize>)> {
        let parts = self.parts.as_ref()?;

        let contains = |part: &crate::StorageCleanupPart| {
            part.projections().get(..prefix.len()).is_some_and(|projections| {
                projections
                    .iter()
                    .zip(prefix)
                    .all(|(part, projection)| part.projection().contains(*projection))
            })
        };

        let start = parts.iter().position(contains)?;
        let end = start + parts[start..].iter().take_while(|part| contains(part)).count();

        Some((Arc::clone(parts), start..end))
    }

    /// Returns the storage identity described by this requirement.
    pub const fn identity(&self) -> StorageIdentityId {
        self.identity
    }

    /// Returns the lexical scope that owns the identity.
    pub const fn owner(&self) -> Option<StorageScope> {
        self.owner
    }

    /// Returns whether this identity transfers through its unit boundary.
    pub const fn transfers(&self) -> bool {
        self.transfers
    }

    /// Returns the type-driven cleanup requirement.
    pub const fn cleanup(&self) -> AsyncStorageCleanupRequirement {
        self.cleanup
    }
}

/// One live storage identity and its scope-exit disposition.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AsyncStorageExitDecision {
    identity: StorageIdentityId,
    disposition: AsyncStorageExitDisposition,
}

impl AsyncStorageExitDecision {
    /// Creates one source-correlated storage disposition.
    pub const fn new(identity: StorageIdentityId, disposition: AsyncStorageExitDisposition) -> Self {
        Self { identity, disposition }
    }

    /// Returns the live storage identity being disposed.
    pub const fn identity(self) -> StorageIdentityId {
        self.identity
    }

    /// Returns the exact checked disposition.
    pub const fn disposition(self) -> AsyncStorageExitDisposition {
        self.disposition
    }
}

/// A malformed async analysis table.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AsyncAnalysisBuildError {
    /// One analysis references semantic state owned by another bound unit.
    ForeignUnit,
    /// One occurrence has more than one suspension record.
    DuplicateSuspension,
}

/// Durable async frame, suspension, task, and cleanup analysis for one bound unit.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CheckedAsync {
    unit: BoundUnitId,
    kind: BoundUnitKind,
    suspensions: Arc<[AsyncSuspensionPoint]>,
    is_recovered: bool,
}

impl CheckedAsync {
    /// Validates and creates one immutable async analysis table.
    pub fn try_new(
        unit: BoundUnitId,
        kind: BoundUnitKind,
        suspensions: impl IntoIterator<Item = AsyncSuspensionPoint>,
        is_recovered: bool,
    ) -> Result<Self, AsyncAnalysisBuildError> {
        let mut suspensions = suspensions.into_iter().collect::<Vec<_>>();

        if suspensions.iter().any(|suspension| {
            suspension.occurrence().node().unit() != unit
                || match suspension.kind() {
                    AsyncSuspensionKind::Await { operand } => operand.unit() != unit,
                    AsyncSuspensionKind::Yield | AsyncSuspensionKind::ScopedCall | AsyncSuspensionKind::Cleanup => {
                        false
                    }
                }
                || suspension.retained_subjects().iter().any(|subject| !subject.is_valid_for(unit))
        }) {
            return Err(AsyncAnalysisBuildError::ForeignUnit);
        }

        suspensions.sort_unstable_by_key(AsyncSuspensionPoint::occurrence);

        if suspensions.windows(2).any(|pair| pair[0].occurrence() == pair[1].occurrence()) {
            return Err(AsyncAnalysisBuildError::DuplicateSuspension);
        }

        Ok(Self {
            unit,
            kind,
            suspensions: suspensions.into(),
            is_recovered,
        })
    }

    /// Returns the checked bound unit.
    pub const fn unit(&self) -> BoundUnitId {
        self.unit
    }

    /// Returns the checked unit category.
    pub const fn kind(&self) -> BoundUnitKind {
        self.kind
    }

    /// Returns suspension points in occurrence order.
    pub fn suspensions(&self) -> &[AsyncSuspensionPoint] {
        &self.suspensions
    }

    /// Returns the checked suspension at the given occurrence.
    pub fn suspension(&self, occurrence: crate::BoundExecutionSite) -> Option<&AsyncSuspensionPoint> {
        self.suspensions
            .binary_search_by_key(&occurrence, AsyncSuspensionPoint::occurrence)
            .ok()
            .map(|index| &self.suspensions[index])
    }

    /// Returns whether recovery prevented complete async checking.
    pub const fn is_recovered(&self) -> bool {
        self.is_recovered
    }
}

#[cfg(test)]
mod tests {
    use super::{AsyncSuspensionKind, AsyncSuspensionPoint, CheckedAsync};
    use crate::{BoundDependencySubject, BoundExpressionId, BoundUnitId, BoundUnitKind, StorageAccessId};

    #[test]
    fn checked_async_indexes_its_suspensions() {
        let unit = BoundUnitId::new(7);
        let await_expression = BoundExpressionId::from_slot(unit, 2);
        let operand = BoundExpressionId::from_slot(unit, 1);
        let storage = StorageAccessId::from_slot(unit, 3);
        let dependency = BoundDependencySubject::StorageAccess(storage);

        let suspension = AsyncSuspensionPoint::new(
            await_expression,
            AsyncSuspensionKind::Await { operand },
            [],
            [dependency],
            false,
        );

        let analysis = CheckedAsync::try_new(unit, BoundUnitKind::CallableBody, [suspension], false)
            .unwrap_or_else(|error| panic!("unit-local analysis must build: {error:?}"));

        assert_eq!(analysis.suspension(await_expression.into()), analysis.suspensions().first());
    }

    #[test]
    fn checked_async_rejects_duplicate_suspension_occurrences() {
        let unit = BoundUnitId::new(7);
        let occurrence = BoundExpressionId::from_slot(unit, 1);
        let point = AsyncSuspensionPoint::new(occurrence, AsyncSuspensionKind::Yield, [], [], false);

        let analysis = CheckedAsync::try_new(unit, BoundUnitKind::CallableBody, [point.clone(), point], false);

        assert_eq!(analysis, Err(super::AsyncAnalysisBuildError::DuplicateSuspension));
    }

    #[test]
    fn async_analysis_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<CheckedAsync>();
    }
}
