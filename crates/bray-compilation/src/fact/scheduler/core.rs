use std::any::Any;
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{Scope, ScopedJoinHandle};

use super::super::stack::{large_stack, on_large_stack};
use super::super::task::run_with_evaluations;
use super::super::{FactQueryError, LocalStateFailure, QueryPriority, QueryPriorityDemand, SchedulerLocalOperation};
use crate::WorkerBudget;
use crate::profile::{CompilationProfileOutcome, ProfileSession};
use bray_profile::{ProfileMetricKind, ProfileOperation};

use super::execution::{ExecutionLease, ExecutionSlot, ExecutionSlots};
#[cfg(test)]
use super::execution::{SlotState, grant_slot, register_waiter, unregister_waiter};

// rust-style: allow(global-mutable-state, reason = "a nested query finds the scheduler that runs the current thread")
thread_local! {
    static ACTIVE_SCHEDULERS: RefCell<Vec<ActiveScheduler>> = const { RefCell::new(Vec::new()) };
}

/// The items of one indexed fan-out. Its owner and helpers claim them in index order.
struct IndexedWork<'work> {
    priority: &'work QueryPriorityDemand,
    len: usize,
    evaluate: &'work (dyn Fn(usize) -> Result<(), FactQueryError> + Sync),
    next: AtomicUsize,
    /// Helpers whose lane has not finished yet. There are never more than `len - 1`.
    helpers: AtomicUsize,
    error: Mutex<Option<(usize, FactQueryError)>>,
    panic: Mutex<Option<Box<dyn Any + Send>>>,
}

#[derive(Debug)]
pub(crate) struct FactScheduler {
    worker_count: usize,
    slots: ExecutionSlots,
    profile: Option<Arc<ProfileSession>>,
}

impl FactScheduler {
    #[cfg(test)]
    pub(crate) fn new(worker_budget: WorkerBudget) -> Self {
        Self::with_profile(worker_budget, None)
    }

    pub(crate) fn with_profile(worker_budget: WorkerBudget, profile: Option<Arc<ProfileSession>>) -> Self {
        let worker_count = worker_budget.get();

        Self {
            worker_count,
            slots: ExecutionSlots::new(worker_count),
            profile,
        }
    }

    pub(crate) fn run<T>(&self, priority: QueryPriority, operation: impl FnOnce() -> T) -> Result<T, FactQueryError> {
        self.run_demand(&QueryPriorityDemand::new(priority), operation)
    }

    /// Runs a demand on the caller's thread under an execution slot.
    pub(crate) fn run_demand<T>(
        &self,
        priority: &QueryPriorityDemand,
        operation: impl FnOnce() -> T,
    ) -> Result<T, FactQueryError> {
        if self.is_active()? {
            return Ok(operation());
        }

        // The demand starts its own request chain, whatever the thread evaluated before.
        run_with_evaluations(&Arc::default(), || self.execute(priority, operation))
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
        let results = (0..len).map(|_| Mutex::new(None)).collect::<Vec<Mutex<Option<T>>>>();

        let evaluate = |index: usize| -> Result<(), FactQueryError> {
            let value = operation(index);

            publish_scheduled_result(&results[index], index, value)
        };

        let priority = QueryPriorityDemand::new(priority);

        // Work outside a demand first takes a slot for the calling thread, which owns the items.
        self.execute(&priority, || self.run_indexed(&priority, len, &evaluate))??;

        collect_scheduled_results(results)
    }

    /// Evaluates the items on the current thread, with helper threads on free slots.
    ///
    /// The owner claims items like its helpers, so it finishes alone when no slot is free. A
    /// helper only starts on a slot it already holds, so no item waits for a slot to start. A
    /// helper ends between two items when a more urgent request waits for a slot.
    fn run_indexed(
        &self,
        priority: &QueryPriorityDemand,
        len: usize,
        evaluate: &(dyn Fn(usize) -> Result<(), FactQueryError> + Sync),
    ) -> Result<(), FactQueryError> {
        if self.worker_count == 1 || len < 2 {
            return (0..len).try_for_each(evaluate);
        }

        let work = IndexedWork {
            priority,
            len,
            evaluate,
            next: AtomicUsize::new(0),
            helpers: AtomicUsize::new(0),
            error: Mutex::new(None),
            panic: Mutex::new(None),
        };

        let suspended = std::thread::scope(|scope| {
            let mut helpers = Vec::new();

            if let Err(panic) = catch_unwind(AssertUnwindSafe(|| self.run_lane(scope, &work, &mut helpers, || false))) {
                work.record_panic(panic);
            }

            // Only waiting for a running helper releases the slot.
            let suspended = if work.helpers.load(Ordering::Relaxed) == 0 {
                Ok(None)
            } else {
                self.suspend_current_slot()
            };

            join_helpers(helpers);

            suspended
        });

        if let Some(panic) = work.panic.into_inner().unwrap_or_else(PoisonError::into_inner) {
            resume_unwind(panic);
        }

        if let Some(lease) = suspended? {
            lease.resume(&self.slots, self.profile.as_ref())?;
        }

        match work.error.into_inner().unwrap_or_else(PoisonError::into_inner) {
            Some((_, error)) => Err(error),
            None => Ok(()),
        }
    }

