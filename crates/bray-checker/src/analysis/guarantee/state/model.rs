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
        }
    }
}

impl OutcomeState for ExecutionState {
    fn cleanup_progress(&self) -> Option<&CleanupProgress> {
        self.cleanup.as_ref()
    }
}

impl ExecutionState {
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
