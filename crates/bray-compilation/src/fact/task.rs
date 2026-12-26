use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::{Arc, Mutex, MutexGuard};

use super::{
    CompilationFactKey, CompilationInputKey, FactCycle, FactNumber, FactQueryError, FactTaskPhase, InputFingerprint,
    LocalStateFailure, TaskLocalOperation,
};

/// How many of the last dependencies a new one is compared with before the list stores it.
const RECENT_DEPENDENCIES: usize = 8;

// rust-style: allow(global-mutable-state, reason = "a nested query finds the evaluation that the current thread runs")
thread_local! {
    static LOCAL_EVALUATIONS: RefCell<LocalEvaluations> = RefCell::default();
}

/// The evaluations that the current thread nests, each inside the one before it.
#[derive(Default)]
struct LocalEvaluations {
    /// The evaluations that the thread continues from another thread, outermost first.
    continued: Arc<[FactTaskContext]>,
    /// What the thread asked for in the last of `continued`.
    continued_dependencies: RecordedDependencies,
    /// The evaluations that the thread entered since then.
    entered: Vec<LocalEvaluation>,
}

/// One evaluation with what the current thread asked for in it.
struct LocalEvaluation {
    context: FactTaskContext,
    dependencies: RecordedDependencies,
}

impl LocalEvaluations {
    fn contexts(&self) -> impl DoubleEndedIterator<Item = &FactTaskContext> + Clone {
        self.continued
            .iter()
            .chain(self.entered.iter().map(|evaluation| &evaluation.context))
    }

    /// Returns the innermost evaluation.
    fn current(&mut self) -> Option<(&FactTaskContext, &mut RecordedDependencies)> {
        match self.entered.last_mut() {
            Some(evaluation) => Some((&evaluation.context, &mut evaluation.dependencies)),
            None => Some((self.continued.last()?, &mut self.continued_dependencies)),
        }
    }

    /// Returns the innermost evaluation if it belongs to `runtime`.
    fn current_in(&mut self, runtime: RuntimeIdentity) -> Option<(&FactTaskContext, &mut RecordedDependencies)> {
        self.current().filter(|(context, _)| context.data.runtime == runtime)
    }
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
    state: Mutex<FactTaskState>,
}

#[derive(Debug)]
struct FactTaskState {
    phase: FactTaskPhase,
    /// What the threads of the task asked for. Each thread adds its part when it leaves the task.
    dependencies: RecordedDependencies,
}

/// What an evaluation asked for.
#[derive(Debug, Default)]
pub(crate) struct RecordedDependencies {
    pub(crate) facts: Vec<FactNumber>,
    pub(crate) inputs: BTreeMap<CompilationInputKey, InputFingerprint>,
    pub(crate) fixed_inputs: u32,
    pub(crate) frozen_facts: u8,
}

impl RecordedDependencies {
    fn record_fact(&mut self, fact: FactNumber) {
        // An evaluation asks for some facts again and again. Mostly it has just asked for them.
        if self.facts.iter().rev().take(RECENT_DEPENDENCIES).any(|recent| *recent == fact) {
            return;
        }

        self.reserve_facts(1);
        self.facts.push(fact);
    }

    /// Makes room for more facts. The list only grows when it is full of different facts.
    fn reserve_facts(&mut self, additional: usize) {
        if self.facts.capacity() - self.facts.len() < additional {
            remove_duplicates(&mut self.facts);
            self.facts.reserve(self.facts.len().max(8).max(additional));
        }
    }

    fn record_input(&mut self, key: CompilationInputKey, fingerprint: InputFingerprint, context: &FactTaskContext) {
        let input = self.inputs.entry(key);

        if let Entry::Occupied(known) = &input {
            assert_eq!(
                *known.get(),
                fingerprint,
                "input {:?} changed during fact {:?}, task {:?}",
                known.key(),
                context.key(),
                context.identity()
            );
        }

        input.or_insert(fingerprint);
    }

