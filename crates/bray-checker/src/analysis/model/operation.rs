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
    pub(crate) fn awaited_expression(self) -> Option<BoundExpressionId> {
        match self {
            Self::Suspension { occurrence, kind: AnalysisSuspensionKind::Await } => occurrence.expression(),
            _ => None,
        }
    }

    /// Returns the explicit operation that can consume an evaluated memory operand.
    pub(crate) const fn explicit_attempt_expression(self) -> Option<BoundExpressionId> {
        match self {
            Self::Bound(AnyBoundNodeId::Expression(expression))
            | Self::Call {
                invocation: bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(expression)),
                phase: AnalysisCallPhase::Attempt,
            } => Some(expression),
            _ => None,
        }
    }

    /// Selects physical accesses at their checked phase. Output definitions are
    /// successful publications, never reads that consume their own result slot.
    pub(crate) fn storage_plans(
        self,
        storage: &bray_bound_tree::StoragePlan,
    ) -> impl Iterator<Item = bray_bound_tree::StorageAccessPlan> + '_ {
        use bray_bound_tree::{StorageAccessPlanRole as Role, StorageAccessPurpose as Purpose};

        storage.occurrence_plans(self.occurrence()).filter(move |plan| {
            let role = storage.access_plan_role(*plan);

            if role == Role::OutputDefinition {
                return false;
            }

            let produced = storage.access_is_produced_at(plan.access(), self.occurrence());
            let replacement = matches!(plan.purpose(), Purpose::Assignment | Purpose::Write);

            match self {
                Self::AssignmentInstall(_) => replacement,
                Self::Call { phase: AnalysisCallPhase::Input, .. } => {
                    matches!(plan.purpose(), Purpose::Borrow(_)) && !produced
                }
                Self::Call { phase: AnalysisCallPhase::Attempt, .. } => {
                    !produced && !replacement && !matches!(plan.purpose(), Purpose::Borrow(_) | Purpose::Initialize)
                }
                Self::Call { phase: AnalysisCallPhase::Completion, .. } => {
                    !replacement
                        && (produced
                            || role == Role::PrivateInputInitialization
                            || role == Role::Observation && !matches!(plan.purpose(), Purpose::Borrow(_)))
                }
                Self::Bound(_) | Self::Recovery(_) => role != Role::PrivateInputInitialization,
                Self::Result { .. } | Self::ScopedResult(_) | Self::PatternObservation(_) | Self::ScopeExit { .. } => {
                    false
                }
                Self::Suspension {
                    kind: AnalysisSuspensionKind::Await | AnalysisSuspensionKind::Yield,
                    ..
                } => !matches!(plan.purpose(), Purpose::Borrow(_) | Purpose::Initialize),
                Self::Suspension { kind: AnalysisSuspensionKind::ScopedCall, .. } => false,
            }
        })
    }

    /// The checked value-transport boundary executed by this operation.
    pub(crate) const fn value_consumption_phase(self) -> Option<bray_bound_tree::StorageValueConsumptionPhase> {
        use bray_bound_tree::StorageValueConsumptionPhase;

        match self {
            Self::Call { phase: AnalysisCallPhase::Attempt, .. }
            | Self::Suspension { kind: AnalysisSuspensionKind::Await, .. } => {
                Some(StorageValueConsumptionPhase::Admission)
            }
            Self::Bound(_)
            | Self::AssignmentInstall(_)
            | Self::Call { phase: AnalysisCallPhase::Completion, .. }
            | Self::Result { phase: AnalysisResultPhase::Completion, .. } => {
                Some(StorageValueConsumptionPhase::Completion)
            }
            Self::Call { phase: AnalysisCallPhase::Input, .. }
            | Self::Result {
                phase: AnalysisResultPhase::Begin | AnalysisResultPhase::Production,
                ..
            }
            | Self::ScopedResult(_)
            | Self::PatternObservation(_)
            | Self::Suspension {
                kind: AnalysisSuspensionKind::Yield | AnalysisSuspensionKind::ScopedCall,
                ..
            }
            | Self::ScopeExit { .. }
            | Self::Recovery(_) => None,
        }
    }

    pub(crate) const fn is_normal_cleanup(self) -> bool {
        matches!(
            self,
            Self::ScopeExit { preserves_exit_value: true, .. }
                | Self::Bound(AnyBoundNodeId::Expression(_))
                | Self::AssignmentInstall(_)
                | Self::Result { phase: AnalysisResultPhase::Completion, .. }
                | Self::Call {
                    invocation: bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(_)),
                    phase: AnalysisCallPhase::Completion,
                }
        )
    }

    pub(crate) const fn occurrence(self) -> bray_bound_tree::BoundExecutionSite {
        match self {
            Self::Call { invocation, .. } => invocation,
            Self::ScopedResult(transfer) => transfer.invocation,
            Self::Suspension { occurrence, .. } => occurrence,
            Self::ScopeExit { exit, .. } => bray_bound_tree::BoundExecutionSite::Cleanup(exit),
            _ => bray_bound_tree::BoundExecutionSite::Node(self.node()),
        }
    }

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

    pub(crate) fn scoped_exit(self) -> Option<bray_bound_tree::StorageExitPoint> {
        self.scoped_exit.map(|(exit, _)| exit)
    }

    pub(crate) fn is_normal_cleanup(self) -> bool {
        self.scoped_exit
            .map_or_else(|| self.kind.is_normal_cleanup(), |(_, normal)| normal)
    }

    pub(crate) fn cleanup_suspension(self) -> Option<bray_bound_tree::BoundExecutionSite> {
        self.cleanup_suspension
            .then(|| bray_bound_tree::BoundExecutionSite::Cleanup(self.kind.occurrence().node()))
    }

    pub(crate) fn suspension(self) -> Option<bray_bound_tree::BoundExecutionSite> {
        match self.kind {
            AnalysisOperationKind::Suspension { occurrence, .. } => Some(occurrence),
            _ => self.cleanup_suspension(),
        }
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
