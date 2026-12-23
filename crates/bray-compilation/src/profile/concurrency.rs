use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use bray_profile::ProfileOperation;

// rust-style: allow(global-mutable-state, reason = "a profile span finds the enclosing span of the current thread")
thread_local! {
    static THREAD_STATES: RefCell<Vec<SessionThreadState>> = const { RefCell::new(Vec::new()) };
}

#[derive(Debug)]
pub(super) struct ProfileConcurrency {
    operation_active_workers: Box<[AtomicU64]>,
    operation_maximum_workers: Box<[AtomicU64]>,
    active_workers: AtomicU64,
    maximum_workers: AtomicU64,
}

impl ProfileConcurrency {
    pub(super) fn new() -> Self {
        let operation_active_workers = (0..ProfileOperation::COUNT).map(|_| AtomicU64::new(0)).collect();

        let operation_maximum_workers = (0..ProfileOperation::COUNT).map(|_| AtomicU64::new(0)).collect();

        Self {
            operation_active_workers,
            operation_maximum_workers,
            active_workers: AtomicU64::new(0),
            maximum_workers: AtomicU64::new(0),
        }
    }

    pub(super) fn begin_operation(&self, operation: ProfileOperation) {
        if !self.with_thread_state(|state| state.change_depth(operation, DepthChange::Begin)) {
            return;
        }

        let active = self.operation_active_workers[operation.index()]
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);

        self.operation_maximum_workers[operation.index()].fetch_max(active, Ordering::Relaxed);
    }

    pub(super) fn finish_operation(&self, operation: ProfileOperation) {
        if !self.with_thread_state(|state| state.change_depth(operation, DepthChange::Finish)) {
            return;
        }

        self.operation_active_workers[operation.index()].fetch_sub(1, Ordering::Relaxed);
    }

    pub(super) fn operation_maximum_workers(&self, operation: ProfileOperation) -> u64 {
        self.operation_maximum_workers[operation.index()].load(Ordering::Relaxed)
    }

    /// Counts a scheduler slot that the current thread holds.
    pub(super) fn begin_worker(&self) {
        let active = self.active_workers.fetch_add(1, Ordering::Relaxed).saturating_add(1);

        self.maximum_workers.fetch_max(active, Ordering::Relaxed);

        self.with_thread_state(|state| {
            state.slots += 1;

            if state.slots == 1 {
                state.waves.iter().for_each(|wave| wave.begin());
            }
        });
    }

    pub(super) fn finish_worker(&self) {
        self.with_thread_state(|state| {
            assert!(
                state.slots > 0,
                "a profile worker activity must finish on the thread that began it"
            );

            state.slots -= 1;

            if state.slots == 0 {
                state.waves.iter().for_each(|wave| wave.finish());
            }
        });

        self.active_workers.fetch_sub(1, Ordering::Relaxed);
    }

    pub(super) fn maximum_workers(&self) -> u64 {
        self.maximum_workers.load(Ordering::Relaxed)
    }

    /// Starts an item of `wave` on the current thread.
    ///
    /// The item counts as an active worker of the wave only while its thread holds a slot, so a
    /// waiting item that released its slot leaves room for the worker that took it.
    pub(super) fn begin_wave_item(&self, wave: &Arc<ProfileWaveWorkers>) {
        self.with_thread_state(|state| {
            if state.slots > 0 {
                wave.begin();
            }

            state.waves.push(Arc::clone(wave));
        });
    }

    pub(super) fn finish_wave_item(&self, wave: &Arc<ProfileWaveWorkers>) {
        self.with_thread_state(|state| {
            let entered = state.waves.pop().expect("a wave item must finish on the thread that began it");

            assert!(
                Arc::ptr_eq(&entered, wave),
                "wave items must finish in reverse order of their start"
            );

            if state.slots > 0 {
                wave.finish();
            }
        });
    }

    fn with_thread_state<T>(&self, change: impl FnOnce(&mut SessionThreadState) -> T) -> T {
        let session = std::ptr::from_ref(self).addr();

        THREAD_STATES.with_borrow_mut(|states| {
            let index = states.iter().position(|state| state.session == session).unwrap_or_else(|| {
                states.push(SessionThreadState {
                    session,
                    depths: [0; ProfileOperation::COUNT],
                    slots: 0,
                    waves: Vec::new(),
                });

                states.len() - 1
            });

            let result = change(&mut states[index]);

            if states[index].is_idle() {
                states.swap_remove(index);
            }

            result
        })
    }
}

/// Workers that hold a scheduler slot while they evaluate items of one scheduling wave.
#[derive(Debug, Default)]
pub(super) struct ProfileWaveWorkers {
    active: AtomicU64,
    maximum: AtomicU64,
}

