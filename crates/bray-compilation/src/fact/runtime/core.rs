use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::WorkerBudget;
use crate::profile::{
    CompilationProfileConfiguration, CompilationProfileContext, CompilationProfileReport, ProfileSession,
    profile_query_kind,
};
#[cfg(test)]
use std::fmt;

use super::super::records::FactRecords;
use super::super::scheduler::FactScheduler;
use super::super::task::{
    FactTaskContext, FactTaskIdentity, RecordedDependencies, RuntimeIdentity, active_facts, capture_evaluations,
    current_context, record_completed_request, record_frozen_fact, record_input, request_cycle, run_with_evaluations,
};
use super::super::{
    CapacityResource, CompilationFactKey, CompilationInputKey, CompilationInputs, FactCell, FactNumber, FactQueryError,
    FactRuntimeFailure, QueryPriority, QueryPriorityDemand, SourceEdit, SynchronizationComponent,
};

#[derive(Debug)]
pub(crate) struct FactRuntime {
    next_task: AtomicU64,
    records: Mutex<FactRecords>,
    /// The threads that wait for an evaluation on another thread.
    waits: Mutex<Vec<Wait>>,
    inputs: CompilationInputs,
    scheduler: FactScheduler,
    profile: Option<Arc<ProfileSession>>,
    #[cfg(test)]
    observer: Mutex<Option<FactEvaluationTestObserver>>,
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct FactEvaluationTestObserver(Arc<dyn Fn(&CompilationFactKey) + Send + Sync>);

#[cfg(test)]
impl FactEvaluationTestObserver {
    pub(crate) fn new(observe: impl Fn(&CompilationFactKey) + Send + Sync + 'static) -> Self {
        Self(Arc::new(observe))
    }

    fn observe(&self, key: &CompilationFactKey) {
        self.0(key);
    }
}

#[cfg(test)]
impl fmt::Debug for FactEvaluationTestObserver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FactEvaluationTestObserver")
    }
}

/// A thread that waits until another thread ends an evaluation.
#[derive(Debug)]
struct Wait {
    /// What the thread evaluates. All of it waits, because it needs what the innermost evaluation returns.
    requesters: Arc<[FactTaskContext]>,
    owner: FactTaskIdentity,
}

impl FactRuntime {
    #[cfg(test)]
    pub(crate) fn new(worker_budget: WorkerBudget) -> Self {
        Self::with_profile(worker_budget, None)
    }

    pub(crate) fn with_profile(
        worker_budget: WorkerBudget,
        profile: Option<(CompilationProfileConfiguration, CompilationProfileContext)>,
    ) -> Self {
        let profile =
            profile.map(|(configuration, context)| ProfileSession::new(configuration, worker_budget.get(), context));

        Self {
            next_task: AtomicU64::new(0),
            records: Mutex::default(),
            waits: Mutex::default(),
            inputs: CompilationInputs::default(),
            scheduler: FactScheduler::with_profile(worker_budget, profile.as_ref().map(Arc::clone)),
            profile,
            #[cfg(test)]
            observer: Mutex::new(None),
        }
    }

    pub(crate) fn updated(
        &self,
        worker_budget: WorkerBudget,
        inputs: CompilationInputs,
        profile: Option<Arc<ProfileSession>>,
        edits: &[SourceEdit],
    ) -> (Self, BTreeSet<CompilationFactKey>) {
        let identity_namespace_matches = self.inputs.has_same_identity_namespace(&inputs, |source| {
            edits.iter().any(|edit| edit.source == source && edit.keeps_surface())
        });

        let (records, invalidated) = self.records(None).retained(&inputs, identity_namespace_matches, edits);

        let reusable = records.keys().cloned().collect();

        record_snapshot_profile(profile.as_deref(), &reusable, &invalidated);

        let runtime = Self {
            next_task: AtomicU64::new(0),
            records: Mutex::new(records),
            waits: Mutex::default(),
            inputs,
            scheduler: FactScheduler::with_profile(worker_budget, profile.as_ref().map(Arc::clone)),
            profile,
            #[cfg(test)]
            observer: Mutex::new(None),
        };

        (runtime, reusable)
    }

