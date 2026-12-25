use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use super::{
    CompilationFactKey, CompilationInputKey, FactCycle, FactNumber, FactQueryError, FactTaskPhase, InputFingerprint,
    LocalStateFailure, TaskLocalOperation, TaskOperation,
};

/// How many of the last dependencies a new one is compared with before the list stores it.
const RECENT_DEPENDENCIES: usize = 8;

// rust-style: allow(global-mutable-state, reason = "a nested query finds the evaluation that the current thread runs")
thread_local! {
    static LOCAL_EVALUATIONS: RefCell<Vec<FactTaskContext>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Debug)]
pub(crate) struct FactTaskContext {
    data: Arc<FactTaskData>,
}

#[derive(Debug)]
struct FactTaskData {
    runtime: RuntimeIdentity,
    identity: FactTaskIdentity,
    key: Arc<CompilationFactKey>,
    cycle_key: Option<CompilationFactKey>,
    fixed_inputs: AtomicU32,
    frozen_facts: AtomicU8,
    state: Mutex<FactTaskState>,
}

#[derive(Debug)]
struct FactTaskState {
    phase: FactTaskPhase,
    dependencies: Vec<FactNumber>,
    inputs: BTreeMap<CompilationInputKey, InputFingerprint>,
}

pub(crate) struct RecordedDependencies {
    pub(crate) facts: Vec<FactNumber>,
    pub(crate) inputs: BTreeMap<CompilationInputKey, InputFingerprint>,
    pub(crate) fixed_inputs: u32,
    pub(crate) frozen_facts: u8,
}

impl FactTaskContext {
    pub(crate) fn with_cycle_key(
        runtime: RuntimeIdentity,
        identity: FactTaskIdentity,
        key: Arc<CompilationFactKey>,
        cycle_key: Option<CompilationFactKey>,
    ) -> Self {
        Self {
            data: Arc::new(FactTaskData {
                runtime,
                identity,
                key,
                cycle_key,
                fixed_inputs: AtomicU32::new(0),
                frozen_facts: AtomicU8::new(0),
                state: Mutex::new(FactTaskState {
                    phase: FactTaskPhase::Recording,
                    dependencies: Vec::new(),
                    inputs: BTreeMap::new(),
                }),
            }),
        }
    }

    pub(crate) fn key(&self) -> &Arc<CompilationFactKey> {
        &self.data.key
    }

    fn cycle_key(&self) -> &CompilationFactKey {
        self.data.cycle_key.as_ref().unwrap_or(&self.data.key)
    }

    pub(crate) fn identity(&self) -> FactTaskIdentity {
        self.data.identity
    }

    pub(crate) fn finish(&self) -> Result<RecordedDependencies, FactQueryError> {
        let mut state = self.state();

        if state.phase != FactTaskPhase::Recording {
            return Err(self.invalid_state(TaskOperation::Finish, state.phase));
        }

        state.phase = FactTaskPhase::Finished;

        remove_duplicates(&mut state.dependencies);

        Ok(RecordedDependencies {
            facts: std::mem::take(&mut state.dependencies),
            inputs: std::mem::take(&mut state.inputs),
            fixed_inputs: self.data.fixed_inputs.load(Ordering::Acquire),
            frozen_facts: self.data.frozen_facts.load(Ordering::Acquire),
        })
    }

    /// Ends the task without a value. The evaluation that asked for it takes over what it depends on, because it may
    /// recover from the failure and then depends on the same.
    pub(crate) fn discard(&self) {
        // Preserve an existing unwind if task cleanup also encounters poisoned state.
        let Ok(mut state) = self.data.state.lock() else {
            assert!(std::thread::panicking(), "query guard state must remain unpoisoned");

            return;
        };

        let was_recording = state.phase == FactTaskPhase::Recording;

        state.phase = FactTaskPhase::Discarded;

        let dependencies = std::mem::take(&mut state.dependencies);
        let inputs = std::mem::take(&mut state.inputs);

        drop(state);

        if !was_recording || std::thread::panicking() {
            return;
        }

        // Cleanup cannot return a task-local failure.
        let _ = local_evaluations(TaskLocalOperation::Current, |active| {
            let requester = active
                .last()
                .filter(|context| context.data.runtime == self.data.runtime && !Arc::ptr_eq(&context.data, &self.data));

            if let Some(requester) = requester {
                requester.take_over(dependencies, inputs, &self.data);
            }

            Ok(())
        });
    }