    fn run_lane<'scope>(
        &'scope self,
        scope: &'scope Scope<'scope, '_>,
        work: &'scope IndexedWork<'scope>,
        helpers: &mut Vec<ScopedJoinHandle<'scope, ()>>,
        must_yield: impl Fn() -> bool,
    ) {
        while !must_yield() {
            self.add_helpers(scope, work, helpers);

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

    /// Spawns a helper for each free slot while more items wait than this lane claims next. The lane joins them once
    /// no items are left for it.
    fn add_helpers<'scope>(
        &'scope self,
        scope: &'scope Scope<'scope, '_>,
        work: &'scope IndexedWork<'scope>,
        helpers: &mut Vec<ScopedJoinHandle<'scope, ()>>,
    ) {
        while work.next.load(Ordering::Relaxed).saturating_add(1) < work.len
            && work
                .helpers
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |helpers| {
                    (helpers + 1 < work.len).then_some(helpers + 1)
                })
                .is_ok()
        {
            let slot = match self.slots.try_acquire(work.priority) {
                Ok(Some(slot)) => slot,
                Ok(None) => {
                    work.helpers.fetch_sub(1, Ordering::Relaxed);

                    return;
                }
                Err(error) => {
                    work.helpers.fetch_sub(1, Ordering::Relaxed);
                    record_scheduler_error(&work.error, work.next.load(Ordering::Relaxed), error);

                    return;
                }
            };

            let spawned =
                large_stack().spawn_scoped(scope, move || on_large_stack(|| self.run_helper(scope, slot, work)));

            // A failed spawn drops the helper with its slot, and the existing lanes finish the
            // items.
            if spawned.is_err() {
                work.helpers.fetch_sub(1, Ordering::Relaxed);

                return;
            }

            helpers.extend(spawned);

            if let Some(profile) = &self.profile {
                profile.record_metric(ProfileMetricKind::SchedulerHelpers, 1);
            }
        }
    }

    fn run_helper<'scope>(
        &'scope self,
        scope: &'scope Scope<'scope, '_>,
        slot: ExecutionSlot<'scope>,
        work: &'scope IndexedWork<'scope>,
    ) {
        let mut helpers = Vec::new();

        let lane = catch_unwind(AssertUnwindSafe(|| {
            slot.start_activity(self.profile.as_ref())?;

            let _active = ActiveSchedulerGuard::enter(self.identity(), Arc::clone(&slot.lease))?;

            self.run_lane(scope, work, &mut helpers, || self.slots.must_yield(work.priority));

            Ok::<_, FactQueryError>(())
        }));

        drop(slot);
        work.helpers.fetch_sub(1, Ordering::Relaxed);

        match lane {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                record_scheduler_error(&work.error, work.next.load(Ordering::Relaxed), error);
            }
            Err(panic) => work.record_panic(panic),
        }

        join_helpers(helpers);
    }

    #[cfg(test)]
    pub(crate) fn worker_count(&self) -> usize {
        self.worker_count
    }

    pub(crate) fn current_priority(&self) -> Result<Option<QueryPriority>, FactQueryError> {
        ACTIVE_SCHEDULERS
            .try_with(|active| {
                let active = active.try_borrow().unwrap_or_else(|_| {
                    panic!(
                        "query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                        SchedulerLocalOperation::CurrentPriority,
                        LocalStateFailure::BorrowConflict
                    )
                });

                Ok(active
                    .iter()
                    .rev()
                    .find(|active| active.identity == self.identity() && active.lease.held.load(Ordering::Relaxed))
                    .map(|active| active.lease.priority.current()))
            })
            .unwrap_or_else(|_| {
                panic!(
                    "query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                    SchedulerLocalOperation::CurrentPriority,
                    LocalStateFailure::Unavailable
                )
            })
    }

    pub(crate) fn promote(&self, priority: &QueryPriorityDemand, requested: QueryPriority) {
        priority.promote(requested);
        self.slots.priority_changed();
    }

    fn execute<T>(&self, priority: &QueryPriorityDemand, operation: impl FnOnce() -> T) -> Result<T, FactQueryError> {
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

    fn is_active(&self) -> Result<bool, FactQueryError> {
        ACTIVE_SCHEDULERS
            .try_with(|active| {
                let active = active.try_borrow().unwrap_or_else(|_| {
                    panic!(
                        "query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                        SchedulerLocalOperation::Inspect,
                        LocalStateFailure::BorrowConflict
                    )
                });

                Ok(active
                    .iter()
                    .any(|active| active.identity == self.identity() && active.lease.held.load(Ordering::Relaxed)))
            })
            .unwrap_or_else(|_| {
                panic!(
                    "query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                    SchedulerLocalOperation::Inspect,
                    LocalStateFailure::Unavailable
                )
            })
    }

    fn suspend_current_slot(&self) -> Result<Option<Arc<ExecutionLease>>, FactQueryError> {
        let lease = ACTIVE_SCHEDULERS
            .try_with(|active| {
                let active = active.try_borrow().unwrap_or_else(|_| {
                    panic!(
                        "query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                        SchedulerLocalOperation::Inspect,
                        LocalStateFailure::BorrowConflict
                    )
                });

                Ok::<_, FactQueryError>(
                    active
                        .iter()
                        .rev()
                        .find(|active| active.identity == self.identity() && active.lease.held.load(Ordering::Relaxed))
                        .map(|active| Arc::clone(&active.lease)),
                )
            })
            .unwrap_or_else(|_| {
                panic!(
                    "query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                    SchedulerLocalOperation::Inspect,
                    LocalStateFailure::Unavailable
                )
            })?;

        if let Some(lease) = &lease {
            lease.suspend(&self.slots)?;
        }

        Ok(lease)
    }

    fn identity(&self) -> usize {
        std::ptr::from_ref(self).addr()
    }
}

