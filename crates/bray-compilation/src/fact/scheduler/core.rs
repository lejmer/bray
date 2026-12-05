use std::cell::RefCell;
use std::error::Error as _;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;

use rayon::{Scope, ThreadPool, ThreadPoolBuilder};

use super::super::task::run_with_evaluations;
use super::super::{
    FactQueryError, FactRuntimeError, FactRuntimeFailure, HostIoFailure, LocalStateFailure,
    QueryPriority, QueryPriorityDemand, SchedulerLocalOperation, WorkerPoolKind,
};
use crate::WorkerBudget;
use crate::profile::{CompilationProfileOutcome, ProfileOperation, ProfileSession};

use super::execution::{ExecutionLease, ExecutionSlot, ExecutionSlots};
#[cfg(test)]
use super::execution::{SlotState, grant_slot, register_waiter, unregister_waiter};

thread_local! {
    static ACTIVE_SCHEDULERS: RefCell<Vec<ActiveScheduler>> = const { RefCell::new(Vec::new()) };
}

struct IndexedWork<'operation> {
    next: AtomicUsize,
    len: usize,
    evaluate: &'operation (dyn Fn(usize) -> Result<(), FactQueryError> + Send + Sync),
    error: Mutex<Option<(usize, FactQueryError)>>,
}

#[derive(Debug)]
pub(crate) struct FactScheduler {
    worker_count: usize,
    ordinary_pool: OnceLock<Result<WorkerPool, FactRuntimeError>>,
    interactive_pool: OnceLock<Result<WorkerPool, FactRuntimeError>>,
    slots: ExecutionSlots,
    profile: Option<Arc<ProfileSession>>,
}

impl FactScheduler {
    #[cfg(test)]
    pub(crate) fn new(worker_budget: WorkerBudget) -> Self {
        Self::with_profile(worker_budget, None)
    }

    pub(crate) fn with_profile(
        worker_budget: WorkerBudget,
        profile: Option<Arc<ProfileSession>>,
    ) -> Self {
        let worker_count = worker_budget.get();

        Self {
            worker_count,
            ordinary_pool: OnceLock::new(),
            interactive_pool: OnceLock::new(),
            slots: ExecutionSlots::new(worker_count),
            profile,
        }
    }

    pub(crate) fn run<T>(
        &self,
        priority: QueryPriority,
        operation: impl FnOnce() -> T,
    ) -> Result<T, FactQueryError> {
        self.run_demand(&QueryPriorityDemand::new(priority), operation)
    }

    /// Runs a demand under an execution slot.
    ///
    /// A top-level demand runs on the caller's thread, which counts as one of the slots like a
    /// pool worker. It never enters the pool, because a worker that waits for its own lanes runs
    /// other queued pool jobs on top of the evaluation it is waiting in.
    pub(crate) fn run_demand<T>(
        &self,
        priority: &QueryPriorityDemand,
        operation: impl FnOnce() -> T,
    ) -> Result<T, FactQueryError> {
        if self.is_active()? {
            return Ok(operation());
        }

        // The demand starts its own request chain, whatever the thread evaluated before.
        run_with_evaluations(&[], || self.execute(priority, operation))
    }

    /// Releases the current slot while `wait` blocks on work that other slots must finish.
    pub(crate) fn wait_without_slot<T>(&self, wait: impl FnOnce() -> T) -> Result<T, FactQueryError> {
        let suspended = self.suspend_current_slot()?;
        let result = wait();

        if let Some(lease) = suspended {
            lease.resume(&self.slots, self.profile.as_ref())?;
        }

        Ok(result)
    }

    pub(crate) fn map_indexed<T>(
        &self,
        priority: QueryPriority,
        len: usize,
        operation: impl Fn(usize) -> T + Send + Sync,
    ) -> Result<Vec<T>, FactQueryError>
    where
        T: Send,
    {
        let Some(profile) = self.profile.as_deref() else {
            return self.map_indexed_core(priority, len, operation);
        };

        let wave = profile.start_scheduling_wave(len);

        self.map_indexed_core(priority, len, |index| {
            let _worker = wave.start_ready_item();

            operation(index)
        })
    }

