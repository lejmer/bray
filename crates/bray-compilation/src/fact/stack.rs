//! Evaluations run on large stacks, and deep chains of nested evaluations continue on new threads.
//!
//! An evaluation that needs another fact computes it on its own thread, so a chain of nested evaluations grows that
//! thread's stack. An evaluation also grows it when it follows a deep expression. Default stacks are small for that, and
//! the main thread's stack differs between platforms. A chain therefore starts on a thread with a large stack. How long
//! a chain gets depends on the source, so it can outgrow any stack. Every fixed number of nested evaluations, it
//! continues on a new thread with a large stack while the current thread waits. The step doesn't depend on the stack, so
//! a chain changes threads at the same evaluations on every platform. A deep recursion inside one evaluation does the
//! same.

use std::cell::Cell;
use std::panic::resume_unwind;
use std::thread::Builder;

use super::scheduler::held_slots;
use super::task::{capture_evaluations, evaluation_depth, run_with_evaluations};
use super::{FactQueryError, FactRuntimeFailure};
use crate::profile::ThreadMeasurements;

/// How many nested evaluations share one thread's stack.
const EVALUATIONS_PER_STACK: usize = 32;

/// The stack of a thread that evaluates. It leaves each of its evaluations a megabyte.
const EVALUATION_STACK_BYTES: usize = 32 * 1024 * 1024;

// rust-style: allow(global-mutable-state, reason = "how large a stack is belongs to its thread, not to the work on it")
thread_local! {
    static HAS_LARGE_STACK: Cell<bool> = const { Cell::new(false) };
}

/// Prepares a new thread with a large stack. It runs its work with [`on_large_stack`].
pub(super) fn large_stack() -> Builder {
    Builder::new().stack_size(EVALUATION_STACK_BYTES)
}

/// Runs the work of a thread that [`large_stack`] prepared, whose evaluations stay on this thread.
pub(super) fn on_large_stack<T>(work: impl FnOnce() -> T) -> T {
    HAS_LARGE_STACK.set(true);

    work()
}

/// Runs `work` on a new thread with a large stack, where every chain that it starts can stay.
///
/// Without this, each evaluation that a thread with a smaller stack starts gets a new thread of its own.
pub fn with_large_stack<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    let mut work = Some(work);

    let finished = std::thread::scope(|scope| {
        // Without a new thread, the work runs on the current one. A chain that needs a new thread reports why it gets none.
        let thread = large_stack()
            .spawn_scoped(scope, || on_large_stack(|| work.take().map(|work| work())))
            .ok()?;

        thread.join().unwrap_or_else(|panic| resume_unwind(panic))
    });

    finished.unwrap_or_else(|| {
        let work = work.take().expect("work that no thread took is still here");

        work()
    })
}

/// Runs one evaluation, on a new thread when it starts a chain or a new step of nested evaluations.
pub(super) fn evaluate_on_bounded_stack<T: Send>(
    operation: impl FnOnce() -> Result<T, FactQueryError> + Send,
) -> Result<T, FactQueryError> {
    if HAS_LARGE_STACK.get() && !evaluation_depth()?.is_multiple_of(EVALUATIONS_PER_STACK) {
        return operation();
    }

    continue_on_new_stack(operation)?
}

/// Runs a part of the current evaluation on a new thread with a large stack while the current thread waits. The thread
/// takes the evaluations, execution slots and measurements of the current thread, so cycle detection, cancellation,
/// scheduling and profiling see one chain. A panic on it continues on the current thread.
pub(crate) fn continue_on_new_stack<T: Send>(operation: impl FnOnce() -> T + Send) -> Result<T, FactQueryError> {
    let evaluations = capture_evaluations()?;
    let slots = held_slots();
    let measurements = ThreadMeasurements::take();

    std::thread::scope(|scope| {
        let continuation = large_stack()
            .spawn_scoped(scope, || {
                on_large_stack(|| {
                    measurements.run(|| slots.run(|| run_with_evaluations(&evaluations, || Ok(operation()))))
                })
            })
            .map_err(|error| {
                let evaluation = evaluations.last().expect("only an evaluation continues on a new stack");

                FactRuntimeFailure::EvaluationStackUnavailable {
                    fact: evaluation.key().as_ref().clone(),
                    task: evaluation.identity(),
                    cause: error.kind().into(),
                }
            })?;

        continuation.join().unwrap_or_else(|panic| resume_unwind(panic))
    })
}

