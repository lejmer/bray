use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

#[cfg(test)]
use std::fmt;

use super::{
    CancellationToken, CancellationWaker, CompilationFactKey, EvaluationCommit, FactNumber, FactQueryError,
    FactRuntime, FactTaskIdentity, QueryPriority, QueryPriorityDemand, SharedCancellation, SynchronizationComponent,
};
use crate::profile::CompilationProfileOutcome;

use super::runtime::{EvaluationGuard, FactWait};

#[derive(Debug)]
pub(crate) struct FactCell<T> {
    storage: Arc<FactCellStorage<T>>,
}

#[derive(Debug)]
struct FactCellStorage<T> {
    publication: OnceLock<FactCellPublication<T>>,
    published: AtomicBool,
    state: Mutex<FactCellState>,
    changed: Condvar,
    #[cfg(test)]
    observer: Mutex<Option<FactCellTestObserver>>,
}

#[derive(Debug)]
struct FactCellPublication<T> {
    key: Arc<CompilationFactKey>,
    fact: FactNumber,
    value: T,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FactCellTestEvent {
    Computing,
    Waiting,
    Computed,
    Abandoned(FactTaskIdentity),
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct FactCellTestObserver(Arc<dyn Fn(FactCellTestEvent) + Send + Sync>);

#[cfg(test)]
impl FactCellTestObserver {
    pub(crate) fn new(observe: impl Fn(FactCellTestEvent) + Send + Sync + 'static) -> Self {
        Self(Arc::new(observe))
    }

    fn observe(&self, event: FactCellTestEvent) {
        self.0(event);
    }
}

#[cfg(test)]
impl fmt::Debug for FactCellTestObserver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FactCellTestObserver")
    }
}

#[derive(Clone, Debug)]
enum FactCellState {
    Vacant,
    Computing {
        task: FactTaskIdentity,
        key: Arc<CompilationFactKey>,
        cancellation: SharedCancellation,
        priority: QueryPriorityDemand,
        /// Whether a thread waits for the end of this evaluation.
        awaited: bool,
    },
    Ready,
}

impl<T> FactCellStorage<T> {
    /// Changes the locked state, and wakes the waits on the evaluation that it held.
    fn change(&self, state: &mut FactCellState, next: FactCellState) {
        if let FactCellState::Computing { awaited: true, .. } = std::mem::replace(state, next) {
            self.changed.notify_all();
        }
    }

    /// Wakes every wait on this cell. Taking the lock first means a waiter that has checked its
    /// state is already waiting.
    fn wake(&self) {
        let state = self.state.lock();

        self.changed.notify_all();

        drop(state);
    }
}

impl<T> FactCell<T> {
    pub(crate) fn new() -> Self {
        Self::with_publication(OnceLock::new(), FactCellState::Vacant)
    }

    /// Creates a cell with the published value of a recorded fact.
    pub(super) fn filled(key: Arc<CompilationFactKey>, fact: FactNumber, value: T) -> Self {
        Self::with_publication(OnceLock::from(FactCellPublication { key, fact, value }), FactCellState::Ready)
    }

    fn with_publication(publication: OnceLock<FactCellPublication<T>>, state: FactCellState) -> Self {
        Self {
            storage: Arc::new(FactCellStorage {
                published: AtomicBool::new(publication.get().is_some()),
                publication,
                state: Mutex::new(state),
                changed: Condvar::new(),
                #[cfg(test)]
                observer: Mutex::new(None),
            }),
        }
    }

    pub(crate) fn get(&self) -> Option<&T> {
        self.storage.publication.get().map(|publication| &publication.value)
    }

    pub(crate) fn get_if_published(&self, key: &CompilationFactKey) -> Option<&T> {
        self.published(key).map(|publication| &publication.value)
    }

    fn published(&self, key: &CompilationFactKey) -> Option<&FactCellPublication<T>> {
        // Acquire pairs with final Release publication after the dependency record commits.
        if !self.storage.published.load(Ordering::Acquire) {
            return None;
        }

        let publication = self
            .storage
            .publication
            .get()
            .expect("published fact flag requires an immutable value");

        // Comparing two keys costs more than the rest of a request for a published fact.
        debug_assert_eq!(publication.key.as_ref(), key, "published fact key mismatch");

        Some(publication)
    }

