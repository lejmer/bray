use bray_bound_tree::{AnyBoundNodeId, BoundExpressionId, BoundPatternId};

use super::super::id::{AnalysisBlockId, AnalysisEdgeId};


#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisEdgeKind {
    Sequential,
    ConditionalTrue,
    ConditionalFalse,
    MatchArm,
    MatchNoMatch,
    LoopEntry,
    LoopBack,
    LoopBreak,
    LoopContinue,
    Return,
    Divergence,
    ResultSuccess,
    ResultErrorPropagation,
    RunResultCompleted,
    RunResultPanicked,
    RunResultCancelled,
    NullablePresent,
    NullableAbsent,
    Catch,
    Panic,
    Suspension,
    Resume,
    /// Cancellation before an asynchronous body begins execution.
    EntryCancellation,
    RunCancellation,
    ScopeExit,
    Yield,
    Recovery,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum AnalysisRefinement {
    Condition {
        expression: BoundExpressionId,
        value: bool,
    },
    PropagationOutcome {
        expression: BoundExpressionId,
        outcome: AnalysisPropagationOutcome,
    },
    CaughtResult {
        expression: BoundExpressionId,
        outcome: AnalysisCaughtResult,
    },
    PatternOutcome {
        subject: BoundExpressionId,
        pattern: BoundPatternId,
        value: bool,
    },
    TrustBoundary(BoundExpressionId),
    InvocationEntry {
        invocation: bray_bound_tree::BoundExecutionSite,
        admitted: bool,
    },
    InvocationBackingFailure(bray_bound_tree::BoundExecutionSite),
    /// Securing cleanup capacity for the invocation's scoped exit fails before entry.
    /// Unlike backing, it fails only when that exit can unwind.
    CleanupAdmissionFailure(bray_bound_tree::BoundExecutionSite),
    InvocationFailure(bray_bound_tree::BoundExecutionSite, bray_symbols::DependencyFailureKind),
    GeneratorStorageFailure(BoundExpressionId),
    InvocationCompletion(bray_bound_tree::BoundExecutionSite),
    InvocationPresence(bray_bound_tree::BoundExecutionSite, bool),
    InvocationBoolean(bray_bound_tree::BoundExecutionSite, bool),
    InvocationVariant(bray_bound_tree::BoundExecutionSite, bray_symbols::UnionVariantSymbolId),
    BeginCleanup(bray_symbols::DependencyFailureKind),
    CleanupOutcome {
        scope: bray_bound_tree::StorageScope,
        exit: AnyBoundNodeId,
        failure: Option<bray_symbols::DependencyFailureKind>,
    },
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum AnalysisCaughtResult {
    Completed(Option<BoundExpressionId>),
    Panicked,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum AnalysisPropagationOutcome {
    Success,
    Failure,
    RunFailure(bray_symbols::DependencyFailureKind),
}

impl AnalysisPropagationOutcome {
    pub(crate) fn variant(
        self,
        selection: &bray_bound_tree::SelectedPropagation,
    ) -> Option<(bray_symbols::UnionVariantSymbolId, bool)> {
        match self {
            Self::Success | Self::Failure => selection.success().map(|(variant, _)| (variant, self == Self::Success)),
            Self::RunFailure(kind) => {
                let bray_bound_tree::SelectedPropagation::CurrentRun { panicked, cancelled, .. } = selection else {
                    panic!("run failure has no checked RunResult selection");
                };

                Some((
                    match kind {
                        bray_symbols::DependencyFailureKind::Panic => panicked.0,
                        bray_symbols::DependencyFailureKind::Cancellation => *cancelled,
                    },
                    true,
                ))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct AnalysisEdge {
    id: AnalysisEdgeId,
    source: AnalysisBlockId,
    target: AnalysisBlockId,
    kind: AnalysisEdgeKind,
    refinement: Option<AnalysisRefinement>,
}

impl AnalysisEdge {
    pub(crate) const fn new(
        id: AnalysisEdgeId,
        source: AnalysisBlockId,
        target: AnalysisBlockId,
        kind: AnalysisEdgeKind,
        refinement: Option<AnalysisRefinement>,
    ) -> Self {
        Self { id, source, target, kind, refinement }
    }

    pub(crate) const fn id(self) -> AnalysisEdgeId {
        self.id
    }

    pub(crate) const fn source(self) -> AnalysisBlockId {
        self.source
    }

    pub(crate) const fn target(self) -> AnalysisBlockId {
        self.target
    }

    pub(crate) const fn kind(self) -> AnalysisEdgeKind {
        self.kind
    }

    pub(crate) const fn is_dependency_failure(self) -> bool {
        matches!(
            self.refinement,
            Some(
                AnalysisRefinement::InvocationFailure(..)
                    | AnalysisRefinement::CleanupAdmissionFailure(_)
                    | AnalysisRefinement::CleanupOutcome { failure: Some(_), .. }
            )
        )
    }

    pub(crate) const fn refinement(self) -> Option<AnalysisRefinement> {
        self.refinement
    }

    pub(crate) const fn cleanup_failure_point(self) -> Option<bray_bound_tree::StorageExitPoint> {
        match self.refinement {
            Some(AnalysisRefinement::CleanupOutcome { scope, exit, failure: Some(_) }) => {
                Some(bray_bound_tree::StorageExitPoint::new(scope, exit))
            }
            _ => None,
        }
    }
}
