use crate::execution_guarantees::ExecutionAssumptions;

use bray_bound_tree::BoundExpressionId;

use crate::ExecutionCondition;
use crate::analysis::outcomes::{CleanupProgress, OutcomeState};
use crate::execution_guarantees::ExecutionProof;
use bray_base::{PersistentMap, PersistentSet};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ExecutionState {
    pub(in crate::analysis::guarantee) proofs: std::sync::Arc<crate::execution_guarantees::ExecutionProofCache>,
    pub(in crate::analysis::guarantee) trust_boundaries: PersistentSet<BoundExpressionId>,
    pub(in crate::analysis::guarantee) assumptions: ExecutionAssumptions,
    pub(in crate::analysis::guarantee) witnesses: crate::execution_guarantees::ExecutionWitnesses,
    pub(in crate::analysis::guarantee) trusted_assumptions: ExecutionAssumptions,
    pub(in crate::analysis::guarantee) allocation_owners: PersistentMap<ExecutionCondition, ExecutionCondition>,
    pub(in crate::analysis::guarantee) current: super::super::current::CurrentValues,
    pub(in crate::analysis::guarantee) expressions: PersistentMap<BoundExpressionId, ExecutionCondition>,
    pub(in crate::analysis::guarantee) pending_results: PersistentMap<BoundExpressionId, ExecutionCondition>,
    pub(in crate::analysis::guarantee) owned_results: super::super::ownership::OwnedResults,
    pub(in crate::analysis::guarantee) entries:
        PersistentMap<bray_bound_tree::BoundExecutionSite, std::sync::Arc<crate::ExecutionCallEvidence>>,
    // The input operation's evaluated check, consumed by its admission edges.
    pub(in crate::analysis::guarantee) entry_check: Option<(bray_bound_tree::BoundExecutionSite, ExecutionCondition)>,
    pub(in crate::analysis::guarantee) cleanup: Option<CleanupProgress>,
    // Replay retains the already-admitted attempt through the suspension edge.
    pub(in crate::analysis::guarantee) admitted_failure:
        Option<(bray_bound_tree::BoundExecutionSite, std::sync::Arc<Self>)>,
    pub(in crate::analysis::guarantee) completion_dependencies: PersistentSet<crate::ExecutionCompletionDependency>,
    // The number of the latest join whose path facts can still be named on this execution.
    // Every path that a fact in this state names, records included, is at most this number.
    // A join takes the next number as a fresh name. So a state built from `Default` must
    // not receive facts copied from another state, or two unrelated joins share one name.
    pub(in crate::analysis::guarantee) join_paths: u32,
    // The block and path names of the join that built this state, while it still gathers the
    // predecessors of that block. A later predecessor of the same block joins it as one more
    // alternative with its own name instead of nesting the earlier ones.
    pub(in crate::analysis::guarantee) open_join: Option<(crate::analysis::id::AnalysisBlockId, std::ops::Range<u32>)>,
}

impl Default for ExecutionState {
    fn default() -> Self {
        Self {
            proofs: Default::default(),
            trust_boundaries: PersistentSet::new(),
            assumptions: Default::default(),
            witnesses: Default::default(),
            trusted_assumptions: Default::default(),
            allocation_owners: PersistentMap::new(),
            current: super::super::current::CurrentValues::default(),
            expressions: PersistentMap::new(),
            pending_results: PersistentMap::new(),
            owned_results: super::super::ownership::OwnedResults::default(),
            entries: PersistentMap::new(),
            entry_check: None,
            cleanup: None,
            admitted_failure: None,
            completion_dependencies: PersistentSet::new(),
            join_paths: 0,
            open_join: None,
        }
    }
}

impl OutcomeState for ExecutionState {
    fn cleanup_progress(&self) -> Option<&CleanupProgress> {
        self.cleanup.as_ref()
    }
}

impl ExecutionState {
    /// The latest path name that a join or an admitted call gave on the paths to this state.
    pub(in crate::analysis) fn join_paths(&self) -> u32 {
        self.join_paths
    }

    pub(in crate::analysis) fn ordinary_proof(&self) -> ExecutionProof<'_> {
        self.proofs.ordinary_proof(&self.assumptions)
    }

    pub(in crate::analysis::guarantee) fn proof(&self) -> ExecutionProof<'_> {
        self.proofs.proof(&self.trusted_assumptions, &self.assumptions)
    }

    pub(in crate::analysis::guarantee) fn assign(&mut self, place: crate::ExecutionPlace, value: ExecutionCondition) {
        self.current.replace(
            place,
            super::super::current::CurrentValue {
                value,
                availability: super::super::current::ValueAvailability::Present,
            },
        );
    }

    pub(in crate::analysis::guarantee) fn observe(&mut self, place: crate::ExecutionPlace, value: ExecutionCondition) {
        let availability = self.current.availability(&place);

        self.current
            .write(place, super::super::current::CurrentValue { value, availability });
    }

    pub(in crate::analysis::guarantee) fn vacate(&mut self, place: crate::ExecutionPlace) {
        self.current.replace(
            place,
            super::super::current::CurrentValue {
                value: ExecutionCondition::unknown(),
                availability: super::super::current::ValueAvailability::Absent,
            },
        );
    }
}