    #[cfg(test)]
    pub(crate) fn shares_storage_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.storage, &other.storage)
    }

    #[cfg(test)]
    pub(crate) fn storage_reference_count(&self) -> usize {
        Arc::strong_count(&self.storage)
    }

    pub(crate) fn updated(
        &self,
        key: &CompilationFactKey,
        reusable: &std::collections::BTreeSet<CompilationFactKey>,
    ) -> Self {
        if !reusable.contains(key) {
            return Self::new();
        }

        self.reused(key).unwrap_or_default()
    }

    pub(super) fn reused(&self, key: &CompilationFactKey) -> Option<Self> {
        // Reused cells share one immutable publication allocation across snapshots.
        self.is_ready_for(key).then(|| self.clone())
    }

    pub(super) fn is_ready_for(&self, key: &CompilationFactKey) -> bool {
        self.get_if_published(key).is_some()
    }

    #[cfg(test)]
    fn is_vacant(&self) -> bool {
        let state = self.storage.state.lock().expect("retained fact state must remain unpoisoned");

        matches!(*state, FactCellState::Vacant)
    }

    pub(crate) fn get_or_compute(
        &self,
        runtime: &FactRuntime,
        key: CompilationFactKey,
        cancellation: &CancellationToken,
        compute: impl FnOnce() -> Result<T, FactQueryError> + Send,
    ) -> Result<&T, FactQueryError>
    where
        T: Send + Sync + 'static,
    {
        self.get_or_compute_requested_with_cycle_key_and_priority(
            runtime,
            key,
            None,
            cancellation,
            || {
                runtime
                    .current_priority()
                    .map(|priority| priority.unwrap_or(QueryPriority::Normal))
            },
            |_| compute(),
        )
    }

    pub(crate) fn get_or_compute_with_priority(
        &self,
        runtime: &FactRuntime,
        key: CompilationFactKey,
        cancellation: &CancellationToken,
        priority: QueryPriority,
        compute: impl FnOnce() -> Result<T, FactQueryError> + Send,
    ) -> Result<&T, FactQueryError>
    where
        T: Send + Sync + 'static,
    {
        self.get_or_compute_requested_with_cycle_key_and_priority(
            runtime,
            key,
            None,
            cancellation,
            || Ok(priority),
            |_| compute(),
        )
    }

    pub(crate) fn get_or_compute_requested(
        &self,
        runtime: &FactRuntime,
        key: CompilationFactKey,
        cancellation: &CancellationToken,
        compute: impl FnOnce(&CancellationToken) -> Result<T, FactQueryError> + Send,
    ) -> Result<&T, FactQueryError>
    where
        T: Send + Sync + 'static,
    {
        self.get_or_compute_requested_with_cycle_key_and_priority(
            runtime,
            key,
            None,
            cancellation,
            || {
                runtime
                    .current_priority()
                    .map(|priority| priority.unwrap_or(QueryPriority::Normal))
            },
            compute,
        )
    }

    pub(crate) fn get_or_compute_requested_with_priority(
        &self,
        runtime: &FactRuntime,
        key: CompilationFactKey,
        cancellation: &CancellationToken,
        priority: QueryPriority,
        compute: impl FnOnce(&CancellationToken) -> Result<T, FactQueryError> + Send,
    ) -> Result<&T, FactQueryError>
    where
        T: Send + Sync + 'static,
    {
        self.get_or_compute_requested_with_cycle_key_and_priority(
            runtime,
            key,
            None,
            cancellation,
            || Ok(priority),
            compute,
        )
    }

    pub(crate) fn get_or_compute_with_cycle_key(
        &self,
        runtime: &FactRuntime,
        key: CompilationFactKey,
        cycle_key: CompilationFactKey,
        cancellation: &CancellationToken,
        compute: impl FnOnce() -> Result<T, FactQueryError> + Send,
    ) -> Result<&T, FactQueryError>
    where
        T: Send + Sync + 'static,
    {
        self.get_or_compute_requested_with_cycle_key_and_priority(
            runtime,
            key,
            Some(cycle_key),
            cancellation,
            || {
                runtime
                    .current_priority()
                    .map(|priority| priority.unwrap_or(QueryPriority::Normal))
            },
            |_| compute(),
        )
    }

    fn get_or_compute_requested_with_cycle_key_and_priority(
        &self,
        runtime: &FactRuntime,
        key: CompilationFactKey,
        cycle_key: Option<CompilationFactKey>,
        cancellation: &CancellationToken,
        priority: impl FnOnce() -> Result<QueryPriority, FactQueryError>,
        compute: impl FnOnce(&CancellationToken) -> Result<T, FactQueryError> + Send,
    ) -> Result<&T, FactQueryError>
    where
        T: Send + Sync + 'static,
    {
        let mut compute = Some(compute);
        let mut superseded = None;
        let requested = cycle_key.as_ref().unwrap_or(&key);

        let profile = runtime
            .profile()
            .map(|profile| (profile, crate::profile::profile_query_kind(&key)));

        let mut query_request = profile.map(|(profile, query)| profile.start_query_request(query));

        if let Some(publication) = self.published(&key) {
            runtime.check_request_cycle(requested)?;
            cancellation.check()?;
            runtime.record_completed_request(publication.fact)?;
            record_cache_outcome(&mut query_request, true);

            return Ok(&publication.value);
        }

        let priority = priority()?;

        runtime.check_request_cycle(requested)?;

        loop {
            cancellation.check()?;

            let state = self.storage.state.lock().unwrap_or_else(|_| {
                panic!(
                    "query runtime SynchronizationPoisoned contract failed: component={:?}, fact={:?}",
                    SynchronizationComponent::FactCell,
                    Some(&key)
                )
            });

            let may_start = |state: &FactCellState| match state {
                FactCellState::Vacant => true,
                FactCellState::Computing { task, .. } => superseded == Some(*task),
                FactCellState::Ready => false,
            };

            match &*state {
                FactCellState::Ready => {
                    record_cache_outcome(&mut query_request, true);

                    let publication = self.published(&key).expect("ready fact must have a published value");

                    runtime.record_completed_request(publication.fact)?;

                    return Ok(&publication.value);
                }
                FactCellState::Computing {
                    task,
                    key: computing_key,
                    cancellation: shared_cancellation,
                    priority: shared_priority,
                    ..
                } if superseded != Some(*task) => {
                    assert_eq!(computing_key.as_ref(), &key, "computing fact key mismatch");

                    let task = *task;
                    let shared_cancellation = shared_cancellation.clone();
                    let shared_priority = shared_priority.clone();

                    let current_task = runtime.current_task_context()?.map(|context| context.identity());

                    if current_task == Some(task) {
                        runtime.check_request_cycle(requested)?;

                        panic!("the current task evaluates {key:?}, so the request closes a cycle");
                    }

                    record_cache_outcome(&mut query_request, false);

                    drop(state);

                    runtime.promote_priority(&shared_priority, priority);

                    let waiting = match runtime.wait_for(&key, task)? {
                        FactWait::Registered(waiting) => waiting,
                        FactWait::Ended => continue,
                        // Computing the fact here ends the deadlock. A fact that needs itself then meets its own
                        // evaluation on this thread and reports the cycle.
                        FactWait::Deadlock => {
                            superseded = Some(task);

                            continue;
                        }
                    };

                    // Establish the wait edge first so fact cycles remain distinct from the
                    // cancellation interest graph that mirrors active demand.
                    let _interest = shared_cancellation.register(cancellation)?;

                    let storage = Arc::clone(&self.storage);
                    let _waker = CancellationWaker::register(Arc::new(move || storage.wake()));

                    #[cfg(test)]
                    self.observe(FactCellTestEvent::Waiting)?;

                    let wait_span = profile
                        .map(|(profile, _)| profile.start_query(bray_profile::ProfileOperation::DependencyWait, &key));

                    self.wait_for_evaluation(runtime, &key, task, cancellation)?;

                    if let Some(span) = wait_span {
                        span.finish(CompilationProfileOutcome::Completed);
                    }

                    drop(waiting);
                }
                FactCellState::Vacant | FactCellState::Computing { .. } => {
                    drop(state);

                    let shared_priority = QueryPriorityDemand::new(priority);

                    // A fact owner must already hold execution capacity. Claiming before
                    // admission can leave a running dependency waiting on its queued owner.
                    let evaluated = runtime.run_demand(&shared_priority, || {
                        cancellation.check()?;

                        let mut state = self
                            .storage
                            .state
                            .lock()
                            .expect("fact state must remain available during execution admission");

                        if !may_start(&state) {
                            return Ok(None);
                        }

                        record_cache_outcome(&mut query_request, false);

                        // The cell, the task and the dependency records share one key.
                        let cell_key = Arc::new(key.clone());
                        let context = runtime.task_with_cycle_key(Arc::clone(&cell_key), cycle_key.clone())?;
                        let task = context.identity();
                        let shared_cancellation = SharedCancellation::new();
                        let interest = shared_cancellation.register(cancellation)?;

                        // Who waits for a superseded evaluation waits for this one from now on.
                        self.storage.change(
                            &mut state,
                            FactCellState::Computing {
                                task,
                                key: Arc::clone(&cell_key),
                                cancellation: shared_cancellation.clone(),
                                priority: shared_priority.clone(),
                                awaited: false,
                            },
                        );

                        drop(state);

                        let mut publication = PublicationGuard::new(self, task, cell_key);
                        let evaluation = publication.evaluation.insert(runtime.begin(context, superseded)?);

                        #[cfg(test)]
                        self.observe(FactCellTestEvent::Computing)?;

                        let Some(compute) = compute.take() else {
                            panic!(
                                "query runtime AbandonedComputation contract failed: task={:?}, fact={:?}",
                                task, key
                            );
                        };

                        let span = profile.map(|(profile, _)| {
                            profile.start_query(bray_profile::ProfileOperation::QueryEvaluation, &key)
                        });

                        let value = evaluation.run(|| compute(shared_cancellation.token()));

                        if let Some(span) = span {
                            span.finish(profile_outcome(&value));
                        }

                        Ok(Some((value?, publication, interest, shared_cancellation)))
                    })?;

                    // The interest ends last, after the cell and this request have let go of the cancellation.
                    let Some((value, mut publication, _interest, shared_cancellation)) = evaluated else {
                        continue;
                    };

                    // Publication does not occupy execution capacity, so another query can progress.
                    #[cfg(test)]
                    self.observe(FactCellTestEvent::Computed)?;

                    shared_cancellation.token().check()?;

                    let commit = publication
                        .evaluation
                        .take()
                        .expect("computed fact must retain its evaluation until publication")
                        .prepare()?;

                    let published = self.publish(value, Arc::clone(&publication.key), commit);

                    if let Some((profile, query)) = profile {
                        profile.record_query_publication(query, std::mem::size_of::<T>());
                    }

                    publication.disarm();

                    cancellation.check()?;
                    runtime.record_completed_request(published.fact)?;

                    return Ok(&published.value);
                }
            }
        }
    }

    /// Waits until the evaluation of `key` by `task` has ended or the request is cancelled.
    fn wait_for_evaluation(
        &self,
        runtime: &FactRuntime,
        key: &CompilationFactKey,
        task: FactTaskIdentity,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let mut state = self.storage.state.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}, fact={:?}, task={:?}",
                SynchronizationComponent::FactCell,
                Some(key),
                Some(task)
            )
        });

        let waits = |state: &FactCellState| {
            matches!(
                state,
                FactCellState::Computing {
                    task: current_task,
                    key: current_key,
                    ..
                } if *current_task == task && current_key.as_ref() == key
            ) && !cancellation.is_cancelled()
        };

        if !waits(&state) {
            return Ok(());
        }

        // A waiting task holds no slot, so the owner and its helpers can always
        // run. The wait keeps its interest until the evaluation ends or the
        // request is cancelled. The waker notifies under the cell lock, so a
        // cancellation after the check still ends the wait. The cell lock is
        // released before the slot is taken back.
        runtime.wait_without_slot(|| {
            while waits(&state) {
                if let FactCellState::Computing { awaited, .. } = &mut *state {
                    *awaited = true;
                }

                state = self.storage.changed.wait(state).unwrap_or_else(|_| {
                    panic!(
                        "query runtime SynchronizationPoisoned contract failed: component={:?}, fact={:?}, task={:?}",
                        SynchronizationComponent::FactCell,
                        Some(key),
                        Some(task)
                    )
                });
            }

            drop(state);
        })
    }

    /// Publishes a value. When two threads computed the fact, the first one publishes, and both use its value.
    fn publish(&self, value: T, key: Arc<CompilationFactKey>, commit: EvaluationCommit<'_>) -> &FactCellPublication<T> {
        // Publication failures leave the cell lock boundary and therefore own exact keys.
        let mut state = self.storage.state.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}, fact={:?}",
                SynchronizationComponent::FactCell,
                Some(key.as_ref()),
            )
        });

        if self.storage.publication.get().is_none() {
            let publication = FactCellPublication { key, fact: commit.commit(), value };

            assert!(
                self.storage.publication.set(publication).is_ok(),
                "only the holder of the cell lock publishes"
            );

            // Release publication exposes the immutable key, value, and dependency record together.
            self.storage.published.store(true, Ordering::Release);

            self.storage.change(&mut state, FactCellState::Ready);
        }

        self.storage.publication.get().expect("the fact is published")
    }

    #[cfg(test)]
    pub(crate) fn set_test_observer(&self, observer: FactCellTestObserver) -> Result<(), FactQueryError> {
        let mut current = self.storage.observer.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}",
                SynchronizationComponent::FactCell
            )
        });

        *current = Some(observer);

        Ok(())
    }

    #[cfg(test)]
    fn observe(&self, event: FactCellTestEvent) -> Result<(), FactQueryError> {
        let observer = self
            .storage
            .observer
            .lock()
            .unwrap_or_else(|_| {
                panic!(
                    "query runtime SynchronizationPoisoned contract failed: component={:?}",
                    SynchronizationComponent::FactCell
                )
            })
            .clone();

        if let Some(observer) = observer {
            observer.observe(event);
        }

        Ok(())
    }

    fn abandon(&self, task: FactTaskIdentity, key: &CompilationFactKey) {
        // Preserve an existing unwind if publication cleanup also encounters poisoned state.
        let Ok(mut state) = self.storage.state.lock() else {
            assert!(std::thread::panicking(), "query guard state must remain unpoisoned");

            return;
        };

        if !matches!(
            &*state,
            FactCellState::Computing {
                task: active_task,
                key: active_key,
                ..
            } if *active_task == task && active_key.as_ref() == key
        ) {
            return;
        }

        let next = if self.storage.publication.get().is_some() {
            // Recovery must retain the initialized value's cache identity after the guard drops.
            FactCellState::Ready
        } else {
            FactCellState::Vacant
        };

        self.storage.change(&mut state, next);

        #[cfg(test)]
        self.observe(FactCellTestEvent::Abandoned(task))
            .expect("abandoned fact observation must remain available");
    }
}