#[cfg(test)]
mod tests {
    use std::thread::ThreadId;

    use bray_source::SourceId;

    use super::{EVALUATIONS_PER_STACK, with_large_stack};
    use crate::fact::{CancellationToken, CompilationFactKey, FactCell, FactQueryError, FactRuntime};

    /// How the last fact of a chain ends.
    #[derive(Clone, Copy)]
    enum End {
        /// It returns its thread.
        Thread,
        /// It needs the first fact again.
        Cycle,
        /// It cancels the request and then returns its thread.
        Cancel,
    }

    /// Evaluates the fact at `level` of a chain, which needs the fact at the next level.
    fn chain(
        runtime: &FactRuntime,
        cancellation: &CancellationToken,
        cells: &[FactCell<ThreadId>],
        level: usize,
        end: End,
    ) -> Result<ThreadId, FactQueryError> {
        let key = |level: usize| {
            CompilationFactKey::DeclarationChunk(SourceId::new(u32::try_from(level).expect("chain levels fit u32")))
        };

        cells[level]
            .get_or_compute(runtime, key(level), cancellation, || match (level + 1, end) {
                (next, _) if next < cells.len() => chain(runtime, cancellation, cells, next, end),
                (_, End::Cycle) => chain(runtime, cancellation, cells, 0, end),
                (_, End::Cancel) => {
                    cancellation.cancel();

                    Ok(std::thread::current().id())
                }
                (_, End::Thread) => Ok(std::thread::current().id()),
            })
            .copied()
    }

    #[test]
    fn a_chain_starts_on_a_new_thread_and_stays_there() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cells = [FactCell::new(), FactCell::new()];

        let deepest = chain(&runtime, &cancellation, &cells, 0, End::Thread).expect("a finite chain finishes");

        assert_ne!(deepest, std::thread::current().id());

        let cells = [FactCell::new(), FactCell::new()];

        let (deepest, first) = with_large_stack(|| {
            let deepest = chain(&runtime, &cancellation, &cells, 0, End::Thread);

            (deepest.expect("a finite chain finishes"), std::thread::current().id())
        });

        assert_eq!(deepest, first);
    }

    #[test]
    fn deep_chains_of_evaluations_continue_on_another_thread() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cells: Vec<FactCell<ThreadId>> = (0..3 * EVALUATIONS_PER_STACK).map(|_| FactCell::new()).collect();

        let deepest = chain(&runtime, &cancellation, &cells, 0, End::Thread).expect("a finite chain finishes");

        assert_ne!(deepest, std::thread::current().id());
    }

    #[test]
    fn deep_chains_of_evaluations_report_cycles_across_threads() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cells: Vec<FactCell<ThreadId>> = (0..3 * EVALUATIONS_PER_STACK).map(|_| FactCell::new()).collect();

        let Err(FactQueryError::Cycle(cycle)) = chain(&runtime, &cancellation, &cells, 0, End::Cycle) else {
            panic!("a chain back to its first fact is a cycle");
        };

        assert_eq!(cycle.facts().len(), cells.len() + 1);
        assert_eq!(cycle.facts().first(), cycle.facts().last());
    }

    #[test]
    fn deep_chains_of_evaluations_stop_when_cancelled_across_threads() {
        let runtime = FactRuntime::default();
        let cancellation = CancellationToken::new();
        let cells: Vec<FactCell<ThreadId>> = (0..3 * EVALUATIONS_PER_STACK).map(|_| FactCell::new()).collect();

        let result = chain(&runtime, &cancellation, &cells, 0, End::Cancel);

        assert!(matches!(result, Err(FactQueryError::Cancelled)), "{result:?}");
        assert!(cells[0].get().is_none());
    }
}