    fn take_over(
        &self,
        dependencies: Vec<FactNumber>,
        inputs: BTreeMap<CompilationInputKey, InputFingerprint>,
        failed: &FactTaskData,
    ) {
        let mut state = self.state();

        if state.phase != FactTaskPhase::Recording {
            return;
        }

        state.dependencies.extend(dependencies);
        state.inputs.extend(inputs);

        self.data
            .fixed_inputs
            .fetch_or(failed.fixed_inputs.load(Ordering::Acquire), Ordering::AcqRel);

        self.data
            .frozen_facts
            .fetch_or(failed.frozen_facts.load(Ordering::Acquire), Ordering::AcqRel);
    }

    pub(crate) fn run<T>(&self, operation: impl FnOnce() -> Result<T, FactQueryError>) -> Result<T, FactQueryError> {
        local_evaluations(TaskLocalOperation::Enter, |active| {
            // Worker-local stacks share the task state while retaining independent stack storage.
            active.push(self.clone());

            Ok(())
        })?;

        let _guard = LocalTaskGuard { context: self };

        operation()
    }

    fn record(&self, fact: FactNumber) -> Result<(), FactQueryError> {
        let mut state = self.state();

        if state.phase != FactTaskPhase::Recording {
            return Err(self.invalid_state(TaskOperation::RecordFact, state.phase));
        }

        let dependencies = &mut state.dependencies;

        // An evaluation asks for some facts again and again. Mostly it has just asked for them.
        if dependencies
            .iter()
            .rev()
            .take(RECENT_DEPENDENCIES)
            .any(|recent| *recent == fact)
        {
            return Ok(());
        }

        // The list only grows when it is full of different facts.
        if dependencies.len() == dependencies.capacity() {
            remove_duplicates(dependencies);
            dependencies.reserve(dependencies.len().max(8));
        }

        dependencies.push(fact);

        Ok(())
    }

    fn record_input(&self, key: &CompilationInputKey, fingerprint: InputFingerprint) -> Result<(), FactQueryError> {
        let mut state = self.state();

        if state.phase != FactTaskPhase::Recording {
            return Err(self.invalid_state(TaskOperation::RecordInput, state.phase));
        }

        if let Some(previous) = state.inputs.insert(key.clone(), fingerprint) {
            assert_eq!(
                previous,
                fingerprint,
                "input {key:?} changed during fact {:?}, task {:?}",
                self.key(),
                self.identity()
            );
        }

        Ok(())
    }

    fn record_fixed_input(&self, bit: u32) -> Result<(), FactQueryError> {
        // The threads of an evaluation ask for the same few again and again, so most requests need no lock.
        if self.data.fixed_inputs.load(Ordering::Acquire) & bit != 0 {
            return Ok(());
        }

        let state = self.state();

        if state.phase != FactTaskPhase::Recording {
            return Err(self.invalid_state(TaskOperation::RecordFixedInput, state.phase));
        }

        self.data.fixed_inputs.fetch_or(bit, Ordering::AcqRel);

        Ok(())
    }

