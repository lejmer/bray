use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    BoundExpressionId, CheckedMemoryOperations, Liveness, MemoryOperationStatus, StorageAccessPlan,
    StorageOperationStatus, StorageOutcomeRows, StoragePlan, StorageStateTarget, StorageSuspensionState,
    StorageValueBoundary, StorageValueRetirement,
};

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

use crate::analysis::id::{AnalysisBlockId, AnalysisOperationId};
use crate::analysis::model::AnalysisBlock;
use crate::analysis::storage_flow::decision::more_conservative;
use crate::analysis::storage_flow::memory::Target;
use crate::analysis::storage_flow::model::{StorageFlowInput, StorageFlowState};

use super::super::diagnostics::BlockChecks;
use super::super::snapshot::{BlockRecords, CleanupSnapshots, ReplacementState};

/// Captured storage that retires at one boundary, with how each value retires.
type Retirements = BTreeSet<(Target, StorageValueRetirement)>;

pub(super) fn retain_common<T: Eq>(known: &mut Option<T>, incoming: Option<T>) {
    if *known != incoming {
        *known = None;
    }
}

pub(in crate::analysis::storage_flow::check::analysis) fn merge_records<K: Ord, V>(
    records: &mut BTreeMap<K, V>,
    incoming: BTreeMap<K, V>,
    mut merge: impl FnMut(&mut V, V),
) {
    use std::collections::btree_map::Entry;

    for (key, value) in incoming {
        match records.entry(key) {
            Entry::Occupied(mut entry) => merge(entry.get_mut(), value),
            Entry::Vacant(entry) => {
                entry.insert(value);
            }
        }
    }
}

fn merge_suspension(previous: &mut StorageSuspensionState, snapshot: StorageSuspensionState) {
    if !snapshot.is_reachable() {
        return;
    }

    if !previous.is_reachable() {
        *previous = snapshot;
        return;
    }

    let mut initialization = previous.initialization().clone();

    initialization.join(snapshot.initialization());

    // An implicit exit has multiple incoming transfers.
    // Promise an active loan only when every path establishes it.
    *previous = StorageSuspensionState::new(
        previous.occurrence(),
        initialization,
        previous
            .active_borrows()
            .iter()
            .copied()
            .filter(|borrow| snapshot.active_borrows().binary_search(borrow).is_ok()),
        previous.cleanup_retention().iter().chain(snapshot.cleanup_retention()).copied(),
    )
    .with_execution_dependencies(
        previous
            .execution_retention()
            .iter()
            .chain(snapshot.execution_retention())
            .copied(),
        previous
            .unavailable_dependencies()
            .iter()
            .chain(snapshot.unavailable_dependencies())
            .copied(),
    );
}