    fn map_indexed_core<T>(
        &self,
        priority: QueryPriority,
        len: usize,
        operation: impl Fn(usize) -> T + Send + Sync,
    ) -> Result<Vec<T>, FactQueryError>
    where
        T: Send,
    {
        let slots = (0..len)
            .map(|_| Mutex::new(None))
            .collect::<Vec<Mutex<Option<T>>>>();

        let evaluate = |index: usize| -> Result<(), FactQueryError> {
            let value = operation(index);

            publish_scheduled_result(&slots[index], index, value)
        };

        if self.is_active()? {
            self.map_indexed_nested(priority, len, &evaluate)?;
        } else {
            let pool = self.pool(priority)?;
            let scheduler_error = Mutex::new(None);

            pool.scope(|scope| {
                for index in 0..len {
                    let evaluate = &evaluate;
                    let scheduler_error = &scheduler_error;

                    scope.spawn(move |_| {
                        let priority = QueryPriorityDemand::new(priority);

                        if let Err(error) = self
                            .execute(&priority, || evaluate(index))
                            .and_then(std::convert::identity)
                        {
                            record_scheduler_error(scheduler_error, index, error);
                        }
                    });
                }
            });

            if let Some(error) = take_scheduler_error(&scheduler_error)? {
                return Err(error);
            }
        }

        collect_scheduled_results(slots)
    }

    fn map_indexed_nested(
        &self,
        priority: QueryPriority,
        len: usize,
        evaluate: &(impl Fn(usize) -> Result<(), FactQueryError> + Send + Sync),
    ) -> Result<(), FactQueryError> {
        let priority_demand = QueryPriorityDemand::new(priority);

        for index in 0..len {
            if self.worker_count > 1
                && index + 1 < len
                && let Some(slot) = self.slots.try_acquire(&priority_demand)?
            {
                let work = IndexedWork {
                    next: AtomicUsize::new(index),
                    len,
                    evaluate,
                    error: Mutex::new(None),
                };

                let pool = self.pool(QueryPriority::Normal)?;

                let suspended = pool.in_place_scope(|scope| {
                    self.spawn_indexed_lane(scope, slot, &priority_demand, &work);
                    self.run_indexed_lane(scope, &priority_demand, &work);

                    self.suspend_current_slot()
                })?;

                if let Some(lease) = suspended {
                    lease.resume(&self.slots, self.profile.as_ref())?;
                }

                return match take_scheduler_error(&work.error)? {
                    Some(error) => Err(error),
                    None => Ok(()),
                };
            }

            evaluate(index)?;
        }

        Ok(())
    }