    fn record_frozen_fact(&self, bit: u8) -> Result<(), FactQueryError> {
        // The threads of an evaluation ask for the same few again and again, so most requests need no lock.
        if self.data.frozen_facts.load(Ordering::Acquire) & bit != 0 {
            return Ok(());
        }

        let state = self.state();

        if state.phase != FactTaskPhase::Recording {
            return Err(self.invalid_state(TaskOperation::RecordFrozenFact, state.phase));
        }

        self.data.frozen_facts.fetch_or(bit, Ordering::AcqRel);

        Ok(())
    }

    fn state(&self) -> std::sync::MutexGuard<'_, FactTaskState> {
        self.data.state.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}, fact={:?}, task={:?}",
                super::SynchronizationComponent::TaskDependencies,
                Some(self.key()),
                Some(self.identity())
            )
        })
    }

    fn invalid_state(&self, operation: TaskOperation, actual: FactTaskPhase) -> FactQueryError {
        panic!(
            "query runtime InvalidTaskState contract failed: operation={:?}, expected={:?}, actual={:?}, task={:?}, fact={:?}",
            operation,
            FactTaskPhase::Recording,
            actual,
            self.identity(),
            self.key()
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct RuntimeIdentity(pub(crate) usize);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct FactTaskIdentity(pub(crate) u64);

/// Returns the cycle that a request for `cycle_key` closes, and the fact on the active evaluations that it leads back to.
pub(crate) fn request_cycle(
    runtime: RuntimeIdentity,
    cycle_key: &CompilationFactKey,
) -> Result<Option<(FactCycle, Arc<CompilationFactKey>)>, FactQueryError> {
    local_evaluations(TaskLocalOperation::Cycle, |active| {
        let is_current = active.last().is_some_and(|context| context.data.runtime == runtime);

        Ok(is_current.then(|| task_cycle(active, runtime, cycle_key)).flatten())
    })
}

pub(crate) fn record_completed_request(
    runtime: RuntimeIdentity,
    fact: impl FnOnce() -> Result<FactNumber, FactQueryError>,
) -> Result<(), FactQueryError> {
    local_evaluations(TaskLocalOperation::Current, |active| {
        let Some(context) = active.last() else {
            return Ok(());
        };

        if context.data.runtime != runtime {
            return Ok(());
        }

        context.record(fact()?)
    })
}

pub(crate) fn record_input(
    runtime: RuntimeIdentity,
    key: &CompilationInputKey,
    fingerprint: Option<InputFingerprint>,
) -> Result<(), FactQueryError> {
    local_evaluations(TaskLocalOperation::Current, |active| {
        let Some(context) = active.last() else {
            return Ok(());
        };

        if context.data.runtime != runtime {
            return Ok(());
        }

        if let Some(bit) = key.fixed_bit() {
            return context.record_fixed_input(bit);
        }

        let fingerprint = fingerprint.unwrap_or_else(|| {
            panic!(
                "input {key:?} has no fingerprint for fact {:?}, task {:?}",
                context.key(),
                context.identity()
            )
        });

        context.record_input(key, fingerprint)
    })
}

pub(crate) fn record_frozen_fact(runtime: RuntimeIdentity, bit: u8) -> Result<(), FactQueryError> {
    local_evaluations(TaskLocalOperation::Current, |active| {
        let Some(context) = active.last() else {
            return Ok(());
        };

        if context.data.runtime == runtime {
            context.record_frozen_fact(bit)?;
        }

        Ok(())
    })
}

pub(crate) fn current_context(runtime: RuntimeIdentity) -> Result<Option<FactTaskContext>, FactQueryError> {
    local_evaluations(TaskLocalOperation::Current, |active| {
        let Some(context) = active.last() else {
            return Ok(None);
        };

        if context.data.runtime != runtime {
            panic!(
                "query runtime InvalidTaskContext contract failed: expected_runtime={:?}, actual_runtime={:?}, task={:?}, fact={:?}",
                runtime,
                context.data.runtime,
                context.identity(),
                context.key()
            );
        }

        // Scoped workers share dependency state without sharing their local context stacks.
        Ok(Some(context.clone()))
    })
}

pub(crate) fn capture_evaluations() -> Result<Vec<FactTaskContext>, FactQueryError> {
    // Scheduled jobs need independent stack storage while sharing each task's Arc-backed state.
    local_evaluations(TaskLocalOperation::Capture, |active| Ok(active.clone()))
}

pub(crate) fn run_with_evaluations<T>(
    evaluations: &[FactTaskContext],
    operation: impl FnOnce() -> Result<T, FactQueryError>,
) -> Result<T, FactQueryError> {
    // Each worker owns its local stack while retaining the caller's Arc-backed task contexts.
    let previous = local_evaluations(TaskLocalOperation::Replace, |active| {
        Ok(std::mem::replace(active, evaluations.to_vec()))
    })?;

    let _guard = LocalEvaluationStackGuard { previous: Some(previous) };

    operation()
}

/// Returns how many evaluations the current thread nests, including the ones that it continues from other threads.
pub(crate) fn evaluation_depth() -> Result<usize, FactQueryError> {
    local_evaluations(TaskLocalOperation::Inspect, |active| Ok(active.len()))
}

/// Returns what `select` picks from the facts that the current task is evaluating, outermost first.
pub(crate) fn active_facts<T>(
    runtime: RuntimeIdentity,
    mut select: impl FnMut(&CompilationFactKey) -> Option<T>,
) -> Result<Vec<T>, FactQueryError> {
    local_evaluations(TaskLocalOperation::Inspect, |active| {
        Ok(active
            .iter()
            .filter(|context| context.data.runtime == runtime)
            .filter_map(|context| select(&context.data.key))
            .collect())
    })
}

fn local_evaluations<T>(
    operation_kind: TaskLocalOperation,
    operation: impl FnOnce(&mut Vec<FactTaskContext>) -> Result<T, FactQueryError>,
) -> Result<T, FactQueryError> {
    LOCAL_EVALUATIONS
        .try_with(|active| {
            let mut active = active.try_borrow_mut().unwrap_or_else(|_| {
                panic!(
                    "query runtime TaskLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                    operation_kind,
                    LocalStateFailure::BorrowConflict
                )
            });

            operation(&mut active)
        })
        .unwrap_or_else(|_| {
            panic!(
                "query runtime TaskLocalStateUnavailable contract failed: operation={:?}, cause={:?}",
                operation_kind,
                LocalStateFailure::Unavailable
            )
        })
}

fn task_cycle(
    active: &[FactTaskContext],
    runtime: RuntimeIdentity,
    key: &CompilationFactKey,
) -> Option<(FactCycle, Arc<CompilationFactKey>)> {
    let mut contexts = active
        .iter()
        .filter(|context| context.data.runtime == runtime)
        .skip_while(|context| context.cycle_key() != key)
        .peekable();

    let first = Arc::clone(contexts.peek()?.key());

    // Cycle reporting owns its path after the task-local stack is released.
    let facts = contexts
        .map(FactTaskContext::cycle_key)
        .chain([key])
        .cloned()
        .collect::<Box<[_]>>();

    Some((FactCycle::new(facts), first))
}

fn remove_duplicates(facts: &mut Vec<FactNumber>) {
    facts.sort_unstable();
    facts.dedup();
}

struct LocalTaskGuard<'a> {
    context: &'a FactTaskContext,
}

impl Drop for LocalTaskGuard<'_> {
    fn drop(&mut self) {
        // Guard cleanup cannot return a task-local failure while unwinding the operation.
        let _ = local_evaluations(TaskLocalOperation::Enter, |active| {
            if active
                .last()
                .is_some_and(|context| Arc::ptr_eq(&context.data, &self.context.data))
            {
                active.pop();
            }

            Ok(())
        });
    }
}