    /// Returns whether the next snapshot has to start without results, so that what this chain of snapshots left behind
    /// is freed.
    pub(crate) fn is_worn_out(&self) -> bool {
        self.records(None).are_worn_out()
    }

    /// Returns a cell that holds `value` for a fact that an update has already recorded.
    pub(crate) fn recorded_cell<T>(&self, key: CompilationFactKey, value: T) -> FactCell<T> {
        let fact = self
            .records(None)
            .number(&key)
            .unwrap_or_else(|| panic!("the update has not recorded {key:?}"));

        FactCell::filled(Arc::new(key), fact, value)
    }

    pub(crate) fn set_inputs(&mut self, inputs: CompilationInputs) {
        self.inputs = inputs;
    }

    pub(crate) fn input_snapshot(&self) -> CompilationInputs {
        self.inputs.clone()
    }

    pub(crate) fn record_input(&self, key: CompilationInputKey) -> Result<(), FactQueryError> {
        let fingerprint = key.fixed_bit().is_none().then(|| self.inputs.get(&key)).flatten();

        record_input(self.identity(), &key, fingerprint)
    }

    pub(crate) fn record_frozen_fact(&self, key: &CompilationFactKey) -> Result<(), FactQueryError> {
        let Some(bit) = key.frozen_bit() else {
            panic!("query runtime InvalidFrozenFact contract failed: fact={:?}", key);
        };

        record_frozen_fact(self.identity(), bit)
    }

    #[inline(always)]
    pub(crate) fn profile(&self) -> Option<&ProfileSession> {
        self.profile.as_deref()
    }

    pub(crate) fn profile_session(&self) -> Option<Arc<ProfileSession>> {
        self.profile.as_ref().map(Arc::clone)
    }

    pub(crate) fn profile_configuration(&self) -> Option<CompilationProfileConfiguration> {
        self.profile.as_ref().map(|profile| profile.configuration())
    }

    pub(crate) fn profile_report(&self) -> Option<CompilationProfileReport> {
        self.profile.as_ref().map(|profile| profile.report())
    }

    pub(crate) fn run<T>(
        &self,
        priority: QueryPriority,
        operation: impl FnOnce() -> Result<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        self.scheduler.run(priority, operation)?
    }

    pub(crate) fn run_demand<T>(
        &self,
        priority: &QueryPriorityDemand,
        operation: impl FnOnce() -> Result<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        self.scheduler.run_demand(priority, operation)?
    }

    /// Releases the current slot while `wait` blocks on a fact that another task computes.
    pub(crate) fn wait_without_slot<T>(&self, wait: impl FnOnce() -> T) -> Result<T, FactQueryError> {
        self.scheduler.wait_without_slot(wait)
    }

    pub(crate) fn current_priority(&self) -> Result<Option<QueryPriority>, FactQueryError> {
        self.scheduler.current_priority()
    }

    pub(crate) fn promote_priority(&self, priority: &QueryPriorityDemand, requested: QueryPriority) {
        self.scheduler.promote(priority, requested);
    }

    pub(crate) fn map_indexed<T>(
        &self,
        len: usize,
        operation: impl Fn(usize) -> T + Send + Sync,
    ) -> Result<Vec<T>, FactQueryError>
    where
        T: Send,
    {
        let evaluations = capture_evaluations()?;

        let priority = self.current_priority()?.unwrap_or(QueryPriority::Normal);

        let results = self.scheduler.map_indexed(priority, len, |index| {
            run_with_evaluations(&evaluations, || Ok(operation(index)))
        })?;

        results.into_iter().collect()
    }

    /// Fails if the current task already evaluates the fact that `cycle_key` asks for.
    ///
    /// The requester depends on that fact, because it can recover from the failure. An edit that ends the cycle then
    /// invalidates both.
    pub(crate) fn check_request_cycle(&self, cycle_key: &CompilationFactKey) -> Result<(), FactQueryError> {
        let Some((cycle, fact)) = request_cycle(self.identity(), cycle_key)? else {
            return Ok(());
        };

        record_completed_request(self.identity(), || Ok(self.records(Some(&fact)).reserve(&fact)))?;

        Err(FactQueryError::Cycle(cycle))
    }