impl IndexedWork<'_> {
    fn record_panic(&self, panic: Box<dyn Any + Send>) {
        // The owner resumes the first panic once every helper has finished.
        self.panic.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(panic);
    }
}

/// Waits for the threads of helpers that a lane has started.
///
/// Their handles can't just be dropped. That detaches a thread, and glibc then still reads the thread's memory after a
/// thread that ends at the same moment has freed it.
fn join_helpers(helpers: Vec<ScopedJoinHandle<'_, ()>>) {
    for helper in helpers {
        helper.join().unwrap_or_else(|panic| resume_unwind(panic));
    }
}

fn record_scheduler_error(storage: &Mutex<Option<(usize, FactQueryError)>>, item: usize, error: FactQueryError) {
    let mut current = storage.lock().unwrap_or_else(PoisonError::into_inner);

    if current.as_ref().is_none_or(|(current_item, _)| item < *current_item) {
        *current = Some((item, error));
    }
}

fn publish_scheduled_result<T>(slot: &Mutex<Option<T>>, item: usize, value: T) -> Result<(), FactQueryError> {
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

            result.ok_or_else(|| panic!("query runtime WorkerTerminated contract failed: item={:?}", Some(index)))
        })
        .collect()
}

struct ActiveSchedulerGuard {
    identity: usize,
}