    /// Adds what another thread or a failed evaluation asked for in the evaluation of `context`.
    fn add(&mut self, other: Self, context: &FactTaskContext) {
        if self.facts.is_empty() {
            self.facts = other.facts;
        } else {
            self.reserve_facts(other.facts.len());
            self.facts.extend(other.facts);
        }

        for (key, fingerprint) in other.inputs {
            self.record_input(key, fingerprint, context);
        }

        self.fixed_inputs |= other.fixed_inputs;
        self.frozen_facts |= other.frozen_facts;
    }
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
                state: Mutex::new(FactTaskState {
                    phase: FactTaskPhase::Recording,
                    dependencies: RecordedDependencies::default(),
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

    /// Ends the task and returns what it asked for.
    pub(crate) fn finish(&self) -> RecordedDependencies {
        let mut state = self.recording_state();

        state.phase = FactTaskPhase::Finished;

        let mut dependencies = std::mem::take(&mut state.dependencies);

        remove_duplicates(&mut dependencies.facts);

        dependencies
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

        drop(state);

        if !was_recording || std::thread::panicking() {
            return;
        }

        // Cleanup cannot return a task-local failure.
        let _ = local_evaluations(TaskLocalOperation::Current, |active| {
            let requester = active
                .current_in(self.data.runtime)
                .filter(|(context, _)| !Arc::ptr_eq(&context.data, &self.data));

            if let Some((requester, recorded)) = requester {
                recorded.add(dependencies, requester);
            }

            Ok(())
        });
    }

    /// Adds what the current thread asked for in this task.
    fn add_dependencies(&self, dependencies: RecordedDependencies) {
        // A task that a panic ends has no use for them.
        if std::thread::panicking() {
            return;
        }

        self.recording_state().dependencies.add(dependencies, self);
    }

    pub(crate) fn run<T>(&self, operation: impl FnOnce() -> Result<T, FactQueryError>) -> Result<T, FactQueryError> {
        local_evaluations(TaskLocalOperation::Enter, |active| {
            active.entered.push(LocalEvaluation {
                // The threads of a task share its state.
                context: self.clone(),
                dependencies: RecordedDependencies::default(),
            });

            Ok(())
        })?;

        let _guard = LocalTaskGuard { context: self };

        operation()
    }

    /// Returns the state of a task that has not ended.
    fn recording_state(&self) -> MutexGuard<'_, FactTaskState> {
        let state = self.data.state.lock().unwrap_or_else(|_| {
            panic!(
                "query runtime SynchronizationPoisoned contract failed: component={:?}, fact={:?}, task={:?}",
                super::SynchronizationComponent::TaskDependencies,
                self.key(),
                self.identity()
            )
        });

        assert!(
            state.phase == FactTaskPhase::Recording,
            "query runtime InvalidTaskState contract failed: actual={:?}, task={:?}, fact={:?}",
            state.phase,
            self.identity(),
            self.key()
        );

        state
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
        if active.current_in(runtime).is_none() {
            return Ok(None);
        }

        Ok(task_cycle(active.contexts(), runtime, cycle_key))
    })
}

pub(crate) fn record_completed_request(
    runtime: RuntimeIdentity,
    fact: impl FnOnce() -> Result<FactNumber, FactQueryError>,
) -> Result<(), FactQueryError> {
    local_evaluations(TaskLocalOperation::Current, |active| {
        if let Some((_, recorded)) = active.current_in(runtime) {
            recorded.record_fact(fact()?);
        }

        Ok(())
    })
}

pub(crate) fn record_input(
    runtime: RuntimeIdentity,
    key: &CompilationInputKey,
    fingerprint: Option<InputFingerprint>,
) -> Result<(), FactQueryError> {
    local_evaluations(TaskLocalOperation::Current, |active| {
        let Some((context, recorded)) = active.current_in(runtime) else {
            return Ok(());
        };

        if let Some(bit) = key.fixed_bit() {
            recorded.fixed_inputs |= bit;

            return Ok(());
        }

        let fingerprint = fingerprint.unwrap_or_else(|| {
            panic!(
                "input {key:?} has no fingerprint for fact {:?}, task {:?}",
                context.key(),
                context.identity()
            )
        });

        // The record of the evaluation owns its inputs.
        recorded.record_input(key.clone(), fingerprint, context);

        Ok(())
    })
}

pub(crate) fn record_frozen_fact(runtime: RuntimeIdentity, bit: u8) -> Result<(), FactQueryError> {
    local_evaluations(TaskLocalOperation::Current, |active| {
        if let Some((_, recorded)) = active.current_in(runtime) {
            recorded.frozen_facts |= bit;
        }

        Ok(())
    })
}

