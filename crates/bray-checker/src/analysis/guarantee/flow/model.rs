use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundExpressionId, CheckedExpressionSemantics};

use crate::execution_guarantees::ExecutionCondition;
use crate::{CheckerRequestContext, CheckerUnitView};

use super::super::super::fixed_point::FixedPointResult;
use super::super::super::id::{AnalysisBlockId, AnalysisEdgeId, AnalysisOperationId};
use super::super::super::model::{AnalysisOperation, ControlFlowGraph};
use super::super::super::outcomes::CleanupStates;
use super::super::state::ExecutionState;

pub(in crate::analysis::guarantee) struct ExecutionFlow<'a, 'view, C: CheckerRequestContext + ?Sized> {
    pub(in crate::analysis::guarantee) domain: ExecutionFlowDomain<'a, 'view, C>,
    pub(super) states: FixedPointResult<CleanupStates<ExecutionState>>,
    pub(super) reached_acyclic: BTreeSet<AnalysisBlockId>,
}

/// Evidence produced by the latest transfer of a block's reached alternatives.
#[derive(Default)]
pub(in crate::analysis::guarantee) struct BlockExecutionEvidence {
    pub(in crate::analysis::guarantee) calls:
        BTreeMap<AnalysisOperationId, BTreeSet<Arc<crate::ExecutionCallEvidence>>>,
    pub(in crate::analysis::guarantee) cleanup: Vec<(AnalysisOperationId, super::super::cleanup::ReachedCleanup)>,
    pub(in crate::analysis::guarantee) operation_domains: BTreeMap<BoundExpressionId, OperationDomainEvidence>,
    pub(in crate::analysis::guarantee) first_unreached: Option<AnalysisOperationId>,
}

impl BlockExecutionEvidence {
    pub(super) fn is_empty(&self) -> bool {
        self.calls.is_empty()
            && self.cleanup.is_empty()
            && self.operation_domains.is_empty()
            && self.first_unreached.is_none()
    }