pub(crate) struct StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(in crate::analysis::storage_flow::check::analysis) request: CheckerUnitView<'analysis, C>,
    pub(in crate::analysis::storage_flow::check::analysis) storage: &'analysis StoragePlan,
    pub(in crate::analysis::storage_flow::check::analysis) liveness: &'analysis Liveness,
    pub(in crate::analysis::storage_flow::check::analysis) refinements:
        &'analysis crate::analysis::refinement::RefinementUniverse,
    pub(in crate::analysis::storage_flow::check::analysis) memory: &'analysis CheckedMemoryOperations,
    pub(in crate::analysis::storage_flow::check::analysis) input: &'analysis StorageFlowInput,
    pub(in crate::analysis::storage_flow) execution:
        &'analysis crate::analysis::guarantee::ExecutionFlowDomain<'analysis, 'analysis, C>,
    pub(in crate::analysis::storage_flow::check::analysis) dependencies:
        &'analysis bray_bound_tree::CheckedDependencyContracts,
    pub(in crate::analysis::storage_flow::check::analysis) values: &'analysis crate::dependency::ValueInputs,
    pub(in crate::analysis::storage_flow::check::analysis) patterns: &'analysis bray_bound_tree::CheckedPatterns,
    pub(in crate::analysis::storage_flow::check::analysis) results: crate::dependency::ResultState,
    pub(in crate::analysis::storage_flow::check::analysis) trusted: crate::analysis::guarantee::TrustedChecks,
    pub(super) call_admission: Option<crate::analysis::guarantee::CallAdmissionChecks>,
    pub(super) preconditions: BTreeMap<bray_bound_tree::BoundExecutionSite, bool>,
    pub(super) statuses: BTreeMap<StorageAccessPlan, StorageOperationStatus>,
    pub(super) suspensions: BTreeMap<bray_bound_tree::BoundExecutionSite, StorageSuspensionState>,
    pub(in crate::analysis::storage_flow::check::analysis) deferred_calls:
        BTreeMap<bray_bound_tree::BoundExecutionSite, BTreeSet<bray_bound_tree::BodyBehaviorCall>>,
    pub(in crate::analysis::storage_flow::check::analysis) exits: CleanupSnapshots,
    pub(in crate::analysis::storage_flow) cleanup_continuations: Vec<StorageFlowState>,
    /// Suffixes captured by the operation in progress, with the outcome path of their state. They run
    /// together once every outcome lane has applied the operation.
    pub(in crate::analysis::storage_flow) captured_cleanup:
        Vec<(Option<crate::analysis::outcomes::OutcomePath>, StorageFlowState)>,
    pub(in crate::analysis::storage_flow::check::analysis) cleanup_remainders:
        BTreeMap<bray_bound_tree::StorageMutation, BTreeSet<bray_bound_tree::StorageCleanupRemainder>>,
    replacements: BTreeMap<StorageAccessPlan, ReplacementState>,
    pub(in crate::analysis::storage_flow::check::analysis) input_observation_scopes:
        BlockRecords<bray_bound_tree::BoundExecutionSite, bray_bound_tree::StorageMutationScope>,
    state_targets: BTreeMap<((StorageStateTarget, AnalysisOperationId), StorageOutcomeRows), Option<Target>>,
    pub(in crate::analysis::storage_flow::check::analysis) effects: BTreeSet<bray_symbols::DependencyStorageEffect>,
    pub(in crate::analysis::storage_flow::check::analysis) value_transitions: BTreeMap<
        (AnalysisOperationId, Option<bray_bound_tree::StorageDeferredProducer>),
        std::sync::Arc<[bray_bound_tree::StorageValueTransition]>,
    >,
    pub(super) operation_invalidations:
        BlockRecords<(AnalysisOperationId, bray_bound_tree::StorageOutcomeRows), bray_bound_tree::StorageInvalidation>,
    pub(in crate::analysis::storage_flow::check::analysis) pure_effect_premises: BTreeSet<AnalysisOperationId>,
    pub(super) normal_completions:
        BlockRecords<(AnalysisOperationId, bray_bound_tree::StorageOutcomeRows), bray_bound_tree::StorageCompletion>,
    pub(in crate::analysis::storage_flow::check::analysis) value_captures: BTreeMap<
        (AnalysisOperationId, Option<bray_bound_tree::StorageDeferredProducer>),
        std::sync::Arc<[bray_bound_tree::StorageValueCapture]>,
    >,
    pub(in crate::analysis::storage_flow::check::analysis) capture_retirements:
        BTreeMap<(bray_bound_tree::StorageMutation, StorageValueBoundary), Retirements>,
    pub(in crate::analysis::storage_flow::check::analysis) operation_retirements:
        BTreeMap<((AnalysisOperationId, StorageValueBoundary), StorageOutcomeRows), Retirements>,
    pub(in crate::analysis::storage_flow::check::analysis) synchronous_cleanup:
        BTreeSet<bray_symbols::DependencyRequirement>,
    pub(in crate::analysis::storage_flow::check::analysis) receiver_cleanup: BTreeSet<bray_symbols::TypeId>,
    pub(in crate::analysis::storage_flow) report_boundary: Option<BoundExpressionId>,
    block: Option<AnalysisBlockId>,
    pub(super) report_collections: BTreeSet<Option<BoundExpressionId>>,
    pub(in crate::analysis::storage_flow::check::analysis) reporting_completions:
        BTreeSet<bray_bound_tree::BoundExecutionSite>,
    pub(super) outcome_mutations: BlockRecords<bray_bound_tree::StorageMutation, bray_bound_tree::StorageInvalidation>,
    pub(in crate::analysis::storage_flow::check::analysis) completions:
        BlockRecords<bray_bound_tree::StorageMutation, bray_bound_tree::StorageCompletion>,
    pub(in crate::analysis::storage_flow::check::analysis) memory_decisions:
        BTreeMap<BoundExpressionId, MemoryOperationStatus>,
    pub(in crate::analysis::storage_flow::check::analysis) diagnostics: BlockChecks<C::UpstreamError>,
    pub(in crate::analysis::storage_flow::check::analysis) publish: bool,
    pub(in crate::analysis::storage_flow::check::analysis) is_recovered: bool,
    pub(in crate::analysis::storage_flow::check::analysis) query_failed: bool,
    /// Whether the escape check rejected storage of this evaluation that its result retains.
    pub(in crate::analysis::storage_flow::check::analysis) rejected_result_escape: bool,
}

