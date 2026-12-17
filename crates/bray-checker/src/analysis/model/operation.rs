use bray_bound_tree::{AnyBoundNodeId, BoundExpressionId, BoundPatternId};
use bray_compiler_known::ImplementationHook;

use super::super::id::{AnalysisOperationId, ProgramPointId};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisOperationKind {
    Bound(AnyBoundNodeId),
    AssignmentInstall(BoundExpressionId),
    PatternObservation(BoundPatternId),
    Result {
        expression: BoundExpressionId,
        phase: AnalysisResultPhase,
    },
    ScopedResult(ScopedResultTransfer),
    Call {
        invocation: bray_bound_tree::BoundExecutionSite,
        phase: AnalysisCallPhase,
    },
    Suspension {
        occurrence: bray_bound_tree::BoundExecutionSite,
        kind: AnalysisSuspensionKind,
    },
    ScopeExit {
        scope: bray_bound_tree::StorageScope,
        exit: AnyBoundNodeId,
        phase: AnalysisScopeExitPhase,
        preserves_exit_value: bool,
    },
    Recovery(AnyBoundNodeId),
}

impl AnalysisOperationKind {
    pub(crate) const fn node(self) -> AnyBoundNodeId {
        match self {
            Self::Bound(node) | Self::Recovery(node) => node,
            Self::PatternObservation(pattern) => AnyBoundNodeId::Pattern(pattern),
            Self::Call { invocation, .. } => invocation.node(),
            Self::ScopedResult(transfer) => transfer.invocation.node(),
            Self::Suspension { occurrence, .. } => occurrence.node(),
            Self::Result { expression, .. } | Self::AssignmentInstall(expression) => {
                AnyBoundNodeId::Expression(expression)
            }
            Self::ScopeExit { scope, .. } => scope.node(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ScopedResultTransfer {
    pub(crate) invocation: bray_bound_tree::BoundExecutionSite,
    /// The completed protocol slot. Fallthrough produces unit without invoking a call.
    pub(crate) source: Option<bray_bound_tree::StorageIdentityId>,
    pub(crate) projection: bray_bound_tree::StorageProjection,
    pub(crate) destination: ScopedResultDestination,
}

impl ScopedResultTransfer {
    pub(crate) fn selected_variant(self) -> bray_symbols::UnionVariantSymbolId {
        match self.projection {
            bray_bound_tree::StorageProjection::ActiveUnionPayloadField { variant, .. } => variant,
            _ => unreachable!("scoped result selects a checked Result payload"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum ScopedResultDestination {
    Capability(bray_bound_tree::StorageIdentityId),
    Region {
        slot: bray_bound_tree::StorageIdentityId,
        displaced: Option<bray_bound_tree::StorageIdentityId>,
    },
    Incident {
        pending: bool,
    },
    Discard,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisResultPhase {
    Begin,
    /// Form the selected private value from its evaluated operands.
    Production,
    Completion,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisCallPhase {
    Input,
    Attempt,
    Completion,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisSuspensionKind {
    Await,
    Yield,
    ScopedCall,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisTaskOperationKind {
    /// `Future<T>.start()` immediately transfers the future into an owned task.
    Start,
    /// `Task<T>.join()` transfers the task into a lazy observation computation.
    Join,
    /// `Task<T>.cancel()` transfers the task into a lazy cancellation computation.
    Cancel,
}

impl AnalysisTaskOperationKind {
    pub(crate) const fn from_implementation_hook(hook: ImplementationHook) -> Option<Self> {
        match hook {
            ImplementationHook::FutureStart => Some(Self::Start),
            ImplementationHook::TaskJoin => Some(Self::Join),
            ImplementationHook::TaskCancel => Some(Self::Cancel),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisScopeExitPhase {
    /// Requests cancellation for every recursively owned unresolved task without waiting.
    TaskCancellationBroadcast,
    /// Resolves joining, finalization, destruction, and related lifecycle obligations.
    LifecycleResolution,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct AnalysisOperation {
    id: AnalysisOperationId,
    pub(super) kind: AnalysisOperationKind,
    before: ProgramPointId,
    after: ProgramPointId,
    pub(super) cleanup_suspension: bool,
    scoped_exit: Option<(bray_bound_tree::StorageExitPoint, bool)>,
}

impl AnalysisOperation {
    pub(crate) const fn new(
        id: AnalysisOperationId,
        kind: AnalysisOperationKind,
        before: ProgramPointId,
        after: ProgramPointId,
    ) -> Self {
        Self {
            id,
            kind,
            before,
            after,
            cleanup_suspension: false,
            scoped_exit: None,
        }
    }

    pub(in crate::analysis) fn with_scoped_exit(
        mut self,
        exit: bray_bound_tree::StorageExitPoint,
        preserves_exit_value: bool,
    ) -> Self {
        self.scoped_exit = Some((exit, preserves_exit_value));

        self
    }

    pub(crate) const fn id(self) -> AnalysisOperationId {
        self.id
    }

    pub(crate) const fn kind(self) -> AnalysisOperationKind {
        self.kind
    }

    pub(crate) const fn before(self) -> ProgramPointId {
        self.before
    }

    pub(crate) const fn after(self) -> ProgramPointId {
        self.after
    }
}