    fn spawn_indexed_lane<'scope>(
        &'scope self,
        scope: &Scope<'scope>,
        slot: ExecutionSlot<'scope>,
        priority: &'scope QueryPriorityDemand,
        work: &'scope IndexedWork<'scope>,
    ) {
        scope.spawn(move |scope| {
            let _slot = slot;

            if let Err(error) = _slot.start_activity(self.profile.as_ref()) {
                record_scheduler_error(&work.error, work.next.load(Ordering::Relaxed), error);
                return;
            }

            let _active =
                match ActiveSchedulerGuard::enter(self.identity(), Arc::clone(&_slot.lease)) {
                    Ok(active) => active,
                    Err(error) => {
                        record_scheduler_error(
                            &work.error,
                            work.next.load(Ordering::Relaxed),
                            error,
                        );

                        return;
                    }
                };

            self.run_indexed_lane(scope, priority, work);
        });
    }

    fn run_indexed_lane<'scope>(
        &'scope self,
        scope: &Scope<'scope>,
        priority: &'scope QueryPriorityDemand,
        work: &'scope IndexedWork<'scope>,
    ) {
        loop {
            while work.next.load(Ordering::Relaxed).saturating_add(1) < work.len {
                match self.slots.try_acquire(priority) {
                    Ok(Some(slot)) => self.spawn_indexed_lane(scope, slot, priority, work),
                    Ok(None) => break,
                    Err(error) => {
                        record_scheduler_error(
                            &work.error,
                            work.next.load(Ordering::Relaxed),
                            error,
                        );

                        return;
                    }
                }
            }

            let index = work.next.fetch_add(1, Ordering::Relaxed);

            if index >= work.len {
                return;
            }

            if let Err(error) = (work.evaluate)(index) {
                record_scheduler_error(&work.error, index, error);

                return;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn worker_count(&self) -> usize {
        self.worker_count
    }

    pub(crate) fn current_priority(&self) -> Result<Option<QueryPriority>, FactQueryError> {
        ACTIVE_SCHEDULERS
            .try_with(|active| {
                let active = active.try_borrow().unwrap_or_else(|_| {
                    panic!("query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}", SchedulerLocalOperation::CurrentPriority, LocalStateFailure::BorrowConflict)
                });

                Ok(active
                    .iter()
                    .rev()
                    .find(|active| {
                        active.identity == self.identity()
                            && active.lease.held.load(Ordering::Relaxed)
                    })
                    .map(|active| active.lease.priority.current()))
            })
            .unwrap_or_else(|_| panic!("query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}", SchedulerLocalOperation::CurrentPriority, LocalStateFailure::Unavailable))
    }

    pub(crate) fn promote(&self, priority: &QueryPriorityDemand, requested: QueryPriority) {
        priority.promote(requested);
        self.slots.priority_changed();
    }

    fn execute<T>(
        &self,
        priority: &QueryPriorityDemand,
        operation: impl FnOnce() -> T,
    ) -> Result<T, FactQueryError> {
        if self.is_active()? {
            return Ok(operation());
        }

        let queue_span = self
            .profile
            .as_deref()
            .map(|profile| profile.start(ProfileOperation::SchedulerQueue, None));

        let _slot = self.slots.acquire(priority)?;

        if let Some(span) = queue_span {
            span.finish(CompilationProfileOutcome::Completed);
        }

        _slot.start_activity(self.profile.as_ref())?;

        let _active = ActiveSchedulerGuard::enter(self.identity(), Arc::clone(&_slot.lease))?;

        Ok(operation())
    }

    fn pool(&self, priority: QueryPriority) -> Result<&ThreadPool, FactQueryError> {
        if priority == QueryPriority::Interactive && self.worker_count > 1 {
            return build_pool(
                &self.interactive_pool,
                WorkerPoolKind::Interactive,
                1,
                "bray-query-interactive",
            );
        }

        build_pool(
            &self.ordinary_pool,
            WorkerPoolKind::Ordinary,
            self.worker_count,
            "bray-query",
        )
    }

    fn is_active(&self) -> Result<bool, FactQueryError> {
        ACTIVE_SCHEDULERS
            .try_with(|active| {
                let active = active.try_borrow().unwrap_or_else(|_| {
                    panic!("query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}", SchedulerLocalOperation::Inspect, LocalStateFailure::BorrowConflict)
                });

                Ok(active.iter().any(|active| {
                    active.identity == self.identity() && active.lease.held.load(Ordering::Relaxed)
                }))
            })
            .unwrap_or_else(|_| panic!("query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}", SchedulerLocalOperation::Inspect, LocalStateFailure::Unavailable))
    }

    fn suspend_current_slot(&self) -> Result<Option<Arc<ExecutionLease>>, FactQueryError> {
        let lease = ACTIVE_SCHEDULERS
            .try_with(|active| {
                let active = active.try_borrow().unwrap_or_else(|_| {
                    panic!("query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}", SchedulerLocalOperation::Inspect, LocalStateFailure::BorrowConflict)
                });

                Ok::<_, FactQueryError>(
                    active
                        .iter()
                        .rev()
                        .find(|active| {
                            active.identity == self.identity()
                                && active.lease.held.load(Ordering::Relaxed)
                        })
                        .map(|active| Arc::clone(&active.lease)),
                )
            })
            .unwrap_or_else(|_| panic!("query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}", SchedulerLocalOperation::Inspect, LocalStateFailure::Unavailable))?;

        if let Some(lease) = &lease {
            lease.suspend(&self.slots)?;
        }

        Ok(lease)
    }

    fn identity(&self) -> usize {
        std::ptr::from_ref(self).addr()
    }
}

fn record_scheduler_error(
    storage: &Mutex<Option<(usize, FactQueryError)>>,
    item: usize,
    error: FactQueryError,
) {
    // A scoped worker cannot return through Rayon's callback. If publication is poisoned, the
    // coordinating worker reports that exact result-storage poison through `take_scheduler_error`.
    let Ok(mut current) = storage.lock() else {
        assert!(
            std::thread::panicking(),
            "query guard state must remain unpoisoned"
        );

        return;
    };

    if current
        .as_ref()
        .is_none_or(|(current_item, _)| item < *current_item)
    {
        *current = Some((item, error));
    }
}

fn publish_scheduled_result<T>(
    slot: &Mutex<Option<T>>,
    item: usize,
    value: T,
) -> Result<(), FactQueryError> {
    let mut slot = slot.lock().unwrap_or_else(|_| {
        panic!(
            "query runtime SchedulerResultStatePoisoned contract failed: item={:?}",
            Some(item)
        )
    });

    *slot = Some(value);

    Ok(())
}

fn collect_scheduled_results<T>(slots: Vec<Mutex<Option<T>>>) -> Result<Vec<T>, FactQueryError> {
    slots
        .into_iter()
        .enumerate()
        .map(|(index, slot)| {
            let result = slot.into_inner().unwrap_or_else(|_| {
                panic!(
                    "query runtime SchedulerResultStatePoisoned contract failed: item={:?}",
                    Some(index)
                )
            });

            result.ok_or_else(|| {
                panic!(
                    "query runtime WorkerTerminated contract failed: item={:?}",
                    Some(index)
                )
            })
        })
        .collect()
}

fn take_scheduler_error(
    storage: &Mutex<Option<(usize, FactQueryError)>>,
) -> Result<Option<FactQueryError>, FactQueryError> {
    let mut current = storage
        .lock()
        .unwrap_or_else(|_| panic!("query runtime SchedulerResultStatePoisoned contract failed: "));

    Ok(current.take().map(|(_, error)| error))
}

/// A thread pool whose worker threads have exited once it is dropped.
///
/// Rayon only tells its workers to stop. LLVM cleans up its allocator as each worker exits. If the process ends first,
/// Windows can kill a worker that holds an allocator lock, and LLVM then waits for that lock forever.
#[derive(Debug)]
struct WorkerPool {
    // Fields drop in order, so the workers are told to stop before they are joined.
    pool: ThreadPool,
    _workers: Workers,
}

#[derive(Debug, Default)]
struct Workers(Vec<JoinHandle<()>>);

impl Drop for Workers {
    fn drop(&mut self) {
        for worker in self.0.drain(..) {
            worker
                .join()
                .expect("Rayon aborts the process when a worker panics");
        }
    }
}

fn build_pool<'a>(
    storage: &'a OnceLock<Result<WorkerPool, FactRuntimeError>>,
    pool: WorkerPoolKind,
    worker_count: usize,
    thread_name: &'static str,
) -> Result<&'a ThreadPool, FactQueryError> {
    storage
        .get_or_init(|| {
            let mut workers = Workers::default();

            ThreadPoolBuilder::new()
                .num_threads(worker_count)
                .spawn_handler(|worker| {
                    let thread = std::thread::Builder::new()
                        .name(format!("{thread_name}-{}", worker.index()))
                        .spawn(|| worker.run())?;

                    workers.0.push(thread);

                    Ok(())
                })
                .build()
                .map(|pool| WorkerPool {
                    pool,
                    _workers: workers,
                })
                .map_err(|error| {
                    FactRuntimeError::from(FactRuntimeFailure::WorkerPoolCreation {
                        pool,
                        workers: worker_count,
                        host: error
                            .source()
                            .and_then(|source| source.downcast_ref::<io::Error>())
                            .map(HostIoFailure::from),
                    })
                })
        })
        .as_ref()
        .map(|workers| &workers.pool)
        .map_err(|error| FactQueryError::Runtime(error.clone()))
}