struct LocalEvaluationStackGuard {
    previous: Option<Vec<FactTaskContext>>,
}

impl Drop for LocalEvaluationStackGuard {
    fn drop(&mut self) {
        let Some(previous) = self.previous.take() else {
            return;
        };

        // Guard cleanup cannot return a task-local failure while restoring the previous worker.
        let _ = local_evaluations(TaskLocalOperation::Replace, |active| {
            *active = previous;

            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use bray_source::SourceId;

    use super::{FactTaskContext, FactTaskIdentity, RuntimeIdentity, current_context, record_input};
    use crate::fact::fingerprint::fingerprint;
    use crate::fact::{CompilationFactKey, CompilationInputKey, TaskOperation};

    #[test]
    fn finished_tasks_report_the_exact_phase_and_operation() {
        let fact = CompilationFactKey::DeclarationTable;

        let context = FactTaskContext::with_cycle_key(RuntimeIdentity(1), FactTaskIdentity(2), fact.into(), None);

        context
            .finish()
            .unwrap_or_else(|error| panic!("task should finish once: {error:?}"));

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| context.finish()))
            .err()
            .expect("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("InvalidTaskState"));
    }

    #[test]
    fn finished_tasks_reject_fixed_and_frozen_dependency_recording() {
        for operation in [
            TaskOperation::RecordFixedInput,
            TaskOperation::RecordFrozenFact,
        ] {
            let context = FactTaskContext::with_cycle_key(
                RuntimeIdentity(9),
                FactTaskIdentity(10),
                CompilationFactKey::DeclarationTable.into(),
                None,
            );

            context.finish().expect("fixture operation must finish successfully");

            let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match operation {
                TaskOperation::RecordFixedInput => context.record_fixed_input(1),
                TaskOperation::RecordFrozenFact => context.record_frozen_fact(1),
                _ => unreachable!(),
            }))
            .expect_err("compiler invariant must panic");

            let message = bray_testing::panic_payload_text(panic.as_ref());

            assert!(message.contains(&format!("{operation:?}")));
            assert!(message.contains("Finished"));
            assert!(message.contains("DeclarationTable"));
        }
    }

