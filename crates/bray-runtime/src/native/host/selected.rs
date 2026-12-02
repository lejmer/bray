use std::cell::RefCell;
use std::io;
use std::mem::ManuallyDrop;

use bray_runtime_abi::{
    NativePanicPrimary, NativeRunOutcome, NativeRunState, NativeRuntimeConfiguration,
    NativeRuntimeStatus,
};

use crate::RootCancellationHandle;
use crate::context::{TaskOutput, with_task_output};

// Context contents belong to explicit scopes and runtime retirement. The slot itself
// remains available to native TLS callbacks regardless of Rust destructor order.
thread_local! {
    static CALLBACKS: ManuallyDrop<RefCell<Option<Selection>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

pub(in crate::native) fn initialize_thread_context() {
    CALLBACKS.with(|_| {});
}

struct Selection {
    callbacks: NativeHostCallbacks,
    bridge: Option<super::super::bridge::Scope>,
}

/// Test-host integration selected explicitly by the native test adapter.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct NativeHostCallbacks {
    active: fn() -> bool,
    output: fn() -> TaskOutput,
    register_timeout: fn(RootCancellationHandle),
    record_outcome: fn(&NativeRunOutcome),
    record_report: fn(
        &NativePanicPrimary,
        Option<bray_runtime_abi::NativeTypeIdentity>,
    ) -> NativeRuntimeStatus,
    record_returned_error: fn() -> NativeRuntimeStatus,
    record_cleanup_failure: fn(usize),
    finish: fn() -> io::Result<()>,
}

impl NativeHostCallbacks {
    /// Creates the complete test-host callback boundary.
    #[expect(
        clippy::too_many_arguments,
        reason = "each callback represents a distinct native host lifecycle operation"
    )]
    pub const fn new(
        active: fn() -> bool,
        output: fn() -> TaskOutput,
        register_timeout: fn(RootCancellationHandle),
        record_outcome: fn(&NativeRunOutcome),
        record_report: fn(
            &NativePanicPrimary,
            Option<bray_runtime_abi::NativeTypeIdentity>,
        ) -> NativeRuntimeStatus,
        record_returned_error: fn() -> NativeRuntimeStatus,
        record_cleanup_failure: fn(usize),
        finish: fn() -> io::Result<()>,
    ) -> Self {
        Self {
            active,
            output,
            register_timeout,
            record_outcome,
            record_report,
            record_returned_error,
            record_cleanup_failure,
            finish,
        }
    }
}

/// Adds the native task callbacks to the execution a generated test host forms.
/// Each admitted task then carries its root's output sinks and cancellation onto
/// whichever lane runs it.
#[doc(hidden)]
pub fn configure_test_execution(configuration: &mut NativeRuntimeConfiguration) {
    *configuration = super::super::state::native_configuration(*configuration);
}

/// Selects the executable test host until its structured shutdown finishes.
/// The test adapter and callback provider belong to that executable product.
#[doc(hidden)]
pub fn register_host_callbacks(callbacks: NativeHostCallbacks) -> NativeRuntimeStatus {
    crate::context::initialize_thread_context();
    initialize_thread_context();

    CALLBACKS.with(|cell| {
        let selected = &mut *cell.borrow_mut();

        assert!(
            selected.is_none(),
            "one executable test session owns its host selection"
        );

        *selected = Some(Selection {
            callbacks,
            bridge: None,
        });
    });

    match super::super::bridge::Scope::enter() {
        Ok(bridge) => {
            CALLBACKS.with(|cell| {
                let selected = &mut *cell.borrow_mut();

                selected
                    .as_mut()
                    .expect("test selection remains installed during admission")
                    .bridge = Some(bridge);
            });

            NativeRuntimeStatus::SUCCESS
        }
        Err(status) => {
            record_outcome(&NativeRunOutcome::new(
                NativeRunState::RUNTIME_FAILURE,
                status.code() as usize,
            ));

            // If result publication also fails, the test runner observes the missing result.
            let _ = finish();

            status
        }
    }
}

pub(in crate::native) fn active() -> bool {
    callbacks().is_some_and(|callbacks| (callbacks.active)())
}

pub(in crate::native) fn with_output<T>(callback: impl FnOnce() -> T) -> T {
    let output = callbacks().and_then(|callbacks| (callbacks.output)());

    with_task_output(output, callback)
}

