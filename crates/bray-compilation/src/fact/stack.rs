//! Deep chains of nested evaluations continue on new threads.
//!
//! An evaluation that needs another fact computes it on its own thread, so a chain of nested evaluations grows that
//! thread's stack. How long a chain gets depends on the source, so it can outgrow any default stack, and the main
//! thread's stack differs between platforms. Every fixed number of nested evaluations, the chain therefore continues
//! on a new thread with a large stack while the current thread waits. The step doesn't depend on the stack, so a chain
//! changes threads at the same evaluations on every platform. A deep recursion inside one evaluation does the same.

use std::panic::resume_unwind;

use super::scheduler::held_slots;
use super::task::{capture_evaluations, evaluation_depth, run_with_evaluations};
use super::{FactQueryError, FactRuntimeFailure};

/// How many nested evaluations share one thread's stack.
const EVALUATIONS_PER_STACK: usize = 32;

/// The stack of a thread that continues a chain. It leaves each of its evaluations a megabyte.
const CONTINUATION_STACK_BYTES: usize = 32 * 1024 * 1024;

/// Runs one evaluation, on a new thread when it starts a new step of nested evaluations.
pub(super) fn evaluate_on_bounded_stack<T: Send>(
    operation: impl FnOnce() -> Result<T, FactQueryError> + Send,
) -> Result<T, FactQueryError> {
    if !evaluation_depth()?.is_multiple_of(EVALUATIONS_PER_STACK) {
        return operation();
    }

    continue_on_new_stack(operation)?
}

/// Runs a part of the current evaluation on a new thread with a large stack while the current thread waits. The thread
/// takes the evaluations and execution slots of the current thread, so cycle detection, cancellation and scheduling see
/// one chain. A panic on it continues on the current thread.
pub(crate) fn continue_on_new_stack<T: Send>(operation: impl FnOnce() -> T + Send) -> Result<T, FactQueryError> {
    let evaluations = capture_evaluations()?;
    let slots = held_slots();

    std::thread::scope(|scope| {
        let continuation = std::thread::Builder::new()
            .stack_size(CONTINUATION_STACK_BYTES)
            .spawn_scoped(scope, || slots.run(|| run_with_evaluations(&evaluations, || Ok(operation()))))
            .map_err(|error| {
                let evaluation = evaluations.last().expect("only an evaluation continues on a new stack");

                FactRuntimeFailure::EvaluationStackUnavailable {
                    fact: evaluation.key().clone(),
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

    use super::EVALUATIONS_PER_STACK;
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