fn record_cache_outcome(request: &mut Option<crate::profile::ProfileQueryRequest<'_>>, is_hit: bool) {
    let Some(request) = request.take() else {
        return;
    };

    if is_hit {
        request.finish_hit();
    } else {
        request.finish_miss();
    }
}

fn profile_outcome<T>(result: &Result<T, FactQueryError>) -> CompilationProfileOutcome {
    match result {
        Ok(_) => CompilationProfileOutcome::Completed,
        Err(FactQueryError::Cancelled) => CompilationProfileOutcome::Cancelled,
        // rust-style: allow(discarded-failure-cause, reason = "the query returns this failure to its caller, and the profile records only that the query failed")
        Err(_) => CompilationProfileOutcome::Failed,
    }
}

impl<T> Clone for FactCell<T> {
    fn clone(&self) -> Self {
        Self { storage: Arc::clone(&self.storage) }
    }
}

impl<T> Default for FactCell<T> {
    fn default() -> Self {
        Self::new()
    }
}

struct PublicationGuard<'a, T> {
    evaluation: Option<EvaluationGuard<'a>>,
    cell: &'a FactCell<T>,
    task: FactTaskIdentity,
    key: Arc<CompilationFactKey>,
    active: bool,
}

impl<'a, T> PublicationGuard<'a, T> {
    fn new(cell: &'a FactCell<T>, task: FactTaskIdentity, key: Arc<CompilationFactKey>) -> Self {
        Self { evaluation: None, cell, task, key, active: true }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl<T> Drop for PublicationGuard<'_, T> {
    fn drop(&mut self) {
        // The cell cannot become available while its abandoned runtime owner is still registered.
        drop(self.evaluation.take());

        if self.active {
            self.cell.abandon(self.task, self.key.as_ref());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };
    use std::time::Duration;

    use bray_diagnostics::{Diagnostic, DiagnosticBag, DiagnosticKind, DiagnosticResult, SeverityKind};

    use super::{FactCell, FactCellPublication, FactCellState, FactCellTestEvent, FactCellTestObserver};
    use crate::fact::runtime::FactWait;
    use crate::fact::task::FactTaskContext;
    use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, FactRuntime, FactTaskIdentity};
    use crate::test_support::{FactTestGate, profile_context};
    use crate::{CompilationProfileConfiguration, CompilationProfileMode, WorkerBudget};

    #[test]
    fn concurrent_requests_compute_one_value() {
        let runtime = profiled_runtime(WorkerBudget::default().get());

        let cancellation = CancellationToken::new();

        let cell = FactCell::new();
        let computations = AtomicUsize::new(0);
        let gate = FactTestGate::holding(FactCellTestEvent::Computing);
        let observer = gate.observer();
        let waiting_threads = Mutex::new(std::collections::HashSet::new());

        assert_eq!(
            cell.set_test_observer(FactCellTestObserver::new(move |event| {
                // Polling can report one waiter repeatedly before other requests arrive.
                if event == FactCellTestEvent::Waiting
                    && !waiting_threads
                        .lock()
                        .unwrap_or_else(|_| panic!("waiting-thread observations must remain available"))
                        .insert(std::thread::current().id())
                {
                    return;
                }

                observer.observe(event);
            })),
            Ok(())
        );

        std::thread::scope(|scope| {
            let owner = scope.spawn(|| {
                cell.get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &cancellation, || {
                    computations.fetch_add(1, Ordering::SeqCst);

                    Ok(42_u32)
                })
                .copied()
            });

            gate.wait_until_observed(FactCellTestEvent::Computing, 1);

            let handles = (0..7)
                .map(|_| {
                    scope.spawn(|| {
                        cell.get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &cancellation, || {
                            computations.fetch_add(1, Ordering::SeqCst);

                            Ok(42_u32)
                        })
                        .copied()
                    })
                })
                .collect::<Vec<_>>();

            gate.wait_until_observed(FactCellTestEvent::Waiting, 7);
            gate.release();

            for handle in std::iter::once(owner).chain(handles) {
                let result = join(handle);

                assert_eq!(result, Ok(42));
            }
        });

        assert_eq!(computations.load(Ordering::SeqCst), 1);

        let report = runtime
            .profile_report()
            .unwrap_or_else(|| panic!("profiled fact runtime must report"));

        let query = report
            .queries
            .iter()
            .find(|query| {
                report
                    .query_descriptor(query.id)
                    .is_some_and(|descriptor| descriptor.name == "syntax_tree")
            })
            .unwrap_or_else(|| panic!("syntax-tree query statistics must be present"));