    pub(crate) fn record_completed_request(&self, fact: FactNumber) -> Result<(), FactQueryError> {
        record_completed_request(self.identity(), || Ok(fact))
    }

    /// Records a request for `key` whose answer came with the value of another published fact.
    pub(crate) fn record_answered_request(&self, key: &CompilationFactKey) -> Result<(), FactQueryError> {
        record_completed_request(self.identity(), || {
            let number = self.records(Some(key)).number(key);

            Ok(number.unwrap_or_else(|| panic!("completed dependency {key:?} has no record")))
        })
    }

    pub(crate) fn current_task_context(&self) -> Result<Option<FactTaskContext>, FactQueryError> {
        current_context(self.identity())
    }

    pub(crate) fn task_with_cycle_key(
        &self,
        key: Arc<CompilationFactKey>,
        cycle_key: Option<CompilationFactKey>,
    ) -> Result<FactTaskContext, FactQueryError> {
        let identity = self
            .next_task
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| current.checked_add(1))
            .map(FactTaskIdentity)
            .map_err(|_| FactRuntimeFailure::CapacityExhausted {
                resource: CapacityResource::TaskIdentity,
                fact: Some(key.as_ref().clone()),
                task: None,
            })?;

        Ok(FactTaskContext::with_cycle_key(self.identity(), identity, key, cycle_key))
    }

    #[cfg(test)]
    pub(crate) fn set_test_observer(&self, observer: FactEvaluationTestObserver) -> Result<(), FactQueryError> {
        let mut current = self.observer.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}",
                SynchronizationComponent::RuntimeDependencies
            )
        });

        *current = Some(observer);

        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn observe(&self, key: &CompilationFactKey) {
        let observer = self
            .observer
            .lock()
            .unwrap_or_else(|_| {
                panic!(
                    "query runtime SynchronizationPoisoned contract failed: component={:?}, fact={:?}",
                    SynchronizationComponent::RuntimeDependencies,
                    Some(key)
                )
            })
            .clone();

        if let Some(observer) = observer {
            observer.observe(key);
        }
    }

    /// Returns what `select` picks from the facts that the current task is evaluating, outermost first.
    pub(crate) fn active_facts<T>(
        &self,
        select: impl FnMut(&CompilationFactKey) -> Option<T>,
    ) -> Result<Vec<T>, FactQueryError> {
        active_facts(self.identity(), select)
    }

    /// Registers that the current thread waits for the evaluation of `owner`, or returns none if `owner` waits for the
    /// current thread. It can't end then while the thread waits.
    pub(crate) fn wait_for(&self, owner: FactTaskIdentity) -> Result<Option<WaitGuard<'_>>, FactQueryError> {
        let requesters = capture_evaluations()?;
        let mut waits = self.waits();

        if waits_for_any(&waits, owner, &requesters) {
            return Ok(None);
        }

        // The guard finds the wait by the same evaluations.
        waits.push(Wait { requesters: Arc::clone(&requesters), owner });

        Ok(Some(WaitGuard { runtime: self, requesters, owner }))
    }

    fn waits(&self) -> MutexGuard<'_, Vec<Wait>> {
        self.waits.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}",
                SynchronizationComponent::RuntimeWaits
            )
        })
    }

    /// Locks the records to look for `fact` or to change its record.
    fn records(&self, fact: Option<&CompilationFactKey>) -> MutexGuard<'_, FactRecords> {
        self.records.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}, fact={fact:?}",
                SynchronizationComponent::RuntimeDependencies
            )
        })
    }

    fn identity(&self) -> RuntimeIdentity {
        RuntimeIdentity(std::ptr::from_ref(self).addr())
    }

    /// Records what the value of `key` depends on.
    pub(crate) fn record(&self, key: Arc<CompilationFactKey>, dependencies: RecordedDependencies) -> FactNumber {
        let mut input_dependencies = dependencies.inputs;

        for (index, input) in CompilationInputKey::FIXED.iter().enumerate() {
            if dependencies.fixed_inputs & (1 << index) == 0 {
                continue;
            }

            let fingerprint = self
                .inputs
                .get(input)
                .unwrap_or_else(|| panic!("fact {key:?}: fixed input {input:?} has no fingerprint"));

            input_dependencies.insert(input.clone(), fingerprint);
        }

        let mut records = self.records(Some(&key));
        let mut fact_dependencies = dependencies.facts;

        for (index, fact) in CompilationFactKey::FROZEN.iter().enumerate() {
            if dependencies.frozen_facts & (1 << index) == 0 {
                continue;
            }

            let number = records
                .number(fact)
                .unwrap_or_else(|| panic!("fact {key:?}: completed dependency {fact:?} has no record"));

            fact_dependencies.push(number);
        }

        records.insert(key, fact_dependencies, input_dependencies)
    }

    #[cfg(test)]
    pub(crate) fn dependencies(
        &self,
        key: &CompilationFactKey,
    ) -> Result<Option<Box<[CompilationFactKey]>>, FactQueryError> {
        Ok(self.records(Some(key)).dependencies(key))
    }

    #[cfg(test)]
    pub(crate) fn input_dependencies(
        &self,
        key: &CompilationFactKey,
    ) -> Result<Option<Box<[CompilationInputKey]>>, FactQueryError> {
        Ok(self.records(Some(key)).input_dependencies(key))
    }
}