impl ActiveSchedulerGuard {
    fn enter(identity: usize, lease: Arc<ExecutionLease>) -> Result<Self, FactQueryError> {
        ACTIVE_SCHEDULERS
            .try_with(|active| {
                let mut active = active.try_borrow_mut().unwrap_or_else(|_| {
                    panic!(
                        "query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                        SchedulerLocalOperation::Enter,
                        LocalStateFailure::BorrowConflict
                    )
                });

                active.push(ActiveScheduler { identity, lease });

                Ok::<_, FactQueryError>(())
            })
            .unwrap_or_else(|_| {
                panic!(
                    "query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                    SchedulerLocalOperation::Enter,
                    LocalStateFailure::Unavailable
                )
            })?;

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

            let matches = active.last().is_some_and(|active| active.identity == self.identity);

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

#[derive(Clone)]
struct ActiveScheduler {
    identity: usize,
    lease: Arc<ExecutionLease>,
}

/// The execution slots that a thread holds, for work that another thread continues while this one waits.
pub(crate) struct HeldSlots(Vec<ActiveScheduler>);

/// Returns the execution slots that the current thread holds.
pub(crate) fn held_slots() -> HeldSlots {
    HeldSlots(scheduler_locals(SchedulerLocalOperation::Inspect, |active| active.clone()))
}

impl HeldSlots {
    /// Runs `operation` on the current thread, which holds these slots while it runs.
    pub(crate) fn run<T>(self, operation: impl FnOnce() -> T) -> T {
        let previous = scheduler_locals(SchedulerLocalOperation::Enter, |active| std::mem::replace(active, self.0));

        let _restore = RestoreHeldSlots(Some(previous));

        operation()
    }
}

struct RestoreHeldSlots(Option<Vec<ActiveScheduler>>);

impl Drop for RestoreHeldSlots {
    fn drop(&mut self) {
        let previous = self.0.take().unwrap_or_default();

        // Restoring may run while a panic unwinds, so it can't fail on its own.
        let _ = ACTIVE_SCHEDULERS.try_with(|active| {
            if let Ok(mut active) = active.try_borrow_mut() {
                *active = previous;
            }
        });
    }
}

fn scheduler_locals<T>(operation: SchedulerLocalOperation, access: impl FnOnce(&mut Vec<ActiveScheduler>) -> T) -> T {
    ACTIVE_SCHEDULERS
        .try_with(|active| {
            let mut active = active.try_borrow_mut().unwrap_or_else(|_| {
                panic!(
                    "query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                    operation,
                    LocalStateFailure::BorrowConflict
                )
            });

            access(&mut active)
        })
        .unwrap_or_else(|_| {
            panic!(
                "query runtime SchedulerLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                operation,
                LocalStateFailure::Unavailable
            )
        })
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, Mutex, mpsc};
    use std::time::Duration;

    use super::{
        ExecutionSlots, FactScheduler, SlotState, collect_scheduled_results, grant_slot, publish_scheduled_result,
        register_waiter, unregister_waiter,
    };
    use crate::fact::{CapacityResource, FactQueryError, FactRuntimeFailure, QueryPriorityDemand};
    use crate::profile::ProfileSession;
    use crate::test_support::profile_context;
    use crate::{CompilationProfileConfiguration, CompilationProfileMode, QueryPriority, WorkerBudget};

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
    fn callers_and_helpers_never_exceed_the_worker_budget() {
        let scheduler = FactScheduler::new(worker_budget(3));
        let active = AtomicUsize::new(0);
        let maximum = AtomicUsize::new(0);
        let arrivals = AtomicUsize::new(0);
        let rendezvous = Barrier::new(3);

        let item = |index: usize| {
            let current = active.fetch_add(1, Ordering::SeqCst) + 1;

            maximum.fetch_max(current, Ordering::SeqCst);

            // The first three items hold their slots together, so every slot is in use at once.
            if arrivals.fetch_add(1, Ordering::SeqCst) < 3 {
                rendezvous.wait();
            }

            active.fetch_sub(1, Ordering::SeqCst);

            index
        };

        std::thread::scope(|scope| {
            let callers = [0, 1].map(|_| {
                scope.spawn(|| {
                    scheduler
                        .run(QueryPriority::Normal, || scheduler.map_indexed(QueryPriority::Normal, 6, item))
                        .expect("caller must get a slot")
                        .expect("caller's indexed work must complete")
                })
            });

            for caller in callers {
                assert_eq!(caller.join().expect("caller must not panic"), (0..6).collect::<Vec<_>>());
            }
        });

        assert_eq!(maximum.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn waves_count_only_workers_that_hold_a_slot() {
        let profile = ProfileSession::new(
            CompilationProfileConfiguration::new(CompilationProfileMode::Summary),
            2,
            profile_context(),
        );

        let scheduler = FactScheduler::with_profile(worker_budget(2), Some(Arc::clone(&profile)));
        let started = AtomicUsize::new(0);
        let suspended = AtomicBool::new(false);

        // The first item releases its slot while it waits. The second item finishes once that
        // happens, so its lane adds a helper on the free slot. The last two items then run on
        // both slots while the first item is still in flight.
        scheduler
            .map_indexed(QueryPriority::Normal, 4, |_| match started.fetch_add(1, Ordering::SeqCst) {
                0 => scheduler
                    .wait_without_slot(|| {
                        suspended.store(true, Ordering::SeqCst);
                        wait_until(|| started.load(Ordering::SeqCst) == 4);
                    })
                    .expect("fixture `wait_without_slot` call must succeed"),
                1 => wait_until(|| suspended.load(Ordering::SeqCst)),
                _ => wait_until(|| started.load(Ordering::SeqCst) == 4),
            })
            .expect("fixture `map_indexed` call must succeed");

        let report = profile.report();

        assert_eq!(report.scheduler.wave_classes.len(), 1);
        assert_eq!(report.scheduler.wave_classes[0].ready_items, 4);
        assert_eq!(report.scheduler.wave_classes[0].active_workers.maximum, 2);
        assert_eq!(report.validate(), Ok(()));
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
                    .recv_timeout(Duration::from_secs(30))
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
                    .recv_timeout(Duration::from_secs(30))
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
                                started_sender.send(()).expect("fixture channel must accept its message");

                                let deadline = std::time::Instant::now() + Duration::from_secs(5);

                                while scheduler.slots.state().expect("fixture `state` call must succeed").active != 1 {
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
                            2 => second_sender.send(()).expect("fixture channel must accept its message"),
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
                                    started_sender.send(()).expect("fixture channel must accept its message");

                                    let deadline = std::time::Instant::now() + Duration::from_secs(5);

                                    while scheduler.slots.state().expect("fixture `state` call must succeed").active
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
                                        .expect("waiting parent must release its slot to the children");
                                }
                                2 => second_sender.send(()).expect("fixture channel must accept its message"),
                                _ => unreachable!(),
                            }

                            index
                        })
                        .expect("fixture `map_indexed` call must succeed")
                })
            })
            .expect("fixture `run` call must succeed")
            .expect("successful fixture query must contain its expected result");

        assert_eq!(results.into_iter().flatten().collect::<Vec<_>>(), vec![0, 1, 2]);

        assert_eq!(scheduler.slots.state().expect("fixture `state` call must succeed").active, 0);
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

                    started_sender.send(()).expect("fixture channel must accept its message");

                    let deadline = std::time::Instant::now() + Duration::from_secs(5);

                    while scheduler.slots.state().expect("fixture `state` call must succeed").active != 1 {
                        assert!(std::time::Instant::now() < deadline);
                        std::thread::yield_now();
                    }

                    panic!("nested child compiler invariant failed");
                })
            })
        }));

        assert!(panic.is_err());

        assert_eq!(scheduler.slots.state().expect("fixture `state` call must succeed").active, 0);

        assert_eq!(
            scheduler
                .run(QueryPriority::Normal, || 42)
                .expect("fixture `run` call must succeed"),
            42
        );
    }

    #[test]
    fn a_helper_leaves_its_slot_to_a_waiting_interactive_request() {
        let scheduler = FactScheduler::new(worker_budget(2));
        let started = AtomicUsize::new(0);
        let served = AtomicBool::new(false);

        std::thread::scope(|scope| {
            scope.spawn(|| {
                wait_until(|| started.load(Ordering::SeqCst) == 2);

                scheduler
                    .run(QueryPriority::Interactive, || served.store(true, Ordering::SeqCst))
                    .expect("interactive request must get a slot");
            });

            // The first two items take both slots. The lane that finishes first belongs to the helper, and the item of
            // the other lane only ends once the request ran.
            let owner = std::thread::current().id();

            scheduler
                .map_indexed(QueryPriority::Normal, 8, |_| {
                    let position = started.fetch_add(1, Ordering::SeqCst);

                    if std::thread::current().id() == owner {
                        wait_until(|| served.load(Ordering::SeqCst));
                    } else if position < 2 {
                        scheduler.slots.wait_until_queued(1, 0);
                    } else {
                        assert!(served.load(Ordering::SeqCst), "the request must run before another item");
                    }
                })
                .expect("ordinary work must complete");
        });

        assert_eq!(started.load(Ordering::SeqCst), 8);
    }

    #[test]
    fn interactive_nested_work_uses_available_workers() {
        let scheduler = FactScheduler::new(worker_budget(3));
        let ready = AtomicUsize::new(0);

        let results = scheduler
            .run(QueryPriority::Interactive, || {
                scheduler.map_indexed(QueryPriority::Interactive, 3, |index| {
                    assert_eq!(
                        scheduler.current_priority().expect("fixture `scheduler` call must succeed"),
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

        assert_eq!(scheduler.slots.state().expect("fixture `state` call must succeed").active, 0);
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

        let panic = catch_unwind(|| publish_scheduled_result(&slot, 7, 42)).expect_err("compiler invariant must panic");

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

    fn wait_until(condition: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);

        while !condition() {
            assert!(
                std::time::Instant::now() < deadline,
                "fixture condition must hold before the deadline"
            );

            std::thread::yield_now();
        }
    }

    fn worker_budget(workers: usize) -> WorkerBudget {
        WorkerBudget::new(workers).unwrap_or_else(|error| panic!("test worker budget must be valid: {error:?}"))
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