    #[test]
    fn foreign_current_context_retains_both_runtime_identities() {
        let fact = CompilationFactKey::SyntaxTree;

        let context = FactTaskContext::with_cycle_key(RuntimeIdentity(3), FactTaskIdentity(4), fact.into(), None);

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            context.run(|| current_context(RuntimeIdentity(5)).map(|_| ()))
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("InvalidTaskContext"));
    }

    #[test]
    fn repeated_input_fingerprints_must_be_stable() {
        let fact = CompilationFactKey::CheckDiagnostics;
        let input = CompilationInputKey::Source(SourceId::new(7));

        let context =
            FactTaskContext::with_cycle_key(RuntimeIdentity(6), FactTaskIdentity(8), fact.clone().into(), None);

        let first = fingerprint(&input, &1_u8);
        let changed = fingerprint(&input, &2_u8);

        context
            .record_input(&input, first)
            .expect("fixture `record_input` call must succeed");

        context
            .record_input(&input, first)
            .expect("fixture `record_input` call must succeed");

        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { context.record_input(&input, changed) }))
                .is_err()
        );
    }

    #[test]
    fn missing_input_fingerprints_retain_task_and_input_identity() {
        let fact = CompilationFactKey::CheckDiagnostics;
        let input = CompilationInputKey::Source(SourceId::new(7));

        let context = FactTaskContext::with_cycle_key(RuntimeIdentity(6), FactTaskIdentity(8), fact.into(), None);

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            context.run(|| record_input(RuntimeIdentity(6), &input, None))
        }))
        .expect_err("missing input identity is a compiler invariant");

        let message = panic.downcast_ref::<String>().expect("contextual panic has a message");

        assert!(message.contains("CheckDiagnostics"));
        assert!(message.contains("Source"));
        assert!(message.contains("7"));
        assert!(message.contains("FactTaskIdentity(8)"));
    }
}