fn record_snapshot_profile(
    profile: Option<&ProfileSession>,
    reusable: &BTreeSet<CompilationFactKey>,
    invalidated: &BTreeSet<CompilationFactKey>,
) {
    let Some(profile) = profile else {
        return;
    };

    for fact in reusable {
        profile.record_cross_snapshot_reuse(profile_query_kind(fact));
    }

    for fact in invalidated {
        profile.record_invalidation(profile_query_kind(fact));
    }
}

#[cfg(test)]
impl Default for FactRuntime {
    fn default() -> Self {
        Self::new(WorkerBudget::serial())
    }
}

/// Whether the task `owner` waits, directly or through other tasks, for one of `requesters`.
///
/// A wait can outlive its evaluation until its thread wakes. A task that ended waits for nothing, so such a wait leads
/// nowhere. A wait for a superseded evaluation can still lead somewhere. The fact is then computed once more.
fn waits_for_any(waits: &[Wait], owner: FactTaskIdentity, requesters: &[FactTaskContext]) -> bool {
    let includes = |contexts: &[FactTaskContext], task| contexts.iter().any(|context| context.identity() == task);

    let mut pending = vec![owner];
    let mut visited = BTreeSet::from([owner]);

    while let Some(current) = pending.pop() {
        if includes(requesters, current) {
            return true;
        }

        let owners = waits
            .iter()
            .filter(|wait| includes(&wait.requesters, current))
            .map(|wait| wait.owner);

        pending.extend(owners.filter(|owner| visited.insert(*owner)));
    }

    false
}

/// The registered wait of a thread, which lasts as long as the guard.
pub(crate) struct WaitGuard<'a> {
    runtime: &'a FactRuntime,
    requesters: Arc<[FactTaskContext]>,
    owner: FactTaskIdentity,
}