impl<'analysis, C> StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    #[expect(
        clippy::too_many_arguments,
        reason = "the collector borrows the analysis tables it reads, which the domain hands to each block"
    )]
    pub(in crate::analysis::storage_flow) fn new(
        request: CheckerUnitView<'analysis, C>,
        storage: &'analysis StoragePlan,
        liveness: &'analysis Liveness,
        refinements: &'analysis crate::analysis::refinement::RefinementUniverse,
        memory: &'analysis CheckedMemoryOperations,
        input: &'analysis StorageFlowInput,
        execution: &'analysis crate::analysis::guarantee::ExecutionFlowDomain<'analysis, 'analysis, C>,
        dependencies: &'analysis bray_bound_tree::CheckedDependencyContracts,
        values: &'analysis crate::dependency::ValueInputs,
        patterns: &'analysis bray_bound_tree::CheckedPatterns,
        publish: bool,
    ) -> Self {
        Self {
            request,
            storage,
            liveness,
            refinements,
            memory,
            input,
            execution,
            dependencies,
            values,
            patterns,
            results: Default::default(),
            trusted: Default::default(),
            call_admission: None,
            preconditions: BTreeMap::new(),
            statuses: BTreeMap::new(),
            suspensions: BTreeMap::new(),
            deferred_calls: BTreeMap::new(),
            exits: CleanupSnapshots::default(),
            cleanup_continuations: Vec::new(),
            captured_cleanup: Vec::new(),
            cleanup_remainders: BTreeMap::new(),
            replacements: BTreeMap::new(),
            state_targets: BTreeMap::new(),
            value_transitions: BTreeMap::new(),
            operation_invalidations: BlockRecords::default(),
            pure_effect_premises: BTreeSet::new(),
            normal_completions: BlockRecords::default(),
            value_captures: BTreeMap::new(),
            capture_retirements: BTreeMap::new(),
            operation_retirements: BTreeMap::new(),
            input_observation_scopes: BlockRecords::default(),
            outcome_mutations: BlockRecords::default(),
            completions: BlockRecords::default(),
            effects: BTreeSet::new(),
            synchronous_cleanup: BTreeSet::new(),
            receiver_cleanup: BTreeSet::new(),
            report_boundary: None,
            block: None,
            report_collections: BTreeSet::new(),
            reporting_completions: BTreeSet::new(),
            memory_decisions: BTreeMap::new(),
            diagnostics: BlockChecks::default(),
            publish,
            is_recovered: false,
            query_failed: false,
            rejected_result_escape: false,
        }
    }

    /// Combines the records of another block, or of another outcome lane of the
    /// operation in progress, as if they had been recorded after this collector's own.
    pub(in crate::analysis::storage_flow) fn merge(&mut self, incoming: Self) {
        self.diagnostics.append(incoming.diagnostics);
        self.trusted.merge_block_failures(incoming.trusted);
        self.exits.merge(incoming.exits);
        self.is_recovered |= incoming.is_recovered;
        self.query_failed |= incoming.query_failed;
        self.rejected_result_escape |= incoming.rejected_result_escape;
        self.cleanup_continuations.extend(incoming.cleanup_continuations);
        self.captured_cleanup.extend(incoming.captured_cleanup);
        self.operation_invalidations.append(incoming.operation_invalidations);
        self.pure_effect_premises.extend(incoming.pure_effect_premises);
        self.normal_completions.append(incoming.normal_completions);
        self.input_observation_scopes.append(incoming.input_observation_scopes);
        self.outcome_mutations.append(incoming.outcome_mutations);
        self.completions.append(incoming.completions);
        self.effects.extend(incoming.effects);
        self.report_collections.extend(incoming.report_collections);
        self.reporting_completions.extend(incoming.reporting_completions);
        self.synchronous_cleanup.extend(incoming.synchronous_cleanup);
        self.receiver_cleanup.extend(incoming.receiver_cleanup);

        merge_records(&mut self.value_captures, incoming.value_captures, |known, reached| {
            bray_bound_tree::merge_storage_value_captures(known, &reached);
        });

        merge_records(&mut self.value_transitions, incoming.value_transitions, |known, reached| {
            bray_bound_tree::merge_storage_value_transitions(known, &reached);
        });

        merge_records(&mut self.state_targets, incoming.state_targets, retain_common);

        merge_records(
            &mut self.operation_retirements,
            incoming.operation_retirements,
            BTreeSet::extend,
        );

        merge_records(&mut self.deferred_calls, incoming.deferred_calls, BTreeSet::extend);
        merge_records(&mut self.cleanup_remainders, incoming.cleanup_remainders, BTreeSet::extend);
        merge_records(&mut self.capture_retirements, incoming.capture_retirements, BTreeSet::extend);

        merge_records(&mut self.preconditions, incoming.preconditions, |known, reached| {
            *known &= reached
        });

        merge_records(&mut self.statuses, incoming.statuses, |known, reached| {
            *known = more_conservative(*known, reached);
        });

        merge_records(&mut self.replacements, incoming.replacements, ReplacementState::merge);
        merge_records(&mut self.suspensions, incoming.suspensions, merge_suspension);

        merge_records(&mut self.memory_decisions, incoming.memory_decisions, |known, reached| {
            *known = super::super::memory::conservative_memory_status(*known, reached);
        });
    }

    /// Runs independent outcome lanes, possibly concurrently.
    pub(in crate::analysis::storage_flow) fn for_each_lane(&mut self, count: usize, work: &(dyn Fn(usize) + Sync)) {
        if let Err(error) = self.request.context().for_each_index(count, work) {
            self.fail_query(error);
        }
    }

    /// A collector for one outcome lane of the operation in progress. It shares
    /// this collector's block context and starts without records of its own.
    pub(in crate::analysis::storage_flow) fn lane(&self) -> Self {
        let mut lane = Self::new(
            self.request,
            self.storage,
            self.liveness,
            self.refinements,
            self.memory,
            self.input,
            self.execution,
            self.dependencies,
            self.values,
            self.patterns,
            self.publish,
        );

        lane.report_boundary = self.report_boundary;
        lane.block = self.block;
        lane.diagnostics.block = self.block;
        lane.trusted.block = self.block;
        lane.query_failed = self.query_failed;

        lane
    }

    pub(super) fn enter_block(&mut self, block: &AnalysisBlock) {
        self.query_failed = false;
        self.report_boundary = block.report_boundary();
        self.block = Some(block.id());
        self.diagnostics.block = self.block;
        self.trusted.block = self.block;
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn fail_query(
        &mut self,
        error: CheckerQueryError<C::UpstreamError>,
    ) {
        if self.publish && !self.query_failed {
            self.diagnostics.record_query_failure(error);
        }

        self.query_failed = true;
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn block(&self) -> AnalysisBlockId {
        self.block.expect("published observation belongs to its reached block")
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn record_state_target(
        &mut self,
        (operation, rows): (AnalysisOperationId, Option<&StorageOutcomeRows>),
        access: StorageStateTarget,
        target: Option<Target>,
    ) {
        self.state_targets
            .entry(((access, operation), rows.cloned().unwrap_or_default()))
            .and_modify(|previous| {
                if previous.as_ref() != target.as_ref() {
                    *previous = None;
                }
            })
            .or_insert(target);
    }

    pub(super) fn take_state_targets(
        &mut self,
    ) -> BTreeMap<((StorageStateTarget, AnalysisOperationId), StorageOutcomeRows), Option<Target>> {
        std::mem::take(&mut self.state_targets)
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn record_replacement(
        &mut self,
        plan: StorageAccessPlan,
        incoming: ReplacementState,
    ) {
        match self.replacements.entry(plan) {
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                entry.get_mut().merge(incoming);
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(incoming);
            }
        }
    }

    pub(super) fn replacement_decisions(
        &self,
    ) -> impl Iterator<Item = bray_bound_tree::StorageReplacementDecision> + '_ {
        self.replacements
            .iter()
            .filter(|(plan, _)| self.statuses.get(plan) == Some(&StorageOperationStatus::Valid))
            .map(|(plan, state)| {
                bray_bound_tree::StorageReplacementDecision::new(
                    plan.expression(),
                    plan.access(),
                    state.state,
                    state.moved.iter().cloned(),
                    state.definitely_absent.iter().cloned(),
                    state.recovered,
                )
            })
    }

    pub(super) fn record_suspension(
        &mut self,
        state: &StorageFlowState,
        occurrence: bray_bound_tree::BoundExecutionSite,
        retained: impl IntoIterator<Item = bray_bound_tree::BoundDependencySubject>,
        unavailable: impl IntoIterator<
            Item = (
                bray_bound_tree::BoundDependencySubject,
                bray_bound_tree::BoundDependencyRequirementKind,
            ),
        >,
    ) {
        if !self.publish {
            return;
        }

        let snapshot = StorageSuspensionState::new(
            occurrence,
            // Publication keeps this snapshot while analysis continues.
            state.initialization.clone(),
            state.definitely_active_borrows.iter().copied(),
            state.retained_dependencies(self.input),
        )
        .with_execution_dependencies(retained, unavailable);

        match self.suspensions.entry(occurrence) {
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                merge_suspension(entry.get_mut(), snapshot);
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(snapshot);
            }
        }
    }
}