impl ProfileWaveWorkers {
    pub(super) fn maximum(&self) -> u64 {
        self.maximum.load(Ordering::Relaxed)
    }

    fn begin(&self) {
        let active = self.active.fetch_add(1, Ordering::Relaxed).saturating_add(1);

        self.maximum.fetch_max(active, Ordering::Relaxed);
    }

    fn finish(&self) {
        self.active.fetch_sub(1, Ordering::Relaxed);
    }
}

/// What the current thread is measuring. Work that goes on on another thread takes it along, and it comes back when this
/// value is dropped.
#[derive(Debug)]
pub(crate) struct ThreadMeasurements(Mutex<Vec<SessionThreadState>>);

impl ThreadMeasurements {
    pub(crate) fn take() -> Self {
        Self(Mutex::new(THREAD_STATES.take()))
    }

    /// Runs the work that the measurements belong to on another thread, which has none of its own.
    pub(crate) fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        /// Gives the measurements back even when the work panics, because the first thread still has to finish them.
        struct GiveBack<'a>(&'a ThreadMeasurements);

        impl Drop for GiveBack<'_> {
            fn drop(&mut self) {
                self.0.swap();
            }
        }

        self.swap();

        let _give_back = GiveBack(self);

        work()
    }

    fn swap(&self) {
        let mut measurements = self.0.lock().unwrap_or_else(PoisonError::into_inner);

        THREAD_STATES.with_borrow_mut(|states| std::mem::swap(states, &mut measurements));
    }
}

impl Drop for ThreadMeasurements {
    fn drop(&mut self) {
        self.swap();
    }
}

/// Profile state of one thread for one session.
#[derive(Debug)]
struct SessionThreadState {
    session: usize,
    depths: [u64; ProfileOperation::COUNT],
    /// Scheduler slots that the thread holds.
    slots: u64,
    /// Wave items in progress on the thread, innermost last.
    waves: Vec<Arc<ProfileWaveWorkers>>,
}

impl SessionThreadState {
    fn change_depth(&mut self, operation: ProfileOperation, change: DepthChange) -> bool {
        let depth = &mut self.depths[operation.index()];

        match change {
            DepthChange::Begin => {
                let transition = *depth == 0;

                *depth = depth.saturating_add(1);

                transition
            }
            DepthChange::Finish => {
                let transition = *depth == 1;

                *depth = depth.saturating_sub(1);

                transition
            }
        }
    }

    fn is_idle(&self) -> bool {
        self.depths.iter().all(|depth| *depth == 0) && self.slots == 0 && self.waves.is_empty()
    }
}

#[derive(Clone, Copy)]
enum DepthChange {
    Begin,
    Finish,
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};

    use super::{ProfileConcurrency, ThreadMeasurements};
    use bray_profile::ProfileOperation;

    #[test]
    fn nested_operations_count_each_thread_once() {
        let concurrency = ProfileConcurrency::new();

        concurrency.begin_operation(ProfileOperation::QueryEvaluation);
        concurrency.begin_operation(ProfileOperation::QueryEvaluation);

        assert_eq!(concurrency.operation_maximum_workers(ProfileOperation::QueryEvaluation), 1);

        concurrency.finish_operation(ProfileOperation::QueryEvaluation);
        concurrency.finish_operation(ProfileOperation::QueryEvaluation);
    }

    #[test]
    fn work_on_another_thread_goes_on_with_the_same_measurements() {
        let concurrency = ProfileConcurrency::new();

        concurrency.begin_worker();

        let measurements = ThreadMeasurements::take();

        std::thread::scope(|scope| {
            scope.spawn(|| {
                measurements.run(|| {
                    concurrency.finish_worker();
                    concurrency.begin_worker();
                });
            });
        });

        drop(measurements);
        concurrency.finish_worker();

        assert_eq!(concurrency.maximum_workers(), 1);
    }

    #[test]
    fn operation_nesting_keeps_distinct_thread_identities() {
        let concurrency = Arc::new(ProfileConcurrency::new());
        let barrier = Arc::new(Barrier::new(3));

        let threads = (0..2)
            .map(|_| {
                let concurrency = Arc::clone(&concurrency);
                let barrier = Arc::clone(&barrier);

                std::thread::spawn(move || {
                    concurrency.begin_operation(ProfileOperation::QueryEvaluation);
                    barrier.wait();
                    barrier.wait();
                    concurrency.finish_operation(ProfileOperation::QueryEvaluation);
                })
            })
            .collect::<Vec<_>>();

        barrier.wait();

        assert_eq!(concurrency.operation_maximum_workers(ProfileOperation::QueryEvaluation), 2);

        barrier.wait();

        for thread in threads {
            thread.join().unwrap_or_else(|_| panic!("profile worker must finish"));
        }
    }
}