impl Drop for WaitGuard<'_> {
    fn drop(&mut self) {
        // Preserve an existing unwind if wait cleanup also encounters poisoned state.
        let Ok(mut waits) = self.runtime.waits.lock() else {
            assert!(std::thread::panicking(), "query guard state must remain unpoisoned");

            return;
        };

        // Threads that continue the same evaluations can wait for the same task. Their waits are equal, so any one goes.
        let index = waits
            .iter()
            .position(|wait| wait.owner == self.owner && Arc::ptr_eq(&wait.requesters, &self.requesters))
            .expect("a guarded wait is registered");

        waits.swap_remove(index);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{Arc, Mutex};

    use bray_declarations::ModulePartId;
    use bray_source::SourceId;

    use super::{FactEvaluationTestObserver, FactRuntime, run_with_evaluations};
    use crate::WorkerBudget;
    use crate::fact::{CancellationToken, CompilationFactKey, CompilationInputKey, CompilationInputs, FactCell};

    #[test]
    fn evaluation_observation_records_only_started_computations() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cell = FactCell::new();
        let observed = Arc::new(Mutex::new(Vec::new()));
        let observer_keys = Arc::clone(&observed);

        runtime
            .set_test_observer(FactEvaluationTestObserver::new(move |key| {
                observer_keys
                    .lock()
                    .unwrap_or_else(|_| panic!("evaluation log must remain available"))
                    .push(key.clone());
            }))
            .unwrap_or_else(|error| panic!("runtime must accept test observation: {error:?}"));

        let first = cell.get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &cancellation, || Ok(7_u32));

        let repeated = cell.get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &cancellation, || Ok(9_u32));

        assert_eq!(first, Ok(&7));
        assert_eq!(repeated, Ok(&7));

        assert_eq!(
            *observed
                .lock()
                .unwrap_or_else(|_| panic!("evaluation log must remain available")),
            [CompilationFactKey::SyntaxTree]
        );
    }

    #[test]
    fn input_fingerprints_drive_exact_transitive_reuse() {
        let mut runtime = FactRuntime::default();
        let input_key = CompilationInputKey::SourceDiagnostics;
        let mut inputs = CompilationInputs::default();

        inputs.insert(input_key.clone(), &7_u8);
        runtime.set_inputs(inputs.clone());

        let cancellation = CancellationToken::new();
        let source = FactCell::new();
        let consumer = FactCell::new();
        let source_key = CompilationFactKey::SyntaxTree;
        let consumer_key = CompilationFactKey::DeclarationTable;

        let result = consumer.get_or_compute(&runtime, consumer_key.clone(), &cancellation, || {
            source.get_or_compute(&runtime, source_key.clone(), &cancellation, || {
                runtime.record_input(input_key.clone())?;

                Ok(11_u8)
            })?;

            Ok(13_u8)
        });

        assert_eq!(result, Ok(&13));

        let (_, unchanged) = runtime.updated(WorkerBudget::serial(), inputs, None, &[]);

        assert_eq!(unchanged, BTreeSet::from([source_key.clone(), consumer_key.clone()]));

        let mut changed_inputs = CompilationInputs::default();

        changed_inputs.insert(input_key, &8_u8);

        let (_, changed) = runtime.updated(WorkerBudget::serial(), changed_inputs, None, &[]);

        assert!(changed.is_empty());
    }

    #[test]
    fn snapshot_local_semantic_keys_are_not_compared_across_snapshots() {
        let mut runtime = FactRuntime::default();
        let key = CompilationFactKey::ModuleContributionGate(ModulePartId::new(7));
        let mut inputs = CompilationInputs::default();

        inputs.insert(CompilationInputKey::SourceSet, &[1_u8]);
        runtime.set_inputs(inputs);

        runtime.records(None).insert(Arc::new(key), [], BTreeMap::new());

        let mut updated_inputs = CompilationInputs::default();

        updated_inputs.insert(CompilationInputKey::SourceSet, &[2_u8]);

        let (_, reusable) = runtime.updated(WorkerBudget::serial(), updated_inputs, None, &[]);

        assert!(reusable.is_empty());
    }

    #[test]
    fn deep_and_expansion_heavy_invalidation_is_iterative_and_precise() {
        const DEPTH: u32 = 20_000;
        const WIDTH: u32 = 20_000;

        let mut runtime = FactRuntime::default();
        let deep_root = source_syntax_key(0);
        let wide_root = CompilationFactKey::SyntaxTree;
        let unrelated = CompilationFactKey::CheckDiagnostics;

        let mut previous_inputs = CompilationInputs::default();

        previous_inputs.insert(CompilationInputKey::SourceDiagnostics, &0_u8);
        previous_inputs.insert(CompilationInputKey::ProductKind, &0_u8);
        runtime.set_inputs(previous_inputs.clone());

        {
            let mut records = runtime.records(None);

            let deep_input = previous_inputs
                .get(&CompilationInputKey::SourceDiagnostics)
                .unwrap_or_else(|| panic!("deep invalidation input must exist"));

            let mut deepest = records.insert(
                Arc::new(deep_root.clone()),
                [],
                BTreeMap::from([(CompilationInputKey::SourceDiagnostics, deep_input)]),
            );

            for index in 1..DEPTH {
                let key = source_syntax_key(index);

                deepest = records.insert(Arc::new(key), [deepest], BTreeMap::new());
            }

            let wide_input = previous_inputs
                .get(&CompilationInputKey::ProductKind)
                .unwrap_or_else(|| panic!("wide invalidation input must exist"));

            let widest = records.insert(
                Arc::new(wide_root.clone()),
                [],
                BTreeMap::from([(CompilationInputKey::ProductKind, wide_input)]),
            );

            for index in 0..WIDTH {
                let key = declaration_chunk_key(index);

                records.insert(Arc::new(key), [widest], BTreeMap::new());
            }

            records.insert(Arc::new(unrelated.clone()), [], BTreeMap::new());
        }

        let mut updated_inputs = CompilationInputs::default();

        updated_inputs.insert(CompilationInputKey::SourceDiagnostics, &1_u8);
        updated_inputs.insert(CompilationInputKey::ProductKind, &1_u8);

        let (_, reusable) = runtime.updated(WorkerBudget::serial(), updated_inputs, None, &[]);

        assert_eq!(reusable, BTreeSet::from([unrelated]));
        assert!(!reusable.contains(&deep_root));
        assert!(!reusable.contains(&wide_root));
        assert!(!reusable.contains(&source_syntax_key(DEPTH - 1)));
        assert!(!reusable.contains(&declaration_chunk_key(WIDTH - 1)));
    }

    #[test]
    fn non_frozen_facts_retain_the_rejected_fact_identity() {
        let runtime = FactRuntime::default();

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime.record_frozen_fact(&CompilationFactKey::DeclarationTable)
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("InvalidFrozenFact"));
    }

    #[test]
    fn poisoned_dependency_state_reports_the_runtime_component() {
        let runtime = FactRuntime::default();

        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _records = runtime.records(None);

            panic!("poison runtime dependency state");
        }));

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime.dependencies(&CompilationFactKey::SyntaxTree)
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("SynchronizationPoisoned"));
        assert!(message.contains("SyntaxTree"));
    }

    #[test]
    fn a_task_waits_until_its_last_thread_stops_waiting() {
        let runtime = FactRuntime::default();

        let task = |key: CompilationFactKey| {
            runtime
                .task_with_cycle_key(key.into(), None)
                .expect("a new runtime has free task identities")
        };

        let parent = task(CompilationFactKey::CheckDiagnostics);
        let child = task(CompilationFactKey::DeclarationTable);
        let parents = Arc::from([parent.clone()]);
        let children = Arc::from([child.clone()]);

        let wait = |evaluations, owner| {
            run_with_evaluations(evaluations, || runtime.wait_for(owner)).expect("the evaluations are recording")
        };

        let first = wait(&parents, child.identity());
        let second = wait(&parents, child.identity());

        assert!(first.is_some() && second.is_some());

        drop(first);

        assert!(
            wait(&children, parent.identity()).is_none(),
            "each task would wait for the other"
        );

        drop(second);

        assert!(wait(&children, parent.identity()).is_some());
    }

    fn source_syntax_key(index: u32) -> CompilationFactKey {
        CompilationFactKey::SourceUnitSyntax(SourceId::new(index))
    }

    fn declaration_chunk_key(index: u32) -> CompilationFactKey {
        CompilationFactKey::DeclarationChunk(SourceId::new(index))
    }
}