        assert_eq!(query.requests, 8);
        assert_eq!(query.cache_hits, 0);
        assert_eq!(query.cache_misses, 8);
        assert_eq!(query.evaluations, 1);
    }

    #[test]
    fn computing_facts_already_own_execution_capacity() {
        let runtime = Arc::new(runtime(1));
        let observed_runtime = Arc::clone(&runtime);
        let cell = FactCell::new();

        cell.set_test_observer(FactCellTestObserver::new(move |event| {
            if event == FactCellTestEvent::Computing {
                assert_eq!(
                    observed_runtime.current_priority(),
                    Ok(Some(crate::QueryPriority::Normal)),
                    "a dependency must never wait for an owner queued outside execution capacity"
                );
            }
        }))
        .expect("fact observer");

        assert_eq!(
            cell.get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &CancellationToken::new(), || Ok(
                42_u32
            ),),
            Ok(&42)
        );
    }

    #[test]
    fn running_dependency_and_external_request_share_one_worker() {
        let runtime = runtime(1);
        let cancellation = CancellationToken::new();
        let parent = FactCell::new();
        let dependency = FactCell::new();

        let (running, started) = mpsc::sync_channel(1);

        let (requested, request) = mpsc::sync_channel(1);

        std::thread::scope(|scope| {
            let runtime = &runtime;
            let cancellation = &cancellation;
            let dependency = &dependency;
            let parent = &parent;

            let parent_request = scope.spawn(move || {
                parent
                    .get_or_compute(runtime, CompilationFactKey::DeclarationTable, cancellation, move || {
                        running.send(()).expect("running query notification");
                        request.recv().expect("external dependency request");

                        dependency
                            .get_or_compute(runtime, CompilationFactKey::SyntaxTree, cancellation, || Ok(42_u32))
                            .copied()
                    })
                    .copied()
            });

            started.recv().expect("parent holds the only worker");

            let value = dependency.get_or_compute_requested_with_cycle_key_and_priority(
                runtime,
                CompilationFactKey::SyntaxTree,
                None,
                cancellation,
                || {
                    requested.send(()).expect("external request notification");

                    Ok(crate::QueryPriority::Normal)
                },
                |_| Ok(42_u32),
            );

            assert_eq!(value, Ok(&42));
            assert_eq!(join(parent_request), Ok(42));
        });
    }

    #[test]
    fn abandoned_computations_release_runtime_ownership_before_the_cell() {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        use std::sync::atomic::AtomicBool;

        for unwind in [false, true] {
            let runtime = Arc::new(runtime(1));
            let cancellation = CancellationToken::new();
            let cell = FactCell::new();
            let released = Arc::new(AtomicBool::new(false));
            let observed_runtime = Arc::clone(&runtime);
            let observed_release = Arc::clone(&released);
            let observed_cancellation = cancellation.clone();

            cell.set_test_observer(FactCellTestObserver::new(move |event| match event {
                FactCellTestEvent::Computed => {
                    assert!(!unwind, "interrupt the completed evaluation before publication");

                    observed_cancellation.cancel();
                }
                FactCellTestEvent::Abandoned(task) => {
                    observed_release.store(
                        observed_runtime
                            .wait_for(&CompilationFactKey::SyntaxTree, task)
                            .is_ok_and(|wait| matches!(wait, FactWait::Ended)),
                        Ordering::SeqCst,
                    );
                }
                FactCellTestEvent::Computing | FactCellTestEvent::Waiting => {}
            }))
            .expect("fact observer");

            let result = catch_unwind(AssertUnwindSafe(|| {
                cell.get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &cancellation, || Ok(42_u32))
            }));

            if unwind {
                assert!(result.is_err());
            } else {
                assert!(matches!(result, Ok(Err(FactQueryError::Cancelled))));
            }

            assert!(released.load(Ordering::SeqCst));
            assert!(cell.is_vacant());

            cell.set_test_observer(FactCellTestObserver::new(|_| {}))
                .expect("retry observer");

            assert_eq!(
                cell.get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &CancellationToken::new(), || Ok(
                    7_u32
                ),),
                Ok(&7)
            );
        }
    }

    #[test]
    fn published_values_do_not_lock_fact_state() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cell = FactCell::new();
        let key = CompilationFactKey::SyntaxTree;

        assert_eq!(
            cell.get_or_compute(&runtime, key.clone(), &cancellation, || Ok(42_u32)),
            Ok(&42)
        );

        let state = cell
            .storage
            .state
            .lock()
            .unwrap_or_else(|_| panic!("fact state must remain available"));

        let (sender, receiver) = mpsc::sync_channel(1);

        std::thread::scope(|scope| {
            scope.spawn(|| {
                let result = cell.get_or_compute(&runtime, key, &cancellation, || Ok(99_u32)).copied();

                let _ = sender.send(result);
            });

            let result = receiver.recv_timeout(Duration::from_secs(30));

            drop(state);

            assert_eq!(result, Ok(Ok(42)));
        });
    }

    #[test]
    fn published_values_record_profile_hits_without_new_evaluations() {
        let runtime = profiled_runtime(1);
        let cancellation = CancellationToken::new();
        let cell = FactCell::new();
        let key = CompilationFactKey::SyntaxTree;

        let first = cell.get_or_compute(&runtime, key.clone(), &cancellation, || Ok(7_u32));
        let second = cell.get_or_compute(&runtime, key, &cancellation, || Ok(9_u32));

        assert_eq!(first, Ok(&7));
        assert_eq!(second, Ok(&7));

        let report = runtime
            .profile_report()
            .unwrap_or_else(|| panic!("profiled fact runtime must report"));

        let query = report
            .queries
            .iter()
            .find(|query| {
                report
                    .query_descriptor(query.id)
                    .is_some_and(|descriptor| descriptor.name == "syntax_tree")
            })
            .unwrap_or_else(|| panic!("syntax-tree query statistics must be present"));

        assert_eq!(query.requests, 2);
        assert_eq!(query.cache_hits, 1);
        assert_eq!(query.cache_misses, 1);
        assert_eq!(query.evaluations, 1);
    }

    #[test]
    fn published_values_remain_complete_under_repeated_parallel_reads() {
        let runtime = runtime(8);
        let cancellation = CancellationToken::new();
        let cell = FactCell::new();
        let key = CompilationFactKey::SyntaxTree;
        let computations = AtomicUsize::new(0);
        let expected = (0_u64..128).collect::<Vec<_>>();

        let published = cell.get_or_compute(&runtime, key.clone(), &cancellation, || {
            computations.fetch_add(1, Ordering::SeqCst);

            Ok(expected.clone())
        });

        assert_eq!(published, Ok(&expected));

        std::thread::scope(|scope| {
            for _ in 0..16 {
                scope.spawn(|| {
                    for _ in 0..512 {
                        let value = cell
                            .get_or_compute(&runtime, key.clone(), &cancellation, || {
                                computations.fetch_add(1, Ordering::SeqCst);

                                Ok(Vec::new())
                            })
                            .unwrap_or_else(|error| panic!("published value must remain readable: {error:?}"));

                        assert_eq!(value, &expected);
                    }
                });
            }
        });

        assert_eq!(computations.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn published_values_preserve_cycle_checks() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let parent = FactCell::new();
        let child = FactCell::new();
        let parent_key = CompilationFactKey::DeclarationTable;
        let child_key = CompilationFactKey::SyntaxTree;

        assert_eq!(
            child.get_or_compute(&runtime, child_key.clone(), &cancellation, || Ok(1_u32)),
            Ok(&1)
        );

        let cycle =
            parent.get_or_compute_with_cycle_key(&runtime, parent_key, child_key.clone(), &cancellation, || {
                child
                    .get_or_compute(&runtime, child_key.clone(), &cancellation, || Ok(2_u32))
                    .copied()
            });

        let Err(FactQueryError::Cycle(cycle)) = cycle else {
            panic!("published recursive dependency must report a cycle");
        };

        assert_eq!(cycle.facts(), &[child_key.clone(), child_key.clone()]);
    }

    #[test]
    fn published_values_preserve_cancellation_checks() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cell = FactCell::new();
        let key = CompilationFactKey::SyntaxTree;

        assert_eq!(cell.get_or_compute(&runtime, key.clone(), &cancellation, || Ok(1_u32)), Ok(&1));

        let cancelled = CancellationToken::new();

        cancelled.cancel();

        assert_eq!(
            cell.get_or_compute(&runtime, key, &cancelled, || Ok(2_u32)),
            Err(FactQueryError::Cancelled)
        );
    }

    #[test]
    fn request_priority_does_not_change_fact_identity_or_value() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cell = FactCell::new();
        let computations = AtomicUsize::new(0);

        let first = cell.get_or_compute_with_priority(
            &runtime,
            CompilationFactKey::SyntaxTree,
            &cancellation,
            crate::QueryPriority::Background,
            || {
                computations.fetch_add(1, Ordering::SeqCst);

                Ok(7_u32)
            },
        );

        let second = cell.get_or_compute_with_priority(
            &runtime,
            CompilationFactKey::SyntaxTree,
            &cancellation,
            crate::QueryPriority::Interactive,
            || {
                computations.fetch_add(1, Ordering::SeqCst);

                Ok(9_u32)
            },
        );

        assert_eq!(first, Ok(&7));
        assert_eq!(second, Ok(&7));
        assert_eq!(computations.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn independent_queries_compute_concurrently() {
        let runtime = runtime(2);
        let cancellation = CancellationToken::new();

        let first = FactCell::new();
        let second = FactCell::new();

        let barrier = Barrier::new(2);

        let results = std::thread::scope(|scope| {
            let first_handle = scope.spawn(|| {
                first
                    .get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &cancellation, || {
                        barrier.wait();

                        Ok(1_u32)
                    })
                    .copied()
            });

            let second_handle = scope.spawn(|| {
                second
                    .get_or_compute(&runtime, CompilationFactKey::DeclarationTable, &cancellation, || {
                        barrier.wait();

                        Ok(2_u32)
                    })
                    .copied()
            });

            [join(first_handle), join(second_handle)]
        });

        assert_eq!(results, [Ok(1), Ok(2)]);
    }

    #[test]
    fn distinct_cache_keys_with_one_cycle_identity_compute_concurrently() {
        let runtime = runtime(2);
        let cancellation = CancellationToken::new();

        let first = FactCell::new();
        let second = FactCell::new();
        let barrier = Barrier::new(2);
        let cycle_key = CompilationFactKey::CheckDiagnostics;

        let results = std::thread::scope(|scope| {
            let first_handle = scope.spawn(|| {
                first
                    .get_or_compute_with_cycle_key(
                        &runtime,
                        CompilationFactKey::SyntaxTree,
                        cycle_key.clone(),
                        &cancellation,
                        || {
                            barrier.wait();

                            Ok(1_u32)
                        },
                    )
                    .copied()
            });

            let second_handle = scope.spawn(|| {
                second
                    .get_or_compute_with_cycle_key(
                        &runtime,
                        CompilationFactKey::DeclarationTable,
                        cycle_key.clone(),
                        &cancellation,
                        || {
                            barrier.wait();

                            Ok(2_u32)
                        },
                    )
                    .copied()
            });

            [join(first_handle), join(second_handle)]
        });

        assert_eq!(results, [Ok(1), Ok(2)]);
    }

    #[test]
    fn same_task_cycles_are_reported_before_waiting() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cell = FactCell::new();

        let key = CompilationFactKey::SyntaxTree;

        let result = cell.get_or_compute(&runtime, key.clone(), &cancellation, || {
            cell.get_or_compute(&runtime, key.clone(), &cancellation, || Ok(2_u32)).copied()
        });

        let error = match result {
            Ok(_) => panic!("recursive fact request should report a cycle"),
            Err(error) => error,
        };

        let FactQueryError::Cycle(cycle) = error else {
            panic!("recursive fact request should report a cycle");
        };

        assert_eq!(cycle.facts(), &[key.clone(), key]);
        assert!(cell.get().is_none());
    }

    #[test]
    fn a_fact_that_recovers_from_a_cycle_depends_on_the_fact_that_closes_it() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        let (outer, inner) = (FactCell::new(), FactCell::new());

        let (outer_key, inner_key) = (CompilationFactKey::SyntaxTree, CompilationFactKey::DeclarationTable);

        let result = outer.get_or_compute(&runtime, outer_key.clone(), &cancellation, || {
            inner
                .get_or_compute(&runtime, inner_key.clone(), &cancellation, || {
                    Ok(outer
                        .get_or_compute(&runtime, outer_key.clone(), &cancellation, || Ok(1_u32))
                        .is_err())
                })
                .map(|_| 2_u32)
        });

        assert!(matches!(result, Ok(2)));
        assert_eq!(runtime.dependencies(&inner_key), Ok(Some([outer_key].into())));
    }

    #[test]
    fn a_fact_that_recovers_from_a_failed_evaluation_depends_on_what_that_read() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        let (outer, failed, read) = (FactCell::new(), FactCell::<u32>::new(), FactCell::new());

        let (outer_key, read_key) = (CompilationFactKey::SyntaxTree, CompilationFactKey::CheckDiagnostics);

        let result = outer.get_or_compute(&runtime, outer_key.clone(), &cancellation, || {
            let result = failed.get_or_compute(&runtime, CompilationFactKey::DeclarationTable, &cancellation, || {
                read.get_or_compute(&runtime, read_key.clone(), &cancellation, || Ok(1_u32))?;

                Err(FactQueryError::Cancelled)
            });

            Ok(result.is_err())
        });

        assert!(matches!(result, Ok(true)));
        assert_eq!(runtime.dependencies(&outer_key), Ok(Some([read_key].into())));
    }

    #[test]
    fn distinct_cache_keys_report_their_shared_cycle_identity() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let first = FactCell::new();
        let second = FactCell::new();

        let cycle_key = CompilationFactKey::CheckDiagnostics;

        let result = first.get_or_compute_with_cycle_key(
            &runtime,
            CompilationFactKey::SyntaxTree,
            cycle_key.clone(),
            &cancellation,
            || {
                second
                    .get_or_compute_with_cycle_key(
                        &runtime,
                        CompilationFactKey::DeclarationTable,
                        cycle_key.clone(),
                        &cancellation,
                        || Ok(2_u32),
                    )
                    .copied()
            },
        );

        let Err(FactQueryError::Cycle(cycle)) = result else {
            panic!("shared semantic identity should report a cycle");
        };

        assert_eq!(cycle.facts(), &[cycle_key.clone(), cycle_key]);
        assert!(first.get().is_none());
        assert!(second.get().is_none());
    }

    #[test]
    fn cache_cells_reject_reuse_for_another_semantic_key() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cell = FactCell::new();

        let first = cell.get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &cancellation, || Ok(1_u32));

        let mismatched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cell.get_or_compute(&runtime, CompilationFactKey::DeclarationTable, &cancellation, || Ok(2_u32))
        }));

        assert_eq!(first, Ok(&1));
        assert!(mismatched.is_err());

        assert_eq!(cell.get(), Some(&1));
    }

    #[test]
    fn successful_facts_record_sorted_unique_direct_dependencies() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        let parent = FactCell::new();
        let syntax = FactCell::new();
        let declarations = FactCell::new();

        let parent_key = CompilationFactKey::CheckDiagnostics;
        let syntax_key = CompilationFactKey::SyntaxTree;
        let declaration_key = CompilationFactKey::DeclarationTable;

        let primed = syntax.get_or_compute(&runtime, syntax_key.clone(), &cancellation, || Ok(1_u32));

        assert_eq!(primed, Ok(&1));

        let result = parent.get_or_compute(&runtime, parent_key.clone(), &cancellation, || {
            syntax.get_or_compute(&runtime, syntax_key.clone(), &cancellation, || Ok(2_u32))?;

            declarations.get_or_compute(&runtime, declaration_key.clone(), &cancellation, || Ok(3_u32))?;

            syntax.get_or_compute(&runtime, syntax_key.clone(), &cancellation, || Ok(4_u32))?;

            Ok(5_u32)
        });

        assert_eq!(result, Ok(&5));

        assert_eq!(
            runtime.dependencies(&parent_key),
            Ok(Some(vec![declaration_key, syntax_key].into_boxed_slice()))
        );
    }

    #[test]
    fn propagated_task_context_records_worker_dependencies() {
        let runtime = runtime(2);
        let cancellation = CancellationToken::new();

        let parent = FactCell::new();
        let child = FactCell::new();

        let parent_key = CompilationFactKey::CheckDiagnostics;
        let child_key = CompilationFactKey::DeclarationTable;

        let result = parent.get_or_compute(&runtime, parent_key.clone(), &cancellation, || {
            let context = runtime
                .current_task_context()?
                .unwrap_or_else(|| panic!("fact evaluation must install a task context"));

            let child_value = std::thread::scope(|scope| {
                join(scope.spawn(|| {
                    context.run(|| {
                        child
                            .get_or_compute(&runtime, child_key.clone(), &cancellation, || Ok(2_u32))
                            .copied()
                    })
                }))
            })?;

            Ok(child_value + 1)
        });

        assert_eq!(result, Ok(&3));

        assert_eq!(runtime.dependencies(&parent_key), Ok(Some(vec![child_key].into_boxed_slice())));
    }

    #[test]
    fn propagated_task_context_reports_worker_cycles_without_waiting() {
        let runtime = runtime(2);
        let cancellation = CancellationToken::new();

        let parent = FactCell::new();
        let parent_key = CompilationFactKey::CheckDiagnostics;

        let result = parent.get_or_compute(&runtime, parent_key.clone(), &cancellation, || {
            let context = runtime
                .current_task_context()?
                .unwrap_or_else(|| panic!("fact evaluation must install a task context"));

            std::thread::scope(|scope| {
                join(scope.spawn(|| {
                    context.run(|| {
                        parent
                            .get_or_compute(&runtime, parent_key.clone(), &cancellation, || Ok(2_u32))
                            .copied()
                    })
                }))
            })
        });

        let Err(FactQueryError::Cycle(cycle)) = result else {
            panic!("propagated task cycle should be reported");
        };

        assert_eq!(cycle.facts(), &[parent_key.clone(), parent_key]);
    }

    #[test]
    fn propagated_task_context_resolves_indirect_worker_waits() {
        let runtime = runtime(3);
        let cancellation = CancellationToken::new();

        let parent = FactCell::new();
        let child = FactCell::new();

        let parent_key = CompilationFactKey::CheckDiagnostics;
        let child_key = CompilationFactKey::DeclarationTable;

        let start_child_dependency = Barrier::new(2);

        let (parent_waiting_sender, parent_waiting_receiver) = mpsc::sync_channel(1);

        let parent_waiting_receiver = Mutex::new(parent_waiting_receiver);

        let observer = FactCellTestObserver::new(move |event| {
            if event == FactCellTestEvent::Waiting {
                let _ = parent_waiting_sender.try_send(());
            }
        });

        assert_eq!(parent.set_test_observer(observer), Ok(()));

        let (parent_result, child_result) = std::thread::scope(|scope| {
            let child_handle = scope.spawn(|| {
                child
                    .get_or_compute(&runtime, child_key.clone(), &cancellation, || {
                        start_child_dependency.wait();

                        parent.get_or_compute(&runtime, parent_key.clone(), &cancellation, || Ok(3_u32))?;

                        Ok(4_u32)
                    })
                    .copied()
            });

            let parent_result = parent.get_or_compute(&runtime, parent_key.clone(), &cancellation, || {
                let context = runtime
                    .current_task_context()?
                    .unwrap_or_else(|| panic!("fact evaluation must install a task context"));

                start_child_dependency.wait();

                let parent_waiting = parent_waiting_receiver
                    .lock()
                    .expect("test parent waiting channel must remain unpoisoned")
                    .recv_timeout(Duration::from_secs(30));

                if parent_waiting.is_err() {
                    cancellation.cancel();

                    return Err(FactQueryError::SymbolCapacity { index: 0 });
                }

                let (result_sender, result_receiver) = mpsc::sync_channel(1);

                let worker_result = std::thread::scope(|worker_scope| {
                    worker_scope.spawn(|| {
                        let result = context.run(|| {
                            child
                                .get_or_compute(&runtime, child_key.clone(), &cancellation, || Ok(5_u32))
                                .copied()
                        });

                        let _ = result_sender.send(result);
                    });

                    match result_receiver.recv_timeout(Duration::from_secs(30)) {
                        Ok(result) => result,
                        Err(_) => {
                            cancellation.cancel();

                            Err(FactQueryError::SymbolCapacity { index: 0 })
                        }
                    }
                })?;

                Ok(worker_result + 1)
            });

            let child_result = join(child_handle);

            (parent_result, child_result)
        });

        // The worker computes what it can't wait for, and its value is the first one.
        assert_eq!(parent_result, Ok(&6));
        assert_eq!(child_result, Ok(5));
    }

    #[test]
    fn nested_evaluations_on_two_threads_that_wait_for_each_other_do_not_hang() {
        let runtime = runtime(2);
        let cancellation = CancellationToken::new();

        let [first, first_inner, second, second_inner] = std::array::from_fn(|_| FactCell::new());

        let started = Barrier::new(2);

        // Each side evaluates its outer fact, and an inner fact in it needs the outer fact of the other side.
        let evaluate = |side: usize| {
            let (outer, inner, other) = match side {
                0 => (&first, &first_inner, &second),
                _ => (&second, &second_inner, &first),
            };

            let keys = [
                CompilationFactKey::SyntaxTree,
                CompilationFactKey::DeclarationTable,
            ];

            let inner_keys = [
                CompilationFactKey::CheckDiagnostics,
                CompilationFactKey::SemanticDiagnostics,
            ];

            outer
                .get_or_compute(&runtime, keys[side].clone(), &cancellation, || {
                    started.wait();

                    inner
                        .get_or_compute(&runtime, inner_keys[side].clone(), &cancellation, || {
                            other
                                .get_or_compute(&runtime, keys[1 - side].clone(), &cancellation, || Ok(1_u32))
                                .copied()
                        })
                        .copied()
                })
                .copied()
        };

        let results = std::thread::scope(|scope| {
            let [first, second] = [0, 1].map(|side| scope.spawn(move || evaluate(side)));

            [join(first), join(second)]
        });

        assert_eq!(results, [Ok(1), Ok(1)]);
    }

    #[test]
    fn duplicate_propagated_waits_preserve_the_edge_until_the_last_guard_drops() {
        let runtime = FactRuntime::default();

        let parent_key = CompilationFactKey::CheckDiagnostics;
        let child_key = CompilationFactKey::DeclarationTable;

        let parent_context = task_context(&runtime, parent_key.clone());
        let parent_identity = parent_context.identity();

        let parent_evaluation = match runtime.begin(parent_context.clone(), None) {
            Ok(evaluation) => evaluation,
            Err(error) => panic!("parent evaluation should begin: {error:?}"),
        };

        let child_context = task_context(&runtime, child_key.clone());
        let child_identity = child_context.identity();

        let child_evaluation = match runtime.begin(child_context.clone(), None) {
            Ok(evaluation) => evaluation,
            Err(error) => panic!("child evaluation should begin: {error:?}"),
        };

        let (registered_sender, registered_receiver) = mpsc::sync_channel(1);

        let (release_sender, release_receiver) = mpsc::sync_channel(1);

        let is_deadlock = std::thread::scope(|scope| {
            let first_runtime = &runtime;
            let first_context = parent_context.clone();
            let first_child_key = child_key.clone();

            let first = scope.spawn(move || {
                first_context.run(|| {
                    let FactWait::Registered(waiting) = first_runtime.wait_for(&first_child_key, child_identity)?
                    else {
                        return Err(FactQueryError::SymbolCapacity { index: 0 });
                    };

                    if registered_sender.send(()).is_err() {
                        return Err(FactQueryError::SymbolCapacity { index: 0 });
                    }

                    if release_receiver.recv().is_err() {
                        return Err(FactQueryError::SymbolCapacity { index: 0 });
                    }

                    drop(waiting);

                    Ok(())
                })
            });

            if registered_receiver.recv().is_err() {
                panic!("first propagated wait should be registered");
            }

            let second_runtime = &runtime;
            let second_context = parent_context.clone();
            let second_child_key = child_key.clone();

            let second = scope.spawn(move || {
                second_context.run(|| {
                    let FactWait::Registered(waiting) = second_runtime.wait_for(&second_child_key, child_identity)?
                    else {
                        return Err(FactQueryError::SymbolCapacity { index: 0 });
                    };

                    drop(waiting);

                    Ok(())
                })
            });

            assert_eq!(join(second), Ok(()));

            let is_deadlock =
                child_context.run(|| Ok(matches!(runtime.wait_for(&parent_key, parent_identity)?, FactWait::Deadlock)));

            if release_sender.send(()).is_err() {
                panic!("first propagated wait should be released");
            }

            assert_eq!(join(first), Ok(()));

            is_deadlock
        });

        assert_eq!(is_deadlock, Ok(true));

        drop(parent_evaluation);
        drop(child_evaluation);
    }

    #[test]
    fn stale_owner_observations_retry_after_evaluation_handoff() {
        let runtime = FactRuntime::default();
        let key = CompilationFactKey::DeclarationTable;

        let first_context = task_context(&runtime, key.clone());
        let observed_owner = first_context.identity();

        let first = match runtime.begin(first_context, None) {
            Ok(evaluation) => evaluation,
            Err(error) => panic!("first evaluation should begin: {error:?}"),
        };

        drop(first);

        let second_context = task_context(&runtime, key.clone());

        let second = match runtime.begin(second_context, None) {
            Ok(evaluation) => evaluation,
            Err(error) => panic!("second evaluation should begin: {error:?}"),
        };

        assert!(
            runtime
                .wait_for(&key, observed_owner)
                .is_ok_and(|wait| matches!(wait, FactWait::Ended))
        );

        drop(second);
    }

    #[test]
    fn abandoned_fact_dependencies_are_discarded_before_retry() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        let parent = FactCell::new();
        let abandoned_dependency = FactCell::new();
        let committed_dependency = FactCell::new();

        let parent_key = CompilationFactKey::CheckDiagnostics;
        let abandoned_key = CompilationFactKey::SyntaxTree;
        let committed_key = CompilationFactKey::DeclarationTable;

        let abandoned = parent.get_or_compute(&runtime, parent_key.clone(), &cancellation, || {
            abandoned_dependency.get_or_compute(&runtime, abandoned_key, &cancellation, || Ok(1_u32))?;

            Err(FactQueryError::SymbolCapacity { index: 0 })
        });

        assert_eq!(abandoned, Err(FactQueryError::SymbolCapacity { index: 0 }));

        let retried = parent.get_or_compute(&runtime, parent_key.clone(), &cancellation, || {
            committed_dependency.get_or_compute(&runtime, committed_key.clone(), &cancellation, || Ok(2_u32))?;

            Ok(3_u32)
        });

        assert_eq!(retried, Ok(&3));

        assert_eq!(
            runtime.dependencies(&parent_key),
            Ok(Some(vec![committed_key].into_boxed_slice()))
        );
    }

    #[test]
    fn recovered_failed_requests_are_not_recorded_as_dependencies() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        let parent = FactCell::new();
        let dependency = FactCell::<u32>::new();

        let parent_key = CompilationFactKey::CheckDiagnostics;
        let dependency_key = CompilationFactKey::DeclarationTable;

        let result = parent.get_or_compute(&runtime, parent_key.clone(), &cancellation, || {
            assert_eq!(
                dependency.get_or_compute(&runtime, dependency_key, &cancellation, || Err(
                    FactQueryError::SymbolCapacity { index: 0 }
                ),),
                Err(FactQueryError::SymbolCapacity { index: 0 })
            );

            Ok(3_u32)
        });

        assert_eq!(result, Ok(&3));

        assert_eq!(
            runtime.dependencies(&parent_key),
            Ok(Some(Vec::<CompilationFactKey>::new().into_boxed_slice()))
        );
    }

    #[test]
    fn the_first_publication_of_a_fact_wins() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();

        let parent = Arc::new(FactCell::new());
        let child = FactCell::new();

        let parent_key = CompilationFactKey::CheckDiagnostics;
        let child_key = CompilationFactKey::DeclarationTable;

        let weak_parent = Arc::downgrade(&parent);
        let published_key = Arc::new(parent_key.clone());
        let published_child = child.clone();

        // Another thread that computed the fact publishes it first.
        let observer = FactCellTestObserver::new(move |event| {
            if event != FactCellTestEvent::Computed {
                return;
            }

            let parent = weak_parent.upgrade().expect("the fact is being computed");
            let mut state = parent.storage.state.lock().expect("fact state must remain available");

            let publication = FactCellPublication {
                key: Arc::clone(&published_key),
                fact: published_child.storage.publication.get().expect("the child is published").fact,
                value: 3_u32,
            };

            assert!(parent.storage.publication.set(publication).is_ok());

            *state = FactCellState::Ready;
        });

        assert_eq!(parent.set_test_observer(observer), Ok(()));

        let result = parent.get_or_compute(&runtime, parent_key.clone(), &cancellation, || {
            child.get_or_compute(&runtime, child_key, &cancellation, || Ok(1_u32))?;

            Ok(2_u32)
        });

        assert_eq!(result, Ok(&3));

        // The record belongs to the publication that won.
        assert_eq!(runtime.dependencies(&parent_key), Ok(None));
    }

    #[test]
    fn cross_thread_cycles_do_not_deadlock() {
        let runtime = runtime(2);
        let cancellation = CancellationToken::new();
        let cells = [FactCell::new(), FactCell::new()];

        let keys = [
            CompilationFactKey::SyntaxTree,
            CompilationFactKey::DeclarationTable,
        ];

        let started = Barrier::new(2);

        // Each fact needs the other one, so neither has a value, whichever thread finds that out.
        let evaluate = |side: usize| {
            cells[side]
                .get_or_compute(&runtime, keys[side].clone(), &cancellation, || {
                    started.wait();

                    cells[1 - side]
                        .get_or_compute(&runtime, keys[1 - side].clone(), &cancellation, || {
                            cells[side]
                                .get_or_compute(&runtime, keys[side].clone(), &cancellation, || Ok(1_u32))
                                .copied()
                        })
                        .copied()
                })
                .copied()
        };

        let results = std::thread::scope(|scope| {
            let [first, second] = [0, 1].map(|side| scope.spawn(move || evaluate(side)));

            [join(first), join(second)]
        });

        for result in results {
            assert!(matches!(result, Err(FactQueryError::Cycle(_))), "{result:?}");
        }
    }

    #[test]
    fn top_level_demands_never_run_inside_a_waiting_evaluation() {
        // With two workers, the outer fact's second item runs on a helper thread.
        let runtime = runtime(2);
        let cancellation = CancellationToken::new();

        let outer = FactCell::new();
        let inner = FactCell::new();

        let items_started = Barrier::new(3);

        let (inner_started, inner_running) = mpsc::sync_channel(1);

        let inner_running = Mutex::new(inner_running);

        std::thread::scope(|scope| {
            let outer_request = scope.spawn(|| {
                outer
                    .get_or_compute(&runtime, CompilationFactKey::DeclarationTable, &cancellation, || {
                        runtime.map_indexed(2, |index| {
                            items_started.wait();

                            // The helper stays busy until the inner demand runs, so the outer
                            // evaluation waits for it after finishing the first item.
                            if index == 1 {
                                inner_running
                                    .lock()
                                    .expect("inner start receiver")
                                    .recv()
                                    .expect("inner demand start");
                            }
                        })?;

                        Ok(42_u32)
                    })
                    .copied()
            });

            items_started.wait();

            let value = inner
                .get_or_compute(&runtime, CompilationFactKey::SyntaxTree, &cancellation, || {
                    inner_started.send(()).expect("inner demand start notification");

                    outer
                        .get_or_compute(&runtime, CompilationFactKey::DeclarationTable, &cancellation, || Ok(0_u32))
                        .map(|value| value + 1)
                })
                .copied();

            assert_eq!(value, Ok(43));
            assert_eq!(join(outer_request), Ok(42));
        });
    }

    #[test]
    fn a_fact_owner_finishes_its_items_while_other_callers_wait_on_its_fact() {
        const WATCHDOG: Duration = Duration::from_secs(10);

        let runtime = Arc::new(runtime(2));
        let fact = Arc::new(FactCell::new());
        let key = CompilationFactKey::SyntaxTree;

        let (waiting_sender, waiting) = mpsc::channel();

        let waiting_threads = Mutex::new(Vec::new());

        let observer = FactCellTestObserver::new(move |event| {
            let thread = std::thread::current().id();
            let mut threads = waiting_threads.lock().expect("waiting threads");

            if event == FactCellTestEvent::Waiting && !threads.contains(&thread) {
                threads.push(thread);
                waiting_sender.send(()).expect("waiting notification");
            }
        });

        assert_eq!(fact.set_test_observer(observer), Ok(()));

        let (started_sender, started) = mpsc::channel();

        let (release, released) = mpsc::channel();

        let (done_sender, done) = mpsc::channel();

        {
            let runtime = Arc::clone(&runtime);
            let fact = Arc::clone(&fact);
            let key = key.clone();
            let done_sender = done_sender.clone();

            // The owner holds a slot while it computes the fact, then spreads two items.
            std::thread::spawn(move || {
                let items_runtime = Arc::clone(&runtime);

                let value = fact
                    .get_or_compute(&runtime, key, &CancellationToken::new(), move || {
                        started_sender.send(()).expect("owner start notification");
                        released.recv().expect("owner release");

                        let items = items_runtime.map_indexed(2, |index| index)?;

                        Ok(u32::try_from(items.iter().sum::<usize>()).expect("small sum") + 41)
                    })
                    .copied();

                done_sender.send(value).expect("owner result");
            });
        }

        started.recv_timeout(WATCHDOG).expect("owner must start");

        // Two callers outside any demand take every other slot and wait on the fact.
        for _ in 0..2 {
            let runtime = Arc::clone(&runtime);
            let fact = Arc::clone(&fact);
            let key = key.clone();
            let done_sender = done_sender.clone();

            std::thread::spawn(move || {
                let value = runtime
                    .map_indexed(1, |_| {
                        fact.get_or_compute(&runtime, key.clone(), &CancellationToken::new(), || Ok(0_u32))
                            .copied()
                    })
                    .and_then(|mut values| values.remove(0));

                done_sender.send(value).expect("caller result");
            });
        }

        for _ in 0..2 {
            waiting.recv_timeout(WATCHDOG).expect("caller must wait on the fact");
        }

        release.send(()).expect("owner release");

        for _ in 0..3 {
            let value = done
                .recv_timeout(WATCHDOG)
                .expect("waiting callers must not starve the fact's owner");

            assert_eq!(value, Ok(42));
        }
    }

    #[test]
    fn cancellation_publishes_nothing() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cell = FactCell::new();

        let key = CompilationFactKey::SyntaxTree;

        let result = cell.get_or_compute(&runtime, key.clone(), &cancellation, || {
            cancellation.cancel();

            Ok(7_u32)
        });

        assert_eq!(result, Err(FactQueryError::Cancelled));
        assert!(cell.get().is_none());

        let result = cell.get_or_compute(&runtime, key, &CancellationToken::new(), || Ok(9_u32));

        assert_eq!(result, Ok(&9));
    }

    #[test]
    fn conservative_evaluator_cancellation_retains_shared_state_poison() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cell = FactCell::new();
        let key = CompilationFactKey::SyntaxTree;

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cell.get_or_compute_requested(&runtime, key, &cancellation, |shared_cancellation| {
                shared_cancellation.poison_shared_interests();

                if shared_cancellation.is_cancelled() {
                    Err(FactQueryError::Cancelled)
                } else {
                    Ok(7_u32)
                }
            })
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("shared cancellation interests"));
        assert!(cell.get().is_none());
    }

    #[test]
    fn waiting_requests_observe_cancellation() {
        let runtime = runtime(2);

        let owner_cancellation = CancellationToken::new();
        let waiter_cancellation = CancellationToken::new();

        let cell = FactCell::new();
        let key = CompilationFactKey::SyntaxTree;

        let (started_sender, started_receiver) = mpsc::channel();

        let (release_sender, release_receiver) = mpsc::channel();

        let (result_sender, result_receiver) = mpsc::channel();

        let (waiting_sender, waiting_receiver) = mpsc::sync_channel(1);

        let observer = FactCellTestObserver::new(move |event| {
            if event == FactCellTestEvent::Waiting {
                let _ = waiting_sender.try_send(());
            }
        });

        assert_eq!(cell.set_test_observer(observer), Ok(()));

        let observed = std::thread::scope(|scope| {
            let owner_cell = &cell;
            let owner_runtime = &runtime;
            let owner_token = &owner_cancellation;

            let owner_key = key.clone();

            let owner = scope.spawn(move || {
                owner_cell
                    .get_or_compute(owner_runtime, owner_key, owner_token, move || {
                        if started_sender.send(()).is_err() {
                            panic!("test should observe the computing fact");
                        }

                        if release_receiver.recv().is_err() {
                            panic!("test should release the computing fact");
                        }

                        Ok(5_u32)
                    })
                    .copied()
            });

            if started_receiver.recv().is_err() {
                panic!("owner fact should start computing");
            }

            let waiter_cell = &cell;
            let waiter_runtime = &runtime;
            let waiter_token = &waiter_cancellation;

            let waiter_key = key;

            let waiter = scope.spawn(move || {
                let result = waiter_cell
                    .get_or_compute(waiter_runtime, waiter_key, waiter_token, || Ok(9_u32))
                    .copied();

                if result_sender.send(result).is_err() {
                    panic!("test should observe the waiting result");
                }
            });

            waiting_receiver
                .recv_timeout(Duration::from_secs(30))
                .unwrap_or_else(|_| panic!("waiting fact request must be observed"));

            waiter_cancellation.cancel();

            let observed = result_receiver.recv_timeout(Duration::from_secs(30));

            if release_sender.send(()).is_err() {
                panic!("test should release the owner fact");
            }

            let owner_result = join(owner);

            if waiter.join().is_err() {
                panic!("waiting fact thread should not panic");
            }

            assert_eq!(owner_result, Ok(5));

            observed
        });

        assert_eq!(observed, Ok(Err(FactQueryError::Cancelled)));
        assert_eq!(cell.get(), Some(&5));
    }

    #[test]
    fn cancelling_the_owner_keeps_shared_work_needed_by_a_waiter() {
        let runtime = runtime(2);
        let owner_cancellation = CancellationToken::new();
        let waiter_cancellation = CancellationToken::new();
        let cell = FactCell::new();
        let key = CompilationFactKey::SyntaxTree;

        let (started_sender, started_receiver) = mpsc::channel();

        let (waiting_sender, waiting_receiver) = mpsc::sync_channel(1);

        let (release_sender, release_receiver) = mpsc::channel();

        let release_receiver = Mutex::new(release_receiver);

        let observer = FactCellTestObserver::new(move |event| {
            if event == FactCellTestEvent::Waiting {
                let _ = waiting_sender.try_send(());
            }
        });

        assert_eq!(cell.set_test_observer(observer), Ok(()));

        let (owner_result, waiter_result) = std::thread::scope(|scope| {
            let owner_cell = &cell;
            let owner_runtime = &runtime;
            let owner_key = key.clone();
            let owner_token = &owner_cancellation;
            let owner_release = &release_receiver;

            let owner = scope.spawn(move || {
                owner_cell
                    .get_or_compute_requested_with_priority(
                        owner_runtime,
                        owner_key,
                        owner_token,
                        crate::QueryPriority::Background,
                        |shared_cancellation| {
                            started_sender
                                .send(())
                                .unwrap_or_else(|_| panic!("test must observe shared work"));

                            owner_release
                                .lock()
                                .unwrap_or_else(|_| panic!("release channel must remain available"))
                                .recv()
                                .unwrap_or_else(|_| panic!("test must release shared work"));

                            shared_cancellation.check()?;

                            Ok(5_u32)
                        },
                    )
                    .copied()
            });

            started_receiver.recv().unwrap_or_else(|_| panic!("shared work must start"));

            let waiter = scope.spawn(|| {
                cell.get_or_compute_with_priority(
                    &runtime,
                    key,
                    &waiter_cancellation,
                    crate::QueryPriority::Interactive,
                    || Ok(9_u32),
                )
                .copied()
            });

            waiting_receiver
                .recv_timeout(Duration::from_secs(30))
                .unwrap_or_else(|_| panic!("interactive request must wait for shared work"));

            owner_cancellation.cancel();

            release_sender
                .send(())
                .unwrap_or_else(|_| panic!("test must release shared work"));

            (join(owner), join(waiter))
        });

        assert_eq!(owner_result, Err(FactQueryError::Cancelled));
        assert_eq!(waiter_result, Ok(5));
        assert_eq!(cell.get(), Some(&5));
    }

    #[test]
    fn a_request_that_joins_a_cancelled_evaluation_computes_its_own_result() {
        let runtime = runtime(2);
        let owner_cancellation = CancellationToken::new();
        let cell = FactCell::new();
        let key = CompilationFactKey::SyntaxTree;

        let (cancelled_sender, cancelled_receiver) = mpsc::channel();

        let (waiting_sender, waiting_receiver) = mpsc::sync_channel(1);

        let waiting_receiver = Mutex::new(waiting_receiver);

        let observer = FactCellTestObserver::new(move |event| {
            if event == FactCellTestEvent::Waiting {
                let _ = waiting_sender.try_send(());
            }
        });

        assert_eq!(cell.set_test_observer(observer), Ok(()));

        let (owner_result, joined_result) = std::thread::scope(|scope| {
            let owner_cell = &cell;
            let owner_runtime = &runtime;
            let owner_key = key.clone();
            let owner_token = &owner_cancellation;

            let owner = scope.spawn(|| {
                owner_cell
                    .get_or_compute_requested(owner_runtime, owner_key, owner_token, |shared_cancellation| {
                        owner_token.cancel();

                        // The value stores the failure, like the results of code generation queries do.
                        let value = shared_cancellation.check().map(|()| 5_u32);

                        cancelled_sender.send(()).expect("the test must observe the cancellation");

                        waiting_receiver
                            .lock()
                            .expect("the channel must remain available")
                            .recv_timeout(Duration::from_secs(30))
                            .expect("the other request must join the evaluation");

                        Ok(value)
                    })
                    .cloned()
            });

            cancelled_receiver
                .recv_timeout(Duration::from_secs(30))
                .expect("the evaluation must observe its cancellation");

            let joined = scope.spawn(|| {
                cell.get_or_compute(&runtime, key, &CancellationToken::new(), || Ok(Ok(9_u32)))
                    .cloned()
            });

            (join(owner), join(joined))
        });

        assert_eq!(owner_result, Err(FactQueryError::Cancelled));
        assert_eq!(joined_result, Ok(Ok(9)));
        assert_eq!(cell.get(), Some(&Ok(9)));
    }

    #[test]
    fn values_and_diagnostics_publish_atomically() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cell = FactCell::new();
        let computations = AtomicUsize::new(0);

        let diagnostic = Diagnostic::new(DiagnosticKind::DeclarationDuplicateName, SeverityKind::Error);

        let first = match cell.get_or_compute(&runtime, CompilationFactKey::DeclarationTable, &cancellation, || {
            computations.fetch_add(1, Ordering::SeqCst);

            Ok(DiagnosticResult::new(11_u32, DiagnosticBag::single(diagnostic.clone())))
        }) {
            Ok(result) => result,
            Err(error) => panic!("diagnostic fact should publish: {error:?}"),
        };

        let second = match cell.get_or_compute(&runtime, CompilationFactKey::DeclarationTable, &cancellation, || {
            computations.fetch_add(1, Ordering::SeqCst);

            Ok(DiagnosticResult::without_diagnostics(99_u32))
        }) {
            Ok(result) => result,
            Err(error) => panic!("cached diagnostic fact should be available: {error:?}"),
        };

        assert!(std::ptr::eq(first, second));
        assert_eq!(first.value(), &11);

        assert_eq!(first.diagnostics().iter().collect::<Vec<_>>(), [&diagnostic]);

        assert_eq!(computations.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn fact_cells_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<FactCell<u32>>();
        assert_send_sync::<Arc<FactCell<u32>>>();
    }

    #[test]
    fn fact_cells_keep_coordination_and_publication_compact() {
        let pointer_size = std::mem::size_of::<usize>();
        let task_size = std::mem::size_of::<FactTaskIdentity>();

        assert!(std::mem::size_of::<FactCellState>() <= task_size + 4 * pointer_size);
        assert!(std::mem::size_of::<FactCellPublication<Arc<()>>>() <= 3 * pointer_size);
    }

    fn task_context(runtime: &FactRuntime, key: CompilationFactKey) -> FactTaskContext {
        match runtime.task_with_cycle_key(key.into(), None) {
            Ok(context) => context,
            Err(error) => panic!("fact task should be allocated: {error:?}"),
        }
    }

    fn runtime(workers: usize) -> FactRuntime {
        let worker_budget = crate::WorkerBudget::new(workers)
            .unwrap_or_else(|error| panic!("test worker budget must be valid: {error:?}"));

        FactRuntime::new(worker_budget)
    }

    fn profiled_runtime(workers: usize) -> FactRuntime {
        let worker_budget = crate::WorkerBudget::new(workers)
            .unwrap_or_else(|error| panic!("test worker budget must be valid: {error:?}"));

        FactRuntime::with_profile(
            worker_budget,
            Some((
                CompilationProfileConfiguration::new(CompilationProfileMode::Summary),
                profile_context(),
            )),
        )
    }

    fn join<T>(handle: std::thread::ScopedJoinHandle<'_, Result<T, FactQueryError>>) -> Result<T, FactQueryError> {
        match handle.join() {
            Ok(result) => result,
            Err(_) => panic!("fact request thread should not panic"),
        }
    }
}
