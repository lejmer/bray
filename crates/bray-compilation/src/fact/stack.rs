//! Deep chains of nested evaluations continue on new threads.
//!
//! An evaluation that needs another fact computes it on its own thread, so a chain of nested evaluations grows that
//! thread's stack. A search that nests until the semantic recursion limit can outgrow any default stack, and the main
//! thread's stack differs between platforms. Every fixed number of nested evaluations, the chain therefore continues
//! on a new thread with a large stack while the current thread waits. The step doesn't depend on the stack, so a chain
//! changes threads at the same evaluations on every platform.

use std::panic::resume_unwind;

use super::scheduler::held_slots;
use super::task::{capture_evaluations, evaluation_depth, run_with_evaluations};
use super::{CompilationFactKey, FactQueryError, FactRuntimeFailure, FactTaskIdentity};

/// How many nested evaluations share one thread's stack.
const EVALUATIONS_PER_STACK: usize = 32;

/// The stack of a thread that continues a chain. It leaves each of its evaluations a megabyte.
const CONTINUATION_STACK_BYTES: usize = 32 * 1024 * 1024;

/// Runs the evaluation of `fact`, on a new thread when it starts a new step of nested evaluations. The thread takes the
/// evaluations and execution slots of the current thread, so cycle detection, cancellation and scheduling see one
/// chain. A panic on it continues on the current thread.
pub(super) fn evaluate_on_bounded_stack<T: Send>(
    fact: &CompilationFactKey,
    task: FactTaskIdentity,
    operation: impl FnOnce() -> Result<T, FactQueryError> + Send,
) -> Result<T, FactQueryError> {
    if !evaluation_depth()?.is_multiple_of(EVALUATIONS_PER_STACK) {
        return operation();
    }

    let evaluations = capture_evaluations()?;
    let slots = held_slots();

    std::thread::scope(|scope| {
        let continuation = std::thread::Builder::new()
            .stack_size(CONTINUATION_STACK_BYTES)
            .spawn_scoped(scope, || slots.run(|| run_with_evaluations(&evaluations, operation)))
            .map_err(|error| FactRuntimeFailure::EvaluationStackUnavailable {
                fact: fact.clone(),
                task,
                cause: error.kind().into(),
            })?;

        continuation.join().unwrap_or_else(|panic| resume_unwind(panic))
    })
}