    pub(super) fn record_call(&mut self, state: &ExecutionState, operation: &AnalysisOperation) {
        if let Some(entry) = state.entries.get(&operation.kind().occurrence()) {
            self.calls.entry(operation.id()).or_default().insert(Arc::clone(entry));
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::analysis::guarantee) struct OperationDomainEvidence {
    pub(in crate::analysis::guarantee) proven: bool,
    pub(in crate::analysis::guarantee) integer_maximum: Option<(BoundExpressionId, u64)>,
}

impl OperationDomainEvidence {
    pub(in crate::analysis::guarantee) fn merge(&mut self, other: Self) {
        self.proven &= other.proven;
        self.integer_maximum = self.integer_maximum.max(other.integer_maximum);
    }
}

pub(crate) struct ExecutionFlowDomain<'a, 'view, C: CheckerRequestContext + ?Sized> {
    pub(in crate::analysis::guarantee) proofs: Arc<crate::execution_guarantees::ExecutionProofCache>,
    pub(in crate::analysis::guarantee) candidate_evidence:
        std::sync::Mutex<BTreeMap<AnalysisBlockId, BlockExecutionEvidence>>,
    // Each checked storage path names one immutable execution place in this body.
    pub(in crate::analysis::guarantee) storage_places:
        std::sync::Mutex<hashbrown::HashMap<bray_bound_tree::StoragePath, Option<crate::ExecutionPlace>>>,
    pub(in crate::analysis::guarantee) consumed_completion_dependencies:
        std::sync::Mutex<BTreeSet<crate::ExecutionCompletionDependency>>,
    pub(super) values: &'a crate::analysis::liveness::ValueRetention,
    pub(in crate::analysis::guarantee) liveness: &'a bray_bound_tree::Liveness,
    pub(in crate::analysis) retained_storage: BTreeSet<bray_bound_tree::StorageAccessId>,
    pub(in crate::analysis::guarantee) dependencies: &'a bray_bound_tree::CheckedDependencyContracts,
    pub(in crate::analysis::guarantee) has_restricted_operations: bool,
    pub(in crate::analysis::guarantee) certify_predicate: bool,
    pub(in crate::analysis::guarantee) sequence_length: Option<(
        bray_symbols::CallableInstanceData,
        crate::execution_guarantees::ExecutionCallResult,
    )>,
    pub(super) observed_types: &'a Arc<BTreeMap<crate::ExecutionPlace, Option<bray_symbols::TypeId>>>,
    pub(in crate::analysis::guarantee) value_types: &'a Arc<crate::execution_guarantees::ValueTypes>,
    pub(super) absent_at_entry: &'a Arc<BTreeSet<crate::ExecutionPlace>>,
    pub(in crate::analysis::guarantee) borrowed_inputs: &'a BTreeSet<bray_bound_tree::BoundReferenceTarget>,
    pub(in crate::analysis::guarantee) scope_places:
        &'a BTreeMap<bray_bound_tree::StorageScope, Vec<(crate::ExecutionPlace, bray_bound_tree::StorageIdentityId)>>,
    pub(in crate::analysis::guarantee) generator_observations: &'a bray_bound_tree::GeneratorObservations,
    pub(in crate::analysis) yield_targets: &'a BTreeMap<BoundExpressionId, BoundExpressionId>,
    pub(in crate::analysis::guarantee) graph: &'a ControlFlowGraph,
    pub(super) completion_blocks: BTreeSet<AnalysisBlockId>,
    pub(super) excluded_edges: BTreeSet<AnalysisEdgeId>,
    pub(in crate::analysis) result_edges: &'a BTreeSet<AnalysisEdgeId>,
    pub(super) invocation_failures:
        &'a BTreeSet<(bray_bound_tree::BoundExecutionSite, bray_symbols::DependencyFailureKind)>,
    pub(in crate::analysis::guarantee) request: CheckerUnitView<'view, C>,
    pub(in crate::analysis) semantics: &'a CheckedExpressionSemantics,
    pub(super) assumptions: Cow<'a, [ExecutionCondition]>,
    pub(super) input_invariants: &'a [ExecutionCondition],
    pub(super) union_variants: &'a BTreeMap<bray_symbols::TypeId, Arc<[bray_symbols::UnionVariantSymbolId]>>,
    pub(in crate::analysis::guarantee) literals: &'a BTreeMap<BoundExpressionId, ExecutionCondition>,
    pub(super) pattern_conditions:
        &'a BTreeMap<bray_bound_tree::BoundPatternId, crate::execution_guarantees::PatternMeaning>,
    pub(in crate::analysis::guarantee) storage: &'a bray_bound_tree::StoragePlan,
    pub(in crate::analysis::guarantee) memory: &'a bray_bound_tree::CheckedMemoryOperations,
    pub(in crate::analysis::guarantee) checked_body: Option<&'a bray_bound_tree::CheckedBodySemantics>,
    pub(in crate::analysis::guarantee) contracts:
        &'a BTreeMap<BoundExpressionId, Vec<crate::ExecutionCompletionContract>>,
    pub(in crate::analysis) disposal: &'a super::super::cleanup::Plan,
    pub(in crate::analysis::guarantee) pointer_predicates:
        BTreeMap<bray_symbols::PredicateDefinitionSymbolId, &'static [usize]>,
    pub(in crate::analysis::guarantee) content_predicates: BTreeSet<bray_symbols::PredicateDefinitionSymbolId>,
    pub(in crate::analysis::guarantee) owned_allocation: Option<bray_symbols::PredicateDefinitionSymbolId>,
    pub(in crate::analysis::guarantee) initialized_range: Option<bray_symbols::PredicateDefinitionSymbolId>,
}

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    /// The execution place for a checked storage path, memoized for this body.
    pub(in crate::analysis::guarantee) fn storage_place(
        &self,
        path: &bray_bound_tree::StoragePath,
    ) -> Option<crate::ExecutionPlace> {
        if let Some(place) = self
            .storage_places
            .lock()
            .expect("storage place cache lock is not poisoned")
            .get(path)
        {
            return place.clone();
        }

        let place = crate::ExecutionPlace::storage_path(self.storage, path);

        self.storage_places
            .lock()
            .expect("storage place cache lock is not poisoned")
            .insert(path.clone(), place.clone());

        place
    }
}
