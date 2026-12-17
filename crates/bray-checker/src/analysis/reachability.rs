use bray_bound_tree::{ControlCompletion, ControlCompletionKind};

use crate::{CheckerRequestContext, CheckerUnitView};

use super::fixed_point::{FixedPointDomain, FixedPointOutcome, FlowDirection, solve_fixed_point};
use super::id::AnalysisBlockId;
use super::model::{
    AnalysisBlock, AnalysisEdge, AnalysisEdgeKind, AnalysisExitKind, AnalysisOperationKind, ControlFlowGraph,
};

/// How the unit can complete, or nothing when the check was cancelled.
pub(crate) fn analyze_reachability<C>(
    graph: &ControlFlowGraph,
    request: CheckerUnitView<'_, C>,
) -> Option<ControlCompletion>
where
    C: CheckerRequestContext + ?Sized,
{
    let forward_domain = ReachabilityDomain { graph };
    let forward = solve_fixed_point(graph, &forward_domain, &request);

    let forward = match forward {
        FixedPointOutcome::Complete(result) => result,
        FixedPointOutcome::Cancelled => return None,
        FixedPointOutcome::ConvergenceInvariantViolated => {
            panic!("finite reachability analysis exceeded its convergence bound")
        }
    };

    Some(collect_completion(graph, &forward))
}

fn collect_completion(
    graph: &ControlFlowGraph,
    result: &super::fixed_point::FixedPointResult<ReachabilityState>,
) -> ControlCompletion {
    let mut kinds = Vec::new();

    for exit in graph.exits() {
        let Some(state) = result.state(exit.block()) else {
            continue;
        };

        if state.is_clean() && exit.kind() != AnalysisExitKind::Recovery {
            kinds.push(completion_kind(exit.kind()));
        }

        if state.is_recovered() || exit.kind() == AnalysisExitKind::Recovery {
            kinds.push(ControlCompletionKind::Recovered);
        }
    }

    ControlCompletion::from_kinds(kinds)
}

const fn completion_kind(kind: AnalysisExitKind) -> ControlCompletionKind {
    match kind {
        AnalysisExitKind::NormalFallthrough => ControlCompletionKind::Normal,
        AnalysisExitKind::Return => ControlCompletionKind::Return,
        AnalysisExitKind::ResultErrorPropagation => ControlCompletionKind::Propagation,
        AnalysisExitKind::Divergence => ControlCompletionKind::Divergence,
        AnalysisExitKind::Panic => ControlCompletionKind::Panic,
        AnalysisExitKind::Cancellation => ControlCompletionKind::Cancellation,
        AnalysisExitKind::Yield => ControlCompletionKind::Yield,
        AnalysisExitKind::Recovery => ControlCompletionKind::Recovered,
    }
}

impl<C> bray_base::Cancellation for CheckerUnitView<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    fn is_cancelled(&self) -> bool {
        (*self).is_cancelled()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ReachabilityState {
    clean: bool,
    recovered: bool,
}

impl ReachabilityState {
    pub(super) const fn is_clean(&self) -> bool {
        self.clean
    }

    pub(super) const fn is_recovered(&self) -> bool {
        self.recovered
    }

    const fn after_recovery(self) -> Self {
        Self {
            clean: false,
            recovered: self.clean || self.recovered,
        }
    }
}

pub(super) struct ReachabilityDomain<'a> {
    graph: &'a ControlFlowGraph,
}

impl ReachabilityDomain<'_> {
    fn transfer(&self, block: &AnalysisBlock, state: ReachabilityState) -> ReachabilityState {
        if self.block_has_recovery(block) {
            return state.after_recovery();
        }

        state
    }

    fn block_has_recovery(&self, block: &AnalysisBlock) -> bool {
        block.operations().iter().any(|operation| {
            self.graph
                .operation(*operation)
                .is_some_and(|operation| matches!(operation.kind(), AnalysisOperationKind::Recovery(_)))
        })
    }
}

impl FixedPointDomain for ReachabilityDomain<'_> {
    type State = ReachabilityState;

    fn direction(&self) -> FlowDirection {
        FlowDirection::Forward
    }

    fn bottom(&self) -> Self::State {
        ReachabilityState::default()
    }

    fn boundary(&self) -> Self::State {
        ReachabilityState { clean: true, recovered: false }
    }

    fn merge(&self, _: Option<AnalysisBlockId>, target: &mut Self::State, incoming: &Self::State) -> bool {
        merge_state(target, *incoming)
    }

    fn transfer(&self, block: &AnalysisBlock, source: &Self::State) -> Self::State {
        self.transfer(block, *source)
    }

    fn propagate(&self, source: &Self::State, edge: &AnalysisEdge, target: &mut Self::State) -> bool {
        let incoming = if edge.kind() == AnalysisEdgeKind::Recovery {
            source.after_recovery()
        } else {
            *source
        };

        self.merge(Some(edge.target()), target, &incoming)
    }

    fn convergence_bound(&self, graph: &ControlFlowGraph) -> usize {
        graph.blocks().len().saturating_mul(2)
    }
}

fn merge_state(target: &mut ReachabilityState, incoming: ReachabilityState) -> bool {
    let merged = ReachabilityState {
        clean: target.clean || incoming.clean,
        recovered: target.recovered || incoming.recovered,
    };

    let changed = *target != merged;

    *target = merged;

    changed
}