pub(in crate::native) fn register_timeout(cancellation: RootCancellationHandle) {
    if let Some(callbacks) = callbacks() {
        (callbacks.register_timeout)(cancellation);
    }
}

pub(in crate::native) fn record_outcome(outcome: &NativeRunOutcome) {
    if let Some(callbacks) = callbacks() {
        (callbacks.record_outcome)(outcome);
    }
}

pub(in crate::native) fn record_report(
    primary: &NativePanicPrimary,
    identity: Option<bray_runtime_abi::NativeTypeIdentity>,
) -> NativeRuntimeStatus {
    callbacks().map_or(NativeRuntimeStatus::NOT_INITIALIZED, |callbacks| {
        (callbacks.record_report)(primary, identity)
    })
}

pub(in crate::native) fn record_returned_error() -> NativeRuntimeStatus {
    callbacks().map_or(NativeRuntimeStatus::NOT_INITIALIZED, |callbacks| {
        (callbacks.record_returned_error)()
    })
}

pub(crate) fn record_cleanup_failure(count: usize) {
    if let Some(callbacks) = callbacks() {
        (callbacks.record_cleanup_failure)(count);
    }
}

pub(in crate::native) fn finish() -> io::Result<()> {
    let bridge = CALLBACKS.with(|cell| {
        let selected = &mut *cell.borrow_mut();

        selected
            .as_mut()
            .and_then(|selected| selected.bridge.take())
    });

    // Retirement can report cleanup failure through the still-selected host.
    drop(bridge);

    let selected = CALLBACKS.with(|cell| cell.take());

    selected.map_or(Ok(()), |selected| (selected.callbacks.finish)())
}