struct ActiveSchedulerGuard {
    identity: usize,
}

impl ActiveSchedulerGuard {
    fn enter(identity: usize, lease: Arc<ExecutionLease>) -> Result<Self, FactQueryError> {
        ACTIVE_SCHEDULERS
            .try_with(|active| {
                let mut active = active.try_borrow_mut().unwrap_or_else(|_| {
                    panic!("query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}", SchedulerLocalOperation::Enter, LocalStateFailure::BorrowConflict)
                });

                active.push(ActiveScheduler { identity, lease });

                Ok::<_, FactQueryError>(())
            })
            .unwrap_or_else(|_| panic!("query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}", SchedulerLocalOperation::Enter, LocalStateFailure::Unavailable))?;

        Ok(Self { identity })
    }
}

impl Drop for ActiveSchedulerGuard {
    fn drop(&mut self) {
        let result = ACTIVE_SCHEDULERS.try_with(|active| {
            let Ok(mut active) = active.try_borrow_mut() else {
                assert!(
                    std::thread::panicking(),
                    "active scheduler stack must be exclusively accessible at exit"
                );

                return;
            };

            let matches = active
                .last()
                .is_some_and(|active| active.identity == self.identity);

            if matches {
                active.pop();
            } else {
                assert!(
                    std::thread::panicking(),
                    "active scheduler exit must match entry identity {}",
                    self.identity
                );
            }
        });

        assert!(
            result.is_ok() || std::thread::panicking(),
            "active scheduler stack must remain available at exit"
        );
    }
}