pub(crate) fn current_context(runtime: RuntimeIdentity) -> Result<Option<FactTaskContext>, FactQueryError> {
    local_evaluations(TaskLocalOperation::Current, |active| {
        let Some((context, _)) = active.current() else {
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

/// Returns the evaluations that the current thread nests, outermost first, for another thread to continue.
pub(crate) fn capture_evaluations() -> Result<Arc<[FactTaskContext]>, FactQueryError> {
    local_evaluations(TaskLocalOperation::Capture, |active| {
        if active.entered.is_empty() {
            return Ok(Arc::clone(&active.continued));
        }

        // The threads of a task share its state.
        Ok(active.contexts().cloned().collect())
    })
}

/// Runs a part of the last of `evaluations` on the current thread.
pub(crate) fn run_with_evaluations<T>(
    evaluations: &Arc<[FactTaskContext]>,
    operation: impl FnOnce() -> Result<T, FactQueryError>,
) -> Result<T, FactQueryError> {
    let previous = local_evaluations(TaskLocalOperation::Replace, |active| {
        Ok(std::mem::replace(
            active,
            LocalEvaluations {
                continued: Arc::clone(evaluations),
                ..LocalEvaluations::default()
            },
        ))
    })?;

    let _guard = LocalEvaluationStackGuard { previous: Some(previous) };

    operation()
}

/// Returns how many evaluations the current thread nests, including the ones that it continues from other threads.
pub(crate) fn evaluation_depth() -> Result<usize, FactQueryError> {
    local_evaluations(TaskLocalOperation::Inspect, |active| {
        Ok(active.continued.len() + active.entered.len())
    })
}

/// Returns what `select` picks from the facts that the current task is evaluating, outermost first.
pub(crate) fn active_facts<T>(
    runtime: RuntimeIdentity,
    mut select: impl FnMut(&CompilationFactKey) -> Option<T>,
) -> Result<Vec<T>, FactQueryError> {
    local_evaluations(TaskLocalOperation::Inspect, |active| {
        Ok(active
            .contexts()
            .filter(|context| context.data.runtime == runtime)
            .filter_map(|context| select(&context.data.key))
            .collect())
    })
}

fn local_evaluations<T>(
    operation_kind: TaskLocalOperation,
    operation: impl FnOnce(&mut LocalEvaluations) -> Result<T, FactQueryError>,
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

fn task_cycle<'context>(
    active: impl Iterator<Item = &'context FactTaskContext>,
    runtime: RuntimeIdentity,
    key: &'context CompilationFactKey,
) -> Option<(FactCycle, Arc<CompilationFactKey>)> {
    let mut contexts = active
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
        let left = local_evaluations(TaskLocalOperation::Enter, |active| {
            Ok(active
                .entered
                .pop_if(|evaluation| Arc::ptr_eq(&evaluation.context.data, &self.context.data)))
        });

        if let Ok(Some(evaluation)) = left {
            self.context.add_dependencies(evaluation.dependencies);
        }
    }
}

struct LocalEvaluationStackGuard {
    previous: Option<LocalEvaluations>,
}

impl Drop for LocalEvaluationStackGuard {
    fn drop(&mut self) {
        let Some(previous) = self.previous.take() else {
            return;
        };

        // Guard cleanup cannot return a task-local failure while restoring the previous worker.
        let left = local_evaluations(TaskLocalOperation::Replace, |active| Ok(std::mem::replace(active, previous)));

        if let Ok(LocalEvaluations { continued, continued_dependencies, .. }) = left
            && let Some(context) = continued.last()
        {
            context.add_dependencies(continued_dependencies);
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_source::SourceId;

    use super::{
        FactTaskContext, FactTaskIdentity, RuntimeIdentity, capture_evaluations, current_context, record_frozen_fact,
        record_input, run_with_evaluations,
    };
    use crate::fact::fingerprint::fingerprint;
    use crate::fact::{CompilationFactKey, CompilationInputKey};

    #[test]
    fn tasks_finish_once() {
        let fact = CompilationFactKey::DeclarationTable;

        let context = FactTaskContext::with_cycle_key(RuntimeIdentity(1), FactTaskIdentity(2), fact.into(), None);

        context.finish();

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| context.finish()))
            .err()
            .expect("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("InvalidTaskState"));
    }

    #[test]
    fn threads_cannot_leave_a_finished_task() {
        let runtime = RuntimeIdentity(9);
        let fact = CompilationFactKey::DeclarationTable;
        let context = FactTaskContext::with_cycle_key(runtime, FactTaskIdentity(10), fact.into(), None);

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            context.run(|| {
                record_frozen_fact(runtime, 1)?;
                context.finish();

                Ok(())
            })
        }))
        .err()
        .expect("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("InvalidTaskState"));
        assert!(message.contains("Finished"));
        assert!(message.contains("DeclarationTable"));
    }

    #[test]
    fn a_task_depends_on_what_each_of_its_threads_asked_for() {
        let runtime = RuntimeIdentity(11);
        let fact = CompilationFactKey::CheckDiagnostics;
        let context = FactTaskContext::with_cycle_key(runtime, FactTaskIdentity(12), fact.into(), None);

        context
            .run(|| {
                record_frozen_fact(runtime, 1)?;

                let evaluations = capture_evaluations()?;

                std::thread::scope(|scope| {
                    for bit in [2, 4] {
                        let evaluations = &evaluations;

                        scope.spawn(move || run_with_evaluations(evaluations, || record_frozen_fact(runtime, bit)));
                    }
                });

                record_frozen_fact(runtime, 8)
            })
            .expect("the task has no failure");

        let dependencies = context.finish();

        assert_eq!(dependencies.frozen_facts, 15);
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

        let record = |fingerprint| context.run(|| record_input(RuntimeIdentity(6), &input, Some(fingerprint)));

        record(first).expect("the first request of an input succeeds");
        record(first).expect("the same input can be asked for again");

        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| record(changed))).is_err());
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