fn callbacks() -> Option<NativeHostCallbacks> {
    CALLBACKS.with(|cell| {
        let selected = &*cell.borrow();

        selected.as_ref().map(|selected| selected.callbacks)
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io;

    use bray_runtime_abi::{
        NativePanicCause, NativePanicPrimary, NativeRunOutcome, NativeRunState, NativeRuntimeStatus,
    };

    use crate::RootCancellationHandle;
    use crate::context::TaskOutput;

    #[derive(Default)]
    struct Observations {
        timeouts: usize,
        outcomes: usize,
        finished: bool,
        payload: usize,
        cleanup_failures: usize,
        reports: Vec<String>,
        states: Vec<NativeRunState>,
    }

    thread_local! {
        static OBSERVED: RefCell<Observations> = RefCell::new(Observations::default());
    }

    fn active() -> bool {
        OBSERVED.with_borrow(|observed| !observed.finished)
    }

    fn output() -> TaskOutput {
        Some(bray_platform::RunOutputContext::discarded())
    }

    fn register_timeout(cancellation: RootCancellationHandle) {
        OBSERVED.with_borrow_mut(|observed| observed.timeouts += 1);
        assert!(cancellation.request_timeout());
    }

    fn count_timeout(_: RootCancellationHandle) {
        OBSERVED.with_borrow_mut(|observed| observed.timeouts += 1);
    }

    // A generated test host forms its execution with the test adapter's native
    // task callbacks before it selects the test entry.
    fn start_test_execution() {
        use super::super::super::export;

        let mut configuration = bray_runtime_abi::NativeRuntimeConfiguration::new(2, 1);

        super::configure_test_execution(&mut configuration);

        assert!(export::bray_runtime_main_thread_lane_startup(configuration).is_success());
        assert!(export::bray_runtime_execution_workers_startup().is_success());
    }

    fn frame(
        state: bray_runtime_abi::NativeFrameStateCallback,
        resume: extern "C-unwind" fn(&mut bray_runtime_abi::NativeFrameProgress, usize),
    ) -> bray_runtime_abi::NativeInactiveFrame {
        use bray_runtime_abi::{NativeFrameExit, NativeFrameProgress, NativeFrameProgressKind};

        extern "C-unwind" fn cancel(destination: &mut NativeFrameProgress, _: usize) {
            *destination = NativeFrameProgress::new(NativeFrameProgressKind::CANCELLED, 0, 0);
        }

        extern "C-unwind" fn broadcast(_: &mut NativeFrameProgress, _: usize) {}

        extern "C-unwind" fn resolve(_: &mut NativeFrameProgress, _: usize, _: NativeFrameExit) {}

        extern "C-unwind" fn move_completion(_: usize, _: usize) {}

        extern "C-unwind" fn destroy(_: usize) {}

        super::super::super::fixtures::admit(
            0,
            bray_runtime_abi::NativeActivationDescriptor {
                storage: bray_runtime_abi::NativeCleanupStorageShape::new([7; 32], 8, 8),
                header: 0,
                completion: 0,
                completion_bytes: 8,
                completion_align: 8,
                states: 2,
                state,
                resume,
                cancel,
                broadcast,
                resolve,
                move_completion,
                destroy,
            },
        )
    }

    fn record_outcome(outcome: &NativeRunOutcome) {
        assert_eq!(outcome.state(), NativeRunState::COMPLETED);

        OBSERVED.with_borrow_mut(|observed| {
            observed.outcomes += 1;
            observed.payload = outcome.payload();
        });
    }

    fn record_report(
        _: &NativePanicPrimary,
        _: Option<bray_runtime_abi::NativeTypeIdentity>,
    ) -> NativeRuntimeStatus {
        panic!("the test body must not panic");
    }

    fn record_returned_error() -> NativeRuntimeStatus {
        panic!("the test body must not return an error");
    }

    fn record_cleanup_failure(count: usize) {
        OBSERVED.with_borrow_mut(|observed| observed.cleanup_failures += count);
    }

    fn finish() -> io::Result<()> {
        assert!(crate::bootstrap::current_runtime_thread().is_none());
        OBSERVED.with_borrow_mut(|observed| observed.finished = true);

        Ok(())
    }

    extern "C-unwind" fn observe_context(main: usize, outcome: &mut NativeRunOutcome) {
        assert!(
            super::super::super::state::retain_current_runtime()
                .expect("Source owner query succeeds")
                .is_none()
        );

        assert_eq!(crate::current_run_cancellation_requested(), main != 0);
        assert!(crate::context::current_task_output().is_some());
        *outcome = NativeRunOutcome::new(NativeRunState::COMPLETED, 73);
    }

    #[test]
    fn selected_test_host_scopes_production_entry_context_without_a_scheduler() {
        let _isolation = super::super::super::state::test_runtime_isolation();

        OBSERVED.set(Observations::default());

        let callbacks = super::NativeHostCallbacks::new(
            active,
            output,
            register_timeout,
            record_outcome,
            record_report,
            record_returned_error,
            record_cleanup_failure,
            finish,
        );

        assert!(super::register_host_callbacks(callbacks).is_success());

        let foreign = super::super::super::entry::foreign(observe_context, 0);

        assert_eq!(foreign.state(), NativeRunState::COMPLETED);

        OBSERVED.with_borrow(|observed| {
            assert_eq!(observed.timeouts, 0);
            assert_eq!(observed.outcomes, 0);
        });

        let root = super::super::super::entry::root(observe_context, 1);

        assert_eq!(root.state(), NativeRunState::COMPLETED);
        assert_eq!(root.payload(), 73);
        assert!(!crate::current_run_cancellation_requested());
        assert!(crate::context::current_task_output().is_none());
        assert!(super::super::super::export::bray_runtime_execution_shutdown().is_success());
        assert!(!super::active());

        OBSERVED.with_borrow(|observed| {
            assert_eq!(observed.timeouts, 1);
            assert_eq!(observed.outcomes, 1);
            assert_eq!(observed.payload, 73);
            assert_eq!(observed.cleanup_failures, 0);
            assert!(observed.finished);
        });
    }

    #[test]
    fn selected_test_host_records_the_observed_async_root_outcome() {
        use bray_runtime_abi::{
            NativeFrameAffinity, NativeFrameProgress, NativeFrameProgressKind, NativeFrameState,
            NativeInactiveFrameTransfer, NativeLaneRequirements,
        };

        use super::super::super::export;

        extern "C" fn main_thread(_: usize, _: u32, _: u32, _: usize) -> NativeFrameState {
            NativeFrameState::new(
                NativeFrameAffinity::MAIN_THREAD,
                NativeLaneRequirements::MAIN_THREAD,
            )
        }

        extern "C-unwind" fn complete(destination: &mut NativeFrameProgress, _: usize) {
            *destination = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 17);
        }

        let _isolation = super::super::super::state::test_runtime_isolation();

        OBSERVED.set(Observations::default());
        start_test_execution();

        let callbacks = super::NativeHostCallbacks::new(
            active,
            output,
            count_timeout,
            record_outcome,
            record_report,
            record_returned_error,
            record_cleanup_failure,
            finish,
        );

        assert!(super::register_host_callbacks(callbacks).is_success());

        let frame = frame(main_thread, complete);

        let start = export::bray_runtime_root_execution(
            NativeInactiveFrameTransfer::new(&frame).address(),
            &mut NativeRunOutcome::new(NativeRunState::COMPLETED, 0),
        );

        let root = start.root().expect("the async root must start");

        // Admission registers the root's timeout with its own task.
        OBSERVED.with_borrow(|observed| {
            assert_eq!(observed.timeouts, 1);
            assert_eq!(observed.outcomes, 0);
        });

        let outcome = export::bray_runtime_root_terminal_observation(root);

        assert_eq!(outcome.state(), NativeRunState::COMPLETED);

        OBSERVED.with_borrow(|observed| {
            assert_eq!(observed.timeouts, 1);
            assert_eq!(observed.outcomes, 1);
            assert_eq!(observed.payload, outcome.payload());
        });

        assert!(export::bray_runtime_root_completion_resolution(root).is_success());
        assert!(export::bray_runtime_execution_shutdown().is_success());

        OBSERVED.with_borrow(|observed| {
            assert_eq!(observed.cleanup_failures, 0);
            assert!(observed.finished);
        });
    }

    #[test]
    fn selected_test_host_records_a_rejected_async_root_start() {
        use std::sync::atomic::{AtomicBool, Ordering};

        use bray_runtime_abi::{
            NativeFrameAffinity, NativeFrameProgress, NativeFrameProgressKind, NativeFrameState,
            NativeInactiveFrameTransfer, NativeLaneRequirements,
        };

        use super::super::super::export;

        static BLOCKING: AtomicBool = AtomicBool::new(true);

        // The cooperative Main lane cannot supply a blocking initial requirement.
        extern "C" fn state(_: usize, _: u32, _: u32, _: usize) -> NativeFrameState {
            if BLOCKING.load(Ordering::Relaxed) {
                NativeFrameState::new(NativeFrameAffinity::MOVABLE, NativeLaneRequirements::BLOCKING)
            } else {
                NativeFrameState::new(
                    NativeFrameAffinity::MAIN_THREAD,
                    NativeLaneRequirements::MAIN_THREAD,
                )
            }
        }

        extern "C-unwind" fn complete(destination: &mut NativeFrameProgress, _: usize) {
            *destination = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 17);
        }

        fn record_state(outcome: &NativeRunOutcome) {
            OBSERVED.with_borrow_mut(|observed| {
                observed.states.push(outcome.state());
                observed.payload = outcome.payload();
            });
        }

        let _isolation = super::super::super::state::test_runtime_isolation();

        OBSERVED.set(Observations::default());
        BLOCKING.store(true, Ordering::Relaxed);
        start_test_execution();

        let callbacks = super::NativeHostCallbacks::new(
            active,
            output,
            count_timeout,
            record_state,
            record_report,
            record_returned_error,
            record_cleanup_failure,
            finish,
        );

        assert!(super::register_host_callbacks(callbacks).is_success());

        let frame = frame(state, complete);
        let mut rejected = NativeRunOutcome::new(NativeRunState::COMPLETED, 0);

        let start = export::bray_runtime_root_execution(
            NativeInactiveFrameTransfer::new(&frame).address(),
            &mut rejected,
        );

        assert!(start.root().is_none());
        assert_eq!(rejected.state(), NativeRunState::RUNTIME_FAILURE);

        OBSERVED.with_borrow(|observed| {
            assert_eq!(observed.states, [NativeRunState::RUNTIME_FAILURE]);
            assert_eq!(observed.payload, start.status().code() as usize);
        });

        // The rejected start leaves the inactive frame with its host.
        BLOCKING.store(false, Ordering::Relaxed);

        let root = export::bray_runtime_root_execution(
            NativeInactiveFrameTransfer::new(&frame).address(),
            &mut rejected,
        )
        .root()
        .expect("the retained inactive frame starts once the Main lane can run it");

        assert_eq!(
            export::bray_runtime_root_terminal_observation(root).state(),
            NativeRunState::COMPLETED
        );

        assert!(export::bray_runtime_root_completion_resolution(root).is_success());
        assert!(export::bray_runtime_execution_shutdown().is_success());

        OBSERVED.with_borrow(|observed| {
            assert_eq!(
                observed.states,
                [NativeRunState::RUNTIME_FAILURE, NativeRunState::COMPLETED]
            );

            assert!(observed.finished);
        });
    }

    #[test]
    fn selected_test_host_carries_root_output_and_timeout_into_started_tasks() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicU64, Ordering};

        use bray_platform::{
            CapturedRunStream, RunOutputContext, RunOutputStream,
            begin_current_run_output_operation,
        };

        use bray_runtime_abi::{
            NativeFrameAffinity, NativeFrameProgress, NativeFrameProgressKind, NativeFrameState,
            NativeInactiveFrameTransfer, NativeLaneRequirements, NativeTaskHandle,
        };

        use super::super::super::{export, fixtures};

        static OUTPUT: Mutex<Option<RunOutputContext>> = Mutex::new(None);
        static TIMEOUT: Mutex<Option<RootCancellationHandle>> = Mutex::new(None);
        static CHILD: AtomicU64 = AtomicU64::new(0);

        fn captured() -> TaskOutput {
            OUTPUT.lock().expect("fixture output is available").clone()
        }

        fn retain_timeout(cancellation: RootCancellationHandle) {
            OBSERVED.with_borrow_mut(|observed| observed.timeouts += 1);
            *TIMEOUT.lock().expect("fixture timeout is available") = Some(cancellation);
        }

        fn record_state(outcome: &NativeRunOutcome) {
            OBSERVED.with_borrow_mut(|observed| observed.states.push(outcome.state()));
        }

        extern "C" fn main_thread(_: usize, _: u32, _: u32, _: usize) -> NativeFrameState {
            NativeFrameState::new(
                NativeFrameAffinity::MAIN_THREAD,
                NativeLaneRequirements::MAIN_THREAD,
            )
        }

        extern "C" fn blocking(_: usize, _: u32, _: u32, _: usize) -> NativeFrameState {
            NativeFrameState::new(
                NativeFrameAffinity::MOVABLE,
                NativeLaneRequirements::BLOCKING,
            )
        }

        // The started task writes from a worker lane, then lets the host time the root out.
        extern "C-unwind" fn print(destination: &mut NativeFrameProgress, _: usize) {
            let operation = begin_current_run_output_operation(RunOutputStream::StandardOutput)
                .expect("the started task owns its output operation")
                .expect("the started task writes to its root's sink");

            assert_eq!(operation.write(b"child output"), 12);
            drop(operation);

            let timeout = TIMEOUT
                .lock()
                .expect("fixture timeout is available")
                .take()
                .expect("root admission registered its timeout");

            assert!(timeout.request_timeout());

            *destination = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 0);
        }

        extern "C-unwind" fn start_child(destination: &mut NativeFrameProgress, _: usize) {
            if CHILD.load(Ordering::Acquire) == 0 {
                let task = export::bray_runtime_task_allocation()
                    .task()
                    .expect("the child task is admitted");

                let child = frame(blocking, print);
                let mut outcome = NativeRunOutcome::new(NativeRunState::PENDING, 0);

                assert!(
                    export::bray_runtime_task_start(
                        task,
                        NativeInactiveFrameTransfer::new(&child).address(),
                        &mut outcome
                    )
                    .is_success()
                );

                CHILD.store(task.raw(), Ordering::Release);
            }

            // The timeout reaches this root through its own task cancellation.
            *destination = if crate::current_run_cancellation_requested() {
                NativeFrameProgress::new(NativeFrameProgressKind::CANCELLED, 0, 0)
            } else {
                NativeFrameProgress::new(NativeFrameProgressKind::YIELDED, 0, 0)
            };
        }

        let _isolation = super::super::super::state::test_runtime_isolation();

        OBSERVED.set(Observations::default());
        CHILD.store(0, Ordering::Relaxed);
        *OUTPUT.lock().expect("fixture output is available") = Some(RunOutputContext::captured(64, 64));
        start_test_execution();

        let callbacks = super::NativeHostCallbacks::new(
            active,
            captured,
            retain_timeout,
            record_state,
            record_report,
            record_returned_error,
            record_cleanup_failure,
            finish,
        );

        assert!(super::register_host_callbacks(callbacks).is_success());

        let frame = frame(main_thread, start_child);

        let root = export::bray_runtime_root_execution(
            NativeInactiveFrameTransfer::new(&frame).address(),
            &mut NativeRunOutcome::new(NativeRunState::COMPLETED, 0),
        )
        .root()
        .expect("the async root must start");

        assert_eq!(
            export::bray_runtime_root_terminal_observation(root).state(),
            NativeRunState::CANCELLED
        );

        let child = NativeTaskHandle::new(CHILD.load(Ordering::Acquire))
            .expect("the root started its child");

        // The child requests the timeout just before it completes on its worker.
        let completion = loop {
            let completion = fixtures::poll(&fixtures::task(child));

            if completion.state() != NativeRunState::PENDING {
                break completion;
            }

            std::thread::yield_now();
        };

        assert_eq!(completion.state(), NativeRunState::COMPLETED);

        assert!(fixtures::complete(child).is_success());
        assert!(export::bray_runtime_root_completion_resolution(root).is_success());
        assert!(export::bray_runtime_execution_shutdown().is_success());

        let output = OUTPUT
            .lock()
            .expect("fixture output is available")
            .take()
            .expect("the fixture retains its output");

        assert_eq!(
            output
                .captured_stream(RunOutputStream::StandardOutput)
                .as_ref()
                .map(CapturedRunStream::bytes),
            Some(&b"child output"[..])
        );

        OBSERVED.with_borrow(|observed| {
            assert_eq!(observed.timeouts, 1);
            assert_eq!(observed.states, [NativeRunState::CANCELLED]);
            assert_eq!(observed.cleanup_failures, 0);
            assert!(observed.finished);
        });
    }

    #[test]
    fn final_attachment_cleanup_retains_the_selected_report_observer() {
        fn capture(
            primary: &bray_runtime_abi::NativePanicPrimary,
            identity: Option<bray_runtime_abi::NativeTypeIdentity>,
        ) -> NativeRuntimeStatus {
            assert!(identity.is_none());
            assert_eq!(primary.cause(), NativePanicCause::RUNTIME_PANIC);

            let mut bytes = vec![0; primary.message().len()];

            assert!(primary.message().copy_to(0, &mut bytes).is_success());

            OBSERVED.with_borrow_mut(|observed| {
                observed
                    .reports
                    .push(String::from_utf8(bytes).expect("fixture text must be valid UTF-8"))
            });

            NativeRuntimeStatus::SUCCESS
        }

        extern "C" fn cleanup(_: u64) -> u32 {
            assert!(crate::bootstrap::current_runtime_thread().is_none());

            let mut admitted = crate::outgoing::OutgoingRecords::admit(1)
                .expect("fixture outgoing records must admit the supplied values");

            let mut panic =
                crate::RuntimePanic::new("terminal cleanup \u{3b2}".repeat(4096), &mut admitted);

            assert!(panic.consume(true).is_success());

            0
        }

        let _isolation = super::super::super::state::test_runtime_isolation();

        OBSERVED.set(Observations::default());

        let callbacks = super::NativeHostCallbacks::new(
            active,
            output,
            register_timeout,
            record_outcome,
            capture,
            record_returned_error,
            record_cleanup_failure,
            finish,
        );

        assert!(super::register_host_callbacks(callbacks).is_success());
        assert!(crate::bootstrap::register_thread_cleanup(cleanup));
        super::finish().expect("fixture operation must finish successfully");

        OBSERVED.with_borrow(|observed| {
            assert_eq!(observed.reports, ["terminal cleanup \u{3b2}".repeat(4096)]);
            assert!(observed.finished);
        });
    }
    #[test]
    fn typed_cleanup_observation_borrows_its_own_type_and_source() {
        fn capture(
            primary: &bray_runtime_abi::NativePanicPrimary,
            identity: Option<bray_runtime_abi::NativeTypeIdentity>,
        ) -> NativeRuntimeStatus {
            assert_eq!(
                identity
                    .expect("fixture `identity` call must succeed")
                    .bytes(),
                [29; 32]
            );

            assert_eq!(
                primary.source(),
                bray_runtime_abi::NativeSourceAnchor::new([7; 32], 2, 3, 9, 11)
            );

            assert_eq!(primary.cause(), NativePanicCause::ENTRY_FAILURE);
            OBSERVED.with_borrow_mut(|observed| observed.outcomes += 1);

            NativeRuntimeStatus::SUCCESS
        }

        extern "C" fn report(
            _: usize,
            _: &mut NativeRunOutcome,
        ) -> bray_runtime_abi::NativeRuntimeStatus {
            bray_runtime_abi::NativeRuntimeStatus::SUCCESS
        }

        extern "C" fn destroy(
            _: &mut bray_runtime_abi::NativeCleanupIncident,
            _: &mut NativeRunOutcome,
            _: &mut NativeRunOutcome,
        ) {
        }

        let _isolation = super::super::super::state::test_runtime_isolation();

        OBSERVED.set(Observations::default());

        let callbacks = super::NativeHostCallbacks::new(
            active,
            output,
            register_timeout,
            record_outcome,
            capture,
            record_returned_error,
            record_cleanup_failure,
            finish,
        );

        assert!(super::register_host_callbacks(callbacks).is_success());

        let incident = bray_runtime_abi::NativeCleanupIncident::new(
            73,
            bray_runtime_abi::NativeTypeIdentity::new([29; 32]),
            bray_runtime_abi::NativeSourceAnchor::new([7; 32], 2, 3, 9, 11),
            report,
            destroy,
        );

        assert!(
            crate::incident::OwnedCleanupIncident::native(incident)
                .expect("fixture `crate::incident::OwnedCleanupIncident::native` call must succeed")
                .report()
                .is_success()
        );

        super::finish().expect("fixture operation must finish successfully");
        OBSERVED.with_borrow(|observed| assert_eq!(observed.outcomes, 1));
    }
    #[test]
    fn failed_capture_does_not_skip_typed_disposal_or_later_reports() {
        fn reject(
            _: &NativePanicPrimary,
            _: Option<bray_runtime_abi::NativeTypeIdentity>,
        ) -> NativeRuntimeStatus {
            NativeRuntimeStatus::RUNTIME_FAILURE
        }

        extern "C" fn report(_: usize, _: &mut NativeRunOutcome) -> NativeRuntimeStatus {
            OBSERVED.with_borrow_mut(|observed| observed.outcomes += 1);

            NativeRuntimeStatus::SUCCESS
        }

        extern "C" fn destroy(
            _: &mut bray_runtime_abi::NativeCleanupIncident,
            _: &mut NativeRunOutcome,
            _: &mut NativeRunOutcome,
        ) {
            OBSERVED.with_borrow_mut(|observed| observed.payload += 1);
        }

        extern "C" fn release(_: usize, _: usize, _: &mut NativeRunOutcome) {
            OBSERVED.with_borrow_mut(|observed| observed.payload += 1);
        }

        let _isolation = super::super::super::state::test_runtime_isolation();

        OBSERVED.set(Observations::default());

        let callbacks = super::NativeHostCallbacks::new(
            active,
            output,
            register_timeout,
            record_outcome,
            reject,
            record_returned_error,
            record_cleanup_failure,
            finish,
        );

        assert!(super::register_host_callbacks(callbacks).is_success());

        let _denied = crate::outgoing::tests::reject_admission();

        for payload in [73, 74] {
            let primary = NativePanicPrimary::new(
                NativePanicCause::MESSAGE,
                bray_runtime_abi::NativeSourceAnchor::unavailable(),
                bray_runtime_abi::NativePanicMessage::new(payload, 0, None, Some(release)),
            );

            let mut report_owner = bray_runtime_abi::NativePanicReport::new(
                primary,
                crate::report_provider::bray_runtime_report_consumer,
            );

            assert_eq!(
                report_owner.consume(true),
                NativeRuntimeStatus::RUNTIME_FAILURE
            );

            let incident = bray_runtime_abi::NativeCleanupIncident::new(
                payload,
                bray_runtime_abi::NativeTypeIdentity::new([29; 32]),
                bray_runtime_abi::NativeSourceAnchor::unavailable(),
                report,
                destroy,
            );

            assert_eq!(
                crate::incident::OwnedCleanupIncident::native(incident)
                    .expect(
                        "fixture `crate::incident::OwnedCleanupIncident::native` call must succeed"
                    )
                    .report(),
                NativeRuntimeStatus::RUNTIME_FAILURE
            );
        }

        super::finish().expect("fixture operation must finish successfully");

        OBSERVED.with_borrow(|observed| {
            assert_eq!(observed.outcomes, 2);
            assert_eq!(observed.payload, 4);
            assert!(observed.finished);
        });
    }
}