struct ActiveScheduler {
    identity: usize,
    lease: Arc<ExecutionLease>,
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, Mutex, mpsc};
    use std::time::Duration;

    use super::{
        ExecutionSlots, FactScheduler, SlotState, collect_scheduled_results, grant_slot,
        publish_scheduled_result, register_waiter, unregister_waiter,
    };
    use crate::fact::{CapacityResource, FactQueryError, FactRuntimeFailure, QueryPriorityDemand};
    use crate::{QueryPriority, WorkerBudget};

    #[test]
    fn indexed_work_is_bounded_and_retains_input_order() {
        let scheduler = FactScheduler::new(worker_budget(2));
        let active = AtomicUsize::new(0);
        let maximum = AtomicUsize::new(0);
        let rendezvous = Barrier::new(2);

        let results = scheduler
            .map_indexed(QueryPriority::Normal, 8, |index| {
                let current = active.fetch_add(1, Ordering::SeqCst) + 1;

                maximum.fetch_max(current, Ordering::SeqCst);
                rendezvous.wait();
                active.fetch_sub(1, Ordering::SeqCst);

                index
            })
            .unwrap_or_else(|error| panic!("scheduled work must complete: {error:?}"));

        assert_eq!(results, (0..8).collect::<Vec<_>>());
        assert_eq!(scheduler.worker_count(), 2);
        assert_eq!(maximum.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn dropping_the_scheduler_waits_for_its_workers_to_exit() {
        struct SlowExit(Arc<AtomicUsize>);

        impl Drop for SlowExit {
            fn drop(&mut self) {
                std::thread::sleep(Duration::from_millis(50));
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        thread_local! {
            static EXIT: RefCell<Option<SlowExit>> = const { RefCell::new(None) };
        }

        let exited = Arc::new(AtomicUsize::new(0));
        let scheduler = FactScheduler::new(worker_budget(2));

        // Indexed work outside a demand runs on the pool of its priority.
        for priority in [QueryPriority::Normal, QueryPriority::Interactive] {
            scheduler
                .map_indexed(priority, 1, |_| {
                    EXIT.set(Some(SlowExit(Arc::clone(&exited))));
                })
                .unwrap_or_else(|error| panic!("scheduled work must complete: {error:?}"));
        }

        drop(scheduler);

        assert_eq!(exited.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn interactive_work_precedes_queued_background_work() {
        let slots = Arc::new(ExecutionSlots::new(2));
        let occupied = QueryPriorityDemand::new(QueryPriority::Normal);

        let (order_sender, order_receiver) = mpsc::channel();

        std::thread::scope(|scope| {
            let first = slots
                .acquire(&occupied)
                .unwrap_or_else(|error| panic!("test must occupy one slot: {error:?}"));

            let second = slots
                .acquire(&occupied)
                .unwrap_or_else(|error| panic!("test must occupy another slot: {error:?}"));

            let background_slots = Arc::clone(&slots);
            let background_sender = order_sender.clone();

            scope.spawn(move || {
                acquire_and_report(
                    background_slots,
                    QueryPriorityDemand::new(QueryPriority::Background),
                    background_sender,
                );
            });

            let interactive_slots = Arc::clone(&slots);
            let interactive_sender = order_sender.clone();

            scope.spawn(move || {
                acquire_and_report(
                    interactive_slots,
                    QueryPriorityDemand::new(QueryPriority::Interactive),
                    interactive_sender,
                );
            });

            slots.wait_until_queued(1, 1);

            drop(first);

            assert_eq!(
                order_receiver
                    .recv_timeout(Duration::from_secs(1))
                    .unwrap_or_else(|_| panic!("scheduled work must complete")),
                QueryPriority::Interactive
            );

            drop(second);
        });
    }

    #[test]
    fn queued_shared_work_observes_later_priority_promotion() {
        let slots = Arc::new(ExecutionSlots::new(1));
        let occupied_priority = QueryPriorityDemand::new(QueryPriority::Normal);

        let shared_priority = QueryPriorityDemand::new(QueryPriority::Background);

        let (order_sender, order_receiver) = mpsc::channel();

        std::thread::scope(|scope| {
            let occupied = slots
                .acquire(&occupied_priority)
                .unwrap_or_else(|error| panic!("test must occupy the execution slot: {error:?}"));

            let shared_slots = Arc::clone(&slots);
            let shared_demand = shared_priority.clone();
            let shared_sender = order_sender.clone();

            scope.spawn(move || {
                acquire_and_report(shared_slots, shared_demand, shared_sender);
            });

            let background_slots = Arc::clone(&slots);
            let background_sender = order_sender.clone();

            scope.spawn(move || {
                acquire_and_report(
                    background_slots,
                    QueryPriorityDemand::new(QueryPriority::Background),
                    background_sender,
                );
            });

            slots.wait_until_queued(0, 2);
            shared_priority.promote(QueryPriority::Interactive);
            slots.priority_changed();
            slots.wait_until_queued(1, 1);

            drop(occupied);

            assert_eq!(
                order_receiver
                    .recv_timeout(Duration::from_secs(1))
                    .unwrap_or_else(|_| panic!("promoted work must complete")),
                QueryPriority::Interactive
            );
        });
    }

    #[test]
    fn serial_nested_work_reuses_the_current_worker() {
        let scheduler = FactScheduler::new(WorkerBudget::serial());

        let (outer, inner) = scheduler
            .run(QueryPriority::Normal, || {
                let outer = std::thread::current().id();

                let inner = scheduler
                    .run(QueryPriority::Interactive, || std::thread::current().id())
                    .unwrap_or_else(|error| panic!("nested work must complete: {error:?}"));

                (outer, inner)
            })
            .unwrap_or_else(|error| panic!("outer work must complete: {error:?}"));

        assert_eq!(outer, inner);
    }

    #[test]
    fn nested_indexed_work_reuses_the_owned_worker_without_waiting_for_another_slot() {
        let scheduler = FactScheduler::new(WorkerBudget::serial());

        let results = scheduler
            .run(QueryPriority::Normal, || {
                scheduler.map_indexed(QueryPriority::Normal, 8, |index| index)
            })
            .unwrap_or_else(|error| panic!("outer work must complete: {error:?}"))
            .unwrap_or_else(|error| panic!("nested indexed work must complete: {error:?}"));

        assert_eq!(results, (0..8).collect::<Vec<_>>());
    }

    #[test]
    fn nested_indexed_work_uses_available_workers_without_exceeding_the_budget() {
        let scheduler = FactScheduler::new(worker_budget(3));
        let active = AtomicUsize::new(0);
        let maximum = AtomicUsize::new(0);
        let rendezvous = Barrier::new(3);

        let results = scheduler
            .run(QueryPriority::Normal, || {
                scheduler.map_indexed(QueryPriority::Normal, 6, |index| {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;

                    maximum.fetch_max(current, Ordering::SeqCst);

                    if index < 3 {
                        rendezvous.wait();
                    }

                    active.fetch_sub(1, Ordering::SeqCst);

                    index
                })
            })
            .unwrap_or_else(|error| panic!("outer work must complete: {error:?}"))
            .unwrap_or_else(|error| panic!("nested indexed work must complete: {error:?}"));

        assert_eq!(results, (0..6).collect::<Vec<_>>());
        assert_eq!(maximum.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn nested_work_adds_a_worker_after_an_outer_lane_finishes() {
        let scheduler = FactScheduler::new(worker_budget(2));
        let outer_ready = Barrier::new(2);

        let (started_sender, started_receiver) = mpsc::channel();

        let started_receiver = Mutex::new(started_receiver);

        let (second_sender, second_receiver) = mpsc::channel();

        let second_receiver = Mutex::new(second_receiver);

        let results = scheduler
            .map_indexed(QueryPriority::Normal, 2, |outer| {
                outer_ready.wait();

                if outer == 1 {
                    started_receiver
                        .lock()
                        .expect("fixture mutex must not be poisoned")
                        .recv_timeout(Duration::from_secs(5))
                        .expect("fixture channel must provide its message before the deadline");

                    return Vec::new();
                }

                scheduler
                    .map_indexed(QueryPriority::Normal, 3, |index| {
                        match index {
                            0 => {
                                started_sender
                                    .send(())
                                    .expect("fixture channel must accept its message");

                                let deadline = std::time::Instant::now() + Duration::from_secs(5);

                                while scheduler
                                    .slots
                                    .state()
                                    .expect("fixture `state` call must succeed")
                                    .active
                                    != 1
                                {
                                    assert!(std::time::Instant::now() < deadline);
                                    std::thread::yield_now();
                                }
                            }
                            1 => {
                                second_receiver
                                    .lock()
                                    .expect("fixture mutex must not be poisoned")
                                    .recv_timeout(Duration::from_secs(5))
                                    .expect("nested work must use the newly available worker");
                            }
                            2 => second_sender
                                .send(())
                                .expect("fixture channel must accept its message"),
                            _ => unreachable!(),
                        }

                        index
                    })
                    .expect("fixture `map_indexed` call must succeed")
            })
            .expect("fixture `map_indexed` call must succeed");

        assert_eq!(results, [vec![0, 1, 2], Vec::new()]);
    }

    #[test]
    fn waiting_parent_releases_its_slot_for_nested_children() {
        let scheduler = FactScheduler::new(worker_budget(2));

        let (started_sender, started_receiver) = mpsc::channel();

        let started_receiver = Mutex::new(started_receiver);

        let (second_sender, second_receiver) = mpsc::channel();

        let second_receiver = Mutex::new(second_receiver);

        let results = scheduler
            .run(QueryPriority::Normal, || {
                let parent = std::thread::current().id();

                scheduler.map_indexed(QueryPriority::Normal, 2, |_| {
                    if std::thread::current().id() == parent {
                        started_receiver
                            .lock()
                            .expect("fixture mutex must not be poisoned")
                            .recv_timeout(Duration::from_secs(5))
                            .expect("fixture channel must provide its message before the deadline");

                        return Vec::new();
                    }

                    scheduler
                        .map_indexed(QueryPriority::Normal, 3, |index| {
                            match index {
                                0 => {
                                    // Keep the parent's slot held until the child starts serially.
                                    // Otherwise nested work may already reuse that slot.
                                    started_sender
                                        .send(())
                                        .expect("fixture channel must accept its message");

                                    let deadline =
                                        std::time::Instant::now() + Duration::from_secs(5);

                                    while scheduler
                                        .slots
                                        .state()
                                        .expect("fixture `state` call must succeed")
                                        .active
                                        != 1
                                    {
                                        assert!(std::time::Instant::now() < deadline);
                                        std::thread::yield_now();
                                    }
                                }
                                1 => {
                                    second_receiver
                                        .lock()
                                        .expect("fixture mutex must not be poisoned")
                                        .recv_timeout(Duration::from_secs(5))
                                        .expect(
                                            "waiting parent must release its slot to the children",
                                        );
                                }
                                2 => second_sender
                                    .send(())
                                    .expect("fixture channel must accept its message"),
                                _ => unreachable!(),
                            }

                            index
                        })
                        .expect("fixture `map_indexed` call must succeed")
                })
            })
            .expect("fixture `run` call must succeed")
            .expect("successful fixture query must contain its expected result");

        assert_eq!(
            results.into_iter().flatten().collect::<Vec<_>>(),
            vec![0, 1, 2]
        );

        assert_eq!(
            scheduler
                .slots
                .state()
                .expect("fixture `state` call must succeed")
                .active,
            0
        );
    }

    #[test]
    fn panicking_nested_children_release_all_slots() {
        let scheduler = FactScheduler::new(worker_budget(2));

        let (started_sender, started_receiver) = mpsc::channel();

        let started_receiver = Mutex::new(started_receiver);

        let panic = catch_unwind(AssertUnwindSafe(|| {
            scheduler.run(QueryPriority::Normal, || {
                let parent = std::thread::current().id();

                scheduler.map_indexed(QueryPriority::Normal, 2, |_| {
                    if std::thread::current().id() == parent {
                        started_receiver
                            .lock()
                            .expect("fixture mutex must not be poisoned")
                            .recv_timeout(Duration::from_secs(5))
                            .expect("fixture channel must provide its message before the deadline");

                        return;
                    }

                    started_sender
                        .send(())
                        .expect("fixture channel must accept its message");

                    let deadline = std::time::Instant::now() + Duration::from_secs(5);

                    while scheduler
                        .slots
                        .state()
                        .expect("fixture `state` call must succeed")
                        .active
                        != 1
                    {
                        assert!(std::time::Instant::now() < deadline);
                        std::thread::yield_now();
                    }

                    panic!("nested child compiler invariant failed");
                })
            })
        }));

        assert!(panic.is_err());

        assert_eq!(
            scheduler
                .slots
                .state()
                .expect("fixture `state` call must succeed")
                .active,
            0
        );

        assert_eq!(
            scheduler
                .run(QueryPriority::Normal, || 42)
                .expect("fixture `run` call must succeed"),
            42
        );
    }

    #[test]
    fn interactive_nested_work_uses_available_workers() {
        let scheduler = FactScheduler::new(worker_budget(3));
        let ready = AtomicUsize::new(0);

        let results = scheduler
            .run(QueryPriority::Interactive, || {
                scheduler.map_indexed(QueryPriority::Interactive, 3, |index| {
                    assert_eq!(
                        scheduler
                            .current_priority()
                            .expect("fixture `scheduler` call must succeed"),
                        Some(QueryPriority::Interactive)
                    );

                    ready.fetch_add(1, Ordering::SeqCst);

                    let deadline = std::time::Instant::now() + Duration::from_secs(5);

                    while ready.load(Ordering::SeqCst) != 3 {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "interactive children must use available workers"
                        );

                        std::thread::yield_now();
                    }

                    index
                })
            })
            .expect("fixture `run` call must succeed")
            .expect("successful fixture query must contain its expected result");

        assert_eq!(results, vec![0, 1, 2]);

        assert_eq!(
            scheduler
                .slots
                .state()
                .expect("fixture `state` call must succeed")
                .active,
            0
        );
    }

    #[test]
    fn scheduler_capacity_failure_does_not_partially_grant_a_slot() {
        let mut state = SlotState {
            active: 2,
            interactive_streak: usize::MAX,
            ..SlotState::default()
        };

        let error = match grant_slot(&mut state, true) {
            Ok(()) => panic!("an exhausted interactive streak must reject a slot"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            FactQueryError::Runtime(error)
                if matches!(
                    error.cause(),
                    FactRuntimeFailure::CapacityExhausted {
                        resource: CapacityResource::SchedulerInteractiveStreak,
                        ..
                    }
                )
        ));

        assert_eq!(state.active, 2);
        assert_eq!(state.interactive_streak, usize::MAX);
    }

    #[test]
    fn scheduled_result_publication_reports_result_slot_poison() {
        let slot = Mutex::new(None);

        let _ = std::panic::catch_unwind(|| {
            let _guard = slot
                .lock()
                .unwrap_or_else(|_| panic!("test result slot must initially be available"));

            panic!("poison test result slot");
        });

        let panic = catch_unwind(|| publish_scheduled_result(&slot, 7, 42))
            .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("SchedulerResultStatePoisoned"));
        assert!(message.contains("7"));
    }

    #[test]
    fn panicking_indexed_work_remains_a_compiler_domain_panic() {
        let scheduler = FactScheduler::new(worker_budget(2));

        let result = catch_unwind(AssertUnwindSafe(|| {
            let _ = scheduler.map_indexed(QueryPriority::Normal, 4, |index| {
                if index == 2 {
                    panic!("test compiler invariant failed");
                }

                index
            });
        }));

        assert!(result.is_err());
    }

    #[test]
    fn missing_scheduled_result_reports_worker_termination() {
        let panic = catch_unwind(|| collect_scheduled_results::<u32>(vec![Mutex::new(None)]))
            .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("WorkerTerminated"));
        assert!(message.contains("0"));
    }

    #[test]
    fn scheduler_waiter_state_reports_the_exact_counter() {
        let mut state = SlotState::default();

        let panic = catch_unwind(AssertUnwindSafe(|| unregister_waiter(&mut state, false)))
            .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("OrdinaryWaiters"));
        assert!(message.contains("expected_minimum=1"));
        assert!(message.contains("actual=0"));

        state.interactive_waiters = usize::MAX;

        let error = match register_waiter(&mut state, true) {
            Ok(()) => panic!("an exhausted waiter counter must reject registration"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            FactQueryError::Runtime(error)
                if matches!(
                    error.cause(),
                    FactRuntimeFailure::CapacityExhausted {
                        resource: CapacityResource::SchedulerInteractiveWaiters,
                        ..
                    }
                )
        ));
    }

    fn worker_budget(workers: usize) -> WorkerBudget {
        WorkerBudget::new(workers)
            .unwrap_or_else(|error| panic!("test worker budget must be valid: {error:?}"))
    }

    fn acquire_and_report(
        slots: Arc<ExecutionSlots>,
        priority: QueryPriorityDemand,
        sender: mpsc::Sender<QueryPriority>,
    ) {
        let _slot = slots
            .acquire(&priority)
            .unwrap_or_else(|error| panic!("scheduled priority work must run: {error:?}"));

        sender
            .send(priority.current())
            .unwrap_or_else(|_| panic!("test must observe scheduled priority work"));
    }
}
