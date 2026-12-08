use std::cell::RefCell;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use bray_platform::{RunOutputContext, RunOutputStream};
use bray_runtime_abi::{NativePanicCause, NativeRunOutcome, NativeRunState, NativeRuntimeStatus, NativeSourceAnchor};
use bray_source::{SourceId, SourceSpan, SourceVersion, TextRange, TextSize};
use bray_test_protocol::{
    AssertionFailure, CapturedStream, ExplicitTestFailure, TEST_HOST_COMMAND_REJECTED_EXIT_CODE,
    TEST_HOST_COMMAND_UNREADABLE_EXIT_CODE, TEST_HOST_CONTROL_REJECTED_EXIT_CODE,
    TEST_HOST_RESULT_UNWRITABLE_EXIT_CODE, TestCancellationSource, TestCapturePolicy, TestCleanupFailures,
    TestHostCommand, TestHostControl, TestHostResult, TestInfrastructureFailure, TestInfrastructureFailureKind,
    TestOutcome, TestPanicCause, TestPanicReport, TestProtocolError, TestSourceAnchor, TestTimeoutPolicy,
    read_host_command, read_host_control, write_host_result,
};

use bray_runtime::{RootCancellationHandle, RootCancellationSource, TimerRegistration, register_run_timeout};

use bray_runtime::native::implementation::{NativeCleanupFailure, NativeHostCallbacks};

const RESULT_PATH_VARIABLE: &str = "BRAY_TEST_RESULT_PATH";

thread_local! {
    static TEST_SESSION: RefCell<Option<NativeTestSession>> = const { RefCell::new(None) };
}

struct NativeTestSession {
    command: TestHostCommand,
    command_cancellation: Arc<CommandCancellation>,
    output: RunOutputContext,
    outcome: Option<Observation>,
    suppressed: Vec<Observation>,
    /// First failure to retain an observation, which replaces the outcome.
    capture_failure: Option<TestInfrastructureFailure>,
    /// Runtime cleanup failures per cause, reported once when the result is written.
    cleanup_failures: TestCleanupFailures,
    cancellation: Option<RootCancellationHandle>,
    timer: Option<TimerRegistration>,
}

// Callback-time history owns fallibly allocated bytes. Protocol sharing is built after cleanup.
enum Observation {
    Outcome(TestOutcome),
    Panic {
        cause: NativePanicCause,
        worker_failure: Option<bray_runtime_abi::NativeWorkerFailure>,
        source: NativeSourceAnchor,
        message: String,
    },
    Error {
        identity: bray_runtime_abi::NativeTypeIdentity,
        source: NativeSourceAnchor,
    },
}

impl Observation {
    fn into_outcome(self) -> TestOutcome {
        match self {
            Self::Outcome(outcome) => outcome,
            Self::Error { identity, source } => TestOutcome::ReturnedError {
                error_type: bray_test_protocol::TestErrorTypeIdentity::from_digest(identity.bytes()),
                source: test_source(source),
                formatted_value: None,
            },
            Self::Panic { cause, worker_failure, source, message } => {
                let source = test_source(source);

                let panic_cause = match cause {
                    NativePanicCause::ASSERTION => TestPanicCause::Assertion,
                    NativePanicCause::RUNTIME_PANIC => TestPanicCause::RuntimePanic,
                    NativePanicCause::ALLOCATION_FAILURE => TestPanicCause::AllocationFailure,
                    NativePanicCause::ENTRY_FAILURE => TestPanicCause::EntryFailure,
                    NativePanicCause::WORKER_FORMATION_FAILURE => TestPanicCause::WorkerFormationFailure(
                        worker_failure.expect("worker formation reports retain their typed failure context"),
                    ),
                    NativePanicCause::MEMORY_LAYOUT_SIZE_OVERFLOW => TestPanicCause::MemoryLayoutSizeOverflow,
                    NativePanicCause::MEMORY_LAYOUT_UNSUPPORTED_ALIGNMENT => {
                        TestPanicCause::MemoryLayoutUnsupportedAlignment
                    }
                    NativePanicCause::MESSAGE | NativePanicCause::EXPLICIT_TEST_FAILURE => TestPanicCause::Message,
                    _ => panic!("native report published an unknown panic cause"),
                };

                match (cause, source) {
                    (NativePanicCause::EXPLICIT_TEST_FAILURE, source) => {
                        TestOutcome::ExplicitFailure(ExplicitTestFailure::new(source, message))
                    }
                    (NativePanicCause::ASSERTION, Some(source)) => {
                        let failure = if message.is_empty() {
                            AssertionFailure::without_message(source)
                        } else {
                            AssertionFailure::with_message(source, message)
                        };

                        TestOutcome::AssertionFailure(failure)
                    }
                    _ => TestOutcome::Panicked(TestPanicReport::new(panic_cause, source, message)),
                }
            }
        }
    }

    fn is_passed(&self) -> bool {
        matches!(self, Self::Outcome(TestOutcome::Passed))
    }
}

fn reserve_capture<T>(values: &mut Vec<T>, additional: usize) -> bool {
    #[cfg(test)]
    if tests::capture_denied() {
        return false;
    }

    values.try_reserve(additional).is_ok()
}

struct CommandCancellation {
    requested: AtomicBool,
    cancellation: Mutex<Option<RootCancellationHandle>>,
}

pub(crate) fn callbacks() -> NativeHostCallbacks {
    NativeHostCallbacks::new(
        active,
        output,
        register_timeout,
        record_outcome,
        record_report,
        record_returned_error,
        record_cleanup_failure,
        finish,
    )
}

pub(crate) fn select_entry(entry: u32) -> bool {
    TEST_SESSION.with(|session| {
        let mut session = session.borrow_mut();

        if session.is_none() {
            *session = Some(NativeTestSession::read());
        }

        session.as_ref().is_some_and(|session| session.command.entry().value() == entry)
    })
}

pub(super) fn active() -> bool {
    TEST_SESSION.with(|session| session.borrow().is_some())
}

fn output() -> Option<RunOutputContext> {
    TEST_SESSION.with(|session| session.borrow().as_ref().map(|session| session.output.clone()))
}

pub(super) fn register_timeout(cancellation: RootCancellationHandle) {
    let Some((command, timeout)) = TEST_SESSION.with_borrow_mut(|session| {
        let session = session.as_mut()?;

        session.cancellation = Some(cancellation.clone());

        Some((Arc::clone(&session.command_cancellation), session.command.timeout()))
    }) else {
        return;
    };

    // Cancellation and admission can enter callbacks on this same thread.
    command.register(cancellation.clone());

    let TestTimeoutPolicy::Limit(limit) = timeout else {
        return;
    };

    let result = register_run_timeout(limit.duration(), &cancellation);

    TEST_SESSION.with_borrow_mut(|session| {
        let session = session.as_mut().expect("timeout admission retains its active test session");

        match result {
            Ok(timer) => session.timer = Some(timer),
            Err(error) => {
                session.observe(timeout_failure(error));
            }
        }
    });
}

fn timeout_failure(error: bray_runtime::RunTimeoutError) -> Observation {
    use bray_runtime::{RunTimeoutError, SchedulerError};

    let failure = match error {
        RunTimeoutError::Worker(failure) => {
            return Observation::Panic {
                cause: NativePanicCause::WORKER_FORMATION_FAILURE,
                worker_failure: Some(failure),
                source: NativeSourceAnchor::unavailable(),
                message: String::new(),
            };
        }
        RunTimeoutError::Runtime(status) => TestInfrastructureFailure::new(
            TestInfrastructureFailureKind::TimeoutRuntime,
            Some(u64::from(status.code())),
        ),
        RunTimeoutError::Callback(status) => TestInfrastructureFailure::new(
            TestInfrastructureFailureKind::TimeoutCallbackResources,
            Some(u64::from(status.code())),
        ),
        RunTimeoutError::Deadline(error) => TestInfrastructureFailure::new(
            match error {
                SchedulerError::DeadlineOverflow => TestInfrastructureFailureKind::TimeoutDeadlineOverflow,
                SchedulerError::TimerCapacityReached => TestInfrastructureFailureKind::TimeoutCapacity,
                SchedulerError::TimerBackingUnavailable => TestInfrastructureFailureKind::TimeoutStorage,
                SchedulerError::TimerIdentityExhausted => TestInfrastructureFailureKind::TimeoutIdentityExhausted,
                SchedulerError::TimersClosed => TestInfrastructureFailureKind::TimeoutClosed,
                SchedulerError::TimerClock(status) => TestInfrastructureFailureKind::TimeoutClock(status),
                error => panic!("timeout admission returned a failure from a different scheduler phase: {error:?}"),
            },
            None,
        ),
    };

    Observation::Outcome(TestOutcome::InfrastructureFailed(failure))
}

pub(super) fn record_outcome(outcome: &NativeRunOutcome) {
    TEST_SESSION.with(|session| {
        let mut session = session.borrow_mut();

        let Some(session) = session.as_mut() else {
            return;
        };

        match outcome.state() {
            NativeRunState::COMPLETED => {
                session.outcome.get_or_insert(Observation::Outcome(TestOutcome::Passed));
            }
            NativeRunState::CANCELLED => {
                let cancellation = session.cancellation_outcome();

                if let Some(previous) = session.outcome.replace(Observation::Outcome(cancellation))
                    && !previous.is_passed()
                {
                    if reserve_capture(&mut session.suppressed, 1) {
                        session.suppressed.insert(0, previous);
                    } else {
                        session.record_capture_failure(TestInfrastructureFailureKind::SuppressedOutcomeStorage, None);
                    }
                }
            }
            NativeRunState::PANICKED => {}
            NativeRunState::RUNTIME_FAILURE => {
                session.observe(Observation::Outcome(TestOutcome::InfrastructureFailed(
                    TestInfrastructureFailure::new(
                        TestInfrastructureFailureKind::RuntimeFailure,
                        u64::try_from(outcome.payload()).ok(),
                    ),
                )));
            }
            _ => panic!("native entry published an unknown run state"),
        }
    });
}

pub(super) fn record_report(
    primary: &bray_runtime_abi::NativePanicPrimary,
    identity: Option<bray_runtime_abi::NativeTypeIdentity>,
) -> NativeRuntimeStatus {
    if !active() {
        return NativeRuntimeStatus::NOT_INITIALIZED;
    }

    let observation = if let Some(identity) = identity {
        Observation::Error { identity, source: primary.source() }
    } else {
        let mut bytes = Vec::new();

        if !primary.message().is_empty() {
            if !reserve_capture(&mut bytes, primary.message().len()) {
                return capture_failure(TestInfrastructureFailureKind::PanicMessageStorage, None);
            }

            bytes.resize(primary.message().len(), 0);

            let status = primary.message().copy_to(0, &mut bytes);

            if !status.is_success() {
                return capture_failure(TestInfrastructureFailureKind::PanicMessageCopy, Some(status));
            }
        }

        Observation::Panic {
            cause: primary.cause(),
            worker_failure: primary.worker_failure(),
            source: primary.source(),
            message: String::from_utf8(bytes).expect("panic messages contain checked UTF-8"),
        }
    };

    TEST_SESSION.with_borrow_mut(|session| {
        session
            .as_mut()
            .expect("selected report observation retains its session")
            .observe(observation)
    })
}

/// Records that the host could not retain a panic message, and returns the status for the runtime.
fn capture_failure(kind: TestInfrastructureFailureKind, status: Option<NativeRuntimeStatus>) -> NativeRuntimeStatus {
    TEST_SESSION.with_borrow_mut(|session| {
        session
            .as_mut()
            .expect("selected capture retains its session")
            .record_capture_failure(kind, status.map(|status| u64::from(status.code())));
    });

    status.unwrap_or(NativeRuntimeStatus::RUNTIME_FAILURE)
}

pub(super) fn record_returned_error() -> NativeRuntimeStatus {
    TEST_SESSION.with(|session| {
        let mut session = session.borrow_mut();

        let Some(session) = session.as_mut() else {
            return NativeRuntimeStatus::NOT_INITIALIZED;
        };

        session.observe(Observation::Outcome(match session.command.error_type().cloned() {
            Some(error_type) => TestOutcome::ReturnedError { error_type, source: None, formatted_value: None },
            None => TestOutcome::InfrastructureFailed(TestInfrastructureFailure::new(
                TestInfrastructureFailureKind::EntryErrorWithoutDeclaredType,
                None,
            )),
        }))
    })
}

pub(super) fn record_cleanup_failure(cause: NativeCleanupFailure, count: usize, status: Option<u32>) {
    TEST_SESSION.with(|session| {
        let mut session = session.borrow_mut();

        let Some(session) = session.as_mut() else {
            return;
        };

        let failures = &mut session.cleanup_failures;

        let slot = match cause {
            NativeCleanupFailure::ExecutionScope => &mut failures.execution_scopes,
            NativeCleanupFailure::ThreadAttachment => &mut failures.thread_attachments,
            NativeCleanupFailure::RetainedOwner => &mut failures.retained_owners,
            NativeCleanupFailure::EntryContinuation => &mut failures.entry_continuations,
            NativeCleanupFailure::ProductTaskEntry => &mut failures.product_task_entries,
            NativeCleanupFailure::TimeoutRegistration => &mut failures.timeout_registrations,
        };

        slot.record(u32::try_from(count).unwrap_or(u32::MAX), status);
    });
}

pub(super) fn finish() -> io::Result<()> {
    let session = TEST_SESSION.with(|session| session.take());

    let Some(session) = session else {
        return Ok(());
    };

    session.write_result();

    Ok(())
}

impl NativeTestSession {
    fn record_capture_failure(&mut self, kind: TestInfrastructureFailureKind, detail: Option<u64>) {
        self.capture_failure.get_or_insert(TestInfrastructureFailure::new(kind, detail));
    }

    fn observe(&mut self, outcome: Observation) -> NativeRuntimeStatus {
        if self.outcome.as_ref().is_none_or(Observation::is_passed) {
            self.outcome = Some(outcome);
        } else if reserve_capture(&mut self.suppressed, 1) {
            self.suppressed.push(outcome);
        } else {
            self.record_capture_failure(TestInfrastructureFailureKind::SuppressedOutcomeStorage, None);

            return NativeRuntimeStatus::RUNTIME_FAILURE;
        }

        NativeRuntimeStatus::SUCCESS
    }

    fn read() -> Self {
        let command = match read_host_command(&mut io::stdin().lock()) {
            Ok(command) => command,
            Err(TestProtocolError::Io(_)) => std::process::exit(TEST_HOST_COMMAND_UNREADABLE_EXIT_CODE),
            Err(
                error @ (TestProtocolError::Malformed(_)
                | TestProtocolError::UnsupportedVersion(_)
                | TestProtocolError::ResourceLimit(_)),
            ) => {
                // The runner encodes the command, so this is a runner defect. Leave its context for the report.
                eprintln!("test host rejected the runner's command: {error:?}");

                std::process::exit(TEST_HOST_COMMAND_REJECTED_EXIT_CODE)
            }
        };

        let command_cancellation = Arc::new(CommandCancellation::new());

        CommandCancellation::listen(command_cancellation.clone());

        let output = match command.capture() {
            TestCapturePolicy::Captured(limits) => RunOutputContext::captured(
                usize::try_from(limits.per_stream_byte_limit()).unwrap_or(usize::MAX),
                usize::try_from(limits.invocation_byte_limit()).unwrap_or(usize::MAX),
            ),
            TestCapturePolicy::Inherited => RunOutputContext::inherited(),
            TestCapturePolicy::Discarded => RunOutputContext::discarded(),
        };

        Self {
            command,
            command_cancellation,
            output,
            outcome: None,
            suppressed: Vec::new(),
            capture_failure: None,
            cleanup_failures: TestCleanupFailures::default(),
            cancellation: None,
            timer: None,
        }
    }

    fn cancellation_outcome(&self) -> TestOutcome {
        match self.cancellation.as_ref().and_then(RootCancellationHandle::source) {
            Some(RootCancellationSource::Timeout) => match self.command.timeout() {
                TestTimeoutPolicy::Limit(limit) => TestOutcome::TimedOut(limit),
                TestTimeoutPolicy::Unlimited => TestOutcome::Cancelled(TestCancellationSource::Invocation),
            },
            Some(RootCancellationSource::Explicit) if self.command_cancellation.requested() => {
                TestOutcome::Cancelled(TestCancellationSource::Command)
            }
            Some(RootCancellationSource::Explicit) | None => TestOutcome::Cancelled(TestCancellationSource::Invocation),
        }
    }

    fn write_result(mut self) {
        // Cleanup failures accumulate per cause, so the result reports them once with every count.
        if self.cleanup_failures.total() != 0 {
            self.observe(Observation::Outcome(TestOutcome::InfrastructureFailed(
                TestInfrastructureFailure::new(TestInfrastructureFailureKind::Cleanup(self.cleanup_failures), None),
            )));
        }

        let outcome = self.outcome.map(Observation::into_outcome).unwrap_or_else(|| {
            TestOutcome::InfrastructureFailed(TestInfrastructureFailure::new(
                TestInfrastructureFailureKind::EntryWithoutOutcome,
                None,
            ))
        });

        let mut suppressed: Vec<_> = self.suppressed.into_iter().map(Observation::into_outcome).collect();

        let outcome = if let Some(failure) = self.capture_failure {
            if outcome != TestOutcome::Passed {
                suppressed.insert(0, outcome);
            }

            TestOutcome::InfrastructureFailed(failure)
        } else {
            outcome
        };

        let standard_output = completed_stream(&self.output, RunOutputStream::StandardOutput, self.command.capture());

        let standard_error = completed_stream(&self.output, RunOutputStream::StandardError, self.command.capture());

        let result = TestHostResult::after_cleanup(
            self.command.id(),
            self.command.catalog_digest(),
            outcome,
            standard_output,
            standard_error,
        )
        .with_suppressed(suppressed);

        let encoded = encode_result(&result);

        let Some(path) = std::env::var_os(RESULT_PATH_VARIABLE) else {
            std::process::exit(TEST_HOST_RESULT_UNWRITABLE_EXIT_CODE);
        };

        match std::fs::write(path, encoded) {
            Ok(()) => {}
            // rust-style: allow(discarded-failure-cause, reason = "the result file is the host's channel to the runner and could not be written, so the exit status names this step")
            Err(_) => std::process::exit(TEST_HOST_RESULT_UNWRITABLE_EXIT_CODE),
        }
    }
}

/// Encodes a result, or a replacement result that reports the protocol bound the original exceeds.
///
/// The replacement keeps the captured streams when they fit, and discards them otherwise.
fn encode_result(result: &TestHostResult) -> Vec<u8> {
    let failure = match encode(result) {
        Ok(bytes) => return bytes,
        Err(failure) => failure,
    };

    let outcome = TestOutcome::InfrastructureFailed(TestInfrastructureFailure::new(failure, None));

    let replacement = |standard_output, standard_error| {
        TestHostResult::after_cleanup(
            result.command_id(),
            result.catalog_digest(),
            outcome.clone(),
            standard_output,
            standard_error,
        )
    };

    match encode(&replacement(result.standard_output().clone(), result.standard_error().clone())) {
        Ok(bytes) => bytes,
        // The captured output alone exceeds a bound. The replacement already names the first bound the result
        // exceeded, so it drops the output.
        Err(TestInfrastructureFailureKind::ResultResourceLimit(_)) => {
            encode(&replacement(CapturedStream::discarded(), CapturedStream::discarded()))
                .unwrap_or_else(|failure| panic!("a result without output fits every protocol bound: {failure:?}"))
        }
        Err(failure) => panic!("encoding reports only protocol bounds: {failure:?}"),
    }
}

/// Encodes a result, or reports the infrastructure failure for the protocol bound it exceeds.
fn encode(result: &TestHostResult) -> Result<Vec<u8>, TestInfrastructureFailureKind> {
    let mut bytes = Vec::new();

    match write_host_result(&mut bytes, result) {
        Ok(()) => Ok(bytes),
        Err(TestProtocolError::ResourceLimit(limit)) => Err(TestInfrastructureFailureKind::ResultResourceLimit(limit)),
        Err(error) => panic!("encoding a host result into memory fails only at a protocol bound: {error:?}"),
    }
}

impl CommandCancellation {
    fn new() -> Self {
        Self {
            requested: AtomicBool::new(false),
            cancellation: Mutex::new(None),
        }
    }

    fn listen(cancellation: Arc<Self>) {
        std::thread::spawn(move || {
            let mut input = io::stdin().lock();

            loop {
                match read_host_control(&mut input) {
                    Ok(TestHostControl::Cancel) => cancellation.request(),
                    // The control stream can no longer be read, either because the runner closed it or because a
                    // read failed or a frame was cut short. No further control can arrive, and the runner still
                    // learns the outcome from the result and the exit status.
                    Err(TestProtocolError::Io(_)) => return,
                    Err(
                        error @ (TestProtocolError::Malformed(_)
                        | TestProtocolError::UnsupportedVersion(_)
                        | TestProtocolError::ResourceLimit(_)),
                    ) => {
                        // The runner encodes control messages, so this is a runner defect. Leave its context.
                        eprintln!("test host rejected a runner control message: {error:?}");

                        std::process::exit(TEST_HOST_CONTROL_REJECTED_EXIT_CODE)
                    }
                }
            }
        });
    }

    fn register(&self, cancellation: RootCancellationHandle) {
        let mut registered = self.cancellation.lock().unwrap_or_else(PoisonError::into_inner);

        *registered = Some(cancellation.clone());

        if self.requested() {
            cancellation.request();
        }
    }

    fn request(&self) {
        self.requested.store(true, Ordering::Release);

        let cancellation = self.cancellation.lock().unwrap_or_else(PoisonError::into_inner).clone();

        if let Some(cancellation) = cancellation {
            cancellation.request();
        }
    }

    fn requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }
}

fn completed_stream(output: &RunOutputContext, stream: RunOutputStream, capture: TestCapturePolicy) -> CapturedStream {
    match capture {
        TestCapturePolicy::Captured(_) => {
            let Some(captured) = output.captured_stream(stream) else {
                return CapturedStream::captured([], 0, None);
            };

            CapturedStream::captured(captured.bytes().iter().copied(), captured.discarded_byte_count(), None)
        }
        TestCapturePolicy::Inherited => CapturedStream::inherited(None),
        TestCapturePolicy::Discarded => CapturedStream::discarded(),
    }
}

fn test_source(source: NativeSourceAnchor) -> Option<TestSourceAnchor> {
    source.is_available().then(|| {
        TestSourceAnchor::new(
            source.namespace(),
            SourceSpan::new(
                SourceId::new(source.source()),
                TextRange::new(TextSize::new(source.start()), TextSize::new(source.end())),
            ),
            SourceVersion::new(source.version()),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{CommandCancellation, NativeTestSession, TEST_SESSION, record_outcome, record_report};
    use bray_runtime_abi::{
        NativePanicCause, NativePanicMessage, NativePanicPrimary, NativeRunOutcome, NativeRunState, NativeSourceAnchor,
    };
    use bray_test_protocol::{
        TestCancellationSource, TestCapturePolicy, TestCatalogDigest, TestCatalogEntryId, TestHostCommand,
        TestHostCommandId, TestInfrastructureFailure, TestInfrastructureFailureKind, TestOutcome, TestPanicCause,
        TestPanicReport, TestTimeoutPolicy,
    };
    use std::sync::Arc;

    thread_local! {
        static DENY_CAPTURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub(super) fn capture_denied() -> bool {
        DENY_CAPTURE.get()
    }

    fn session() -> NativeTestSession {
        NativeTestSession {
            command: TestHostCommand::new(
                TestHostCommandId::from_bytes([1; 32]),
                TestCatalogDigest::from_bytes([2; 32]),
                TestCatalogEntryId::new(0),
                TestTimeoutPolicy::Unlimited,
                TestCapturePolicy::Discarded,
                None,
            ),
            command_cancellation: Arc::new(CommandCancellation::new()),
            output: bray_platform::RunOutputContext::discarded(),
            outcome: None,
            suppressed: Vec::new(),
            capture_failure: None,
            cleanup_failures: bray_test_protocol::TestCleanupFailures::default(),
            cancellation: None,
            timer: None,
        }
    }

    fn observe(cause: NativePanicCause) {
        record_report(
            &NativePanicPrimary::new(cause, NativeSourceAnchor::unavailable(), NativePanicMessage::empty()),
            None,
        );
    }

    #[test]
    fn body_primary_survives_cleanup_and_completed_bridge_observation() {
        TEST_SESSION.set(Some(session()));
        observe(NativePanicCause::ASSERTION);
        observe(NativePanicCause::ALLOCATION_FAILURE);
        record_outcome(&NativeRunOutcome::new(NativeRunState::COMPLETED, 0));

        let result = TEST_SESSION.take().expect("fixture owner must contain the value being taken");

        assert_eq!(
            result.outcome.map(super::Observation::into_outcome),
            Some(TestOutcome::Panicked(TestPanicReport::new(TestPanicCause::Assertion, None, "")))
        );

        assert_eq!(
            result
                .suppressed
                .into_iter()
                .map(super::Observation::into_outcome)
                .collect::<Vec<_>>(),
            [TestOutcome::Panicked(TestPanicReport::new(
                TestPanicCause::AllocationFailure,
                None,
                ""
            ))]
        );
    }

    #[test]
    fn cancellation_precedes_cleanup_observed_before_bridge_return() {
        TEST_SESSION.set(Some(session()));
        observe(NativePanicCause::ASSERTION);
        observe(NativePanicCause::ALLOCATION_FAILURE);
        record_outcome(&NativeRunOutcome::new(NativeRunState::CANCELLED, 0));

        let result = TEST_SESSION.take().expect("fixture owner must contain the value being taken");

        assert_eq!(
            result.outcome.map(super::Observation::into_outcome),
            Some(TestOutcome::Cancelled(TestCancellationSource::Invocation))
        );

        assert_eq!(
            result
                .suppressed
                .into_iter()
                .map(super::Observation::into_outcome)
                .collect::<Vec<_>>(),
            [
                TestOutcome::Panicked(TestPanicReport::new(TestPanicCause::Assertion, None, "")),
                TestOutcome::Panicked(TestPanicReport::new(TestPanicCause::AllocationFailure, None, "")),
            ]
        );
    }
    #[test]
    fn cleanup_failures_accumulate_per_cause_with_the_first_status() {
        use bray_runtime::native::implementation::NativeCleanupFailure;
        use bray_test_protocol::TestCleanupCause;

        TEST_SESSION.set(Some(session()));
        super::record_cleanup_failure(NativeCleanupFailure::ThreadAttachment, 1, Some(1));
        super::record_cleanup_failure(NativeCleanupFailure::ThreadAttachment, 2, Some(9));
        super::record_cleanup_failure(NativeCleanupFailure::RetainedOwner, 3, None);

        let result = TEST_SESSION.take().expect("fixture owner must contain the value being taken");

        assert_eq!(
            result.cleanup_failures,
            bray_test_protocol::TestCleanupFailures {
                thread_attachments: TestCleanupCause { count: 3, first_status: Some(1) },
                retained_owners: TestCleanupCause { count: 3, first_status: None },
                ..Default::default()
            }
        );
    }

    #[test]
    fn cleanup_type_does_not_come_from_the_test_entry() {
        TEST_SESSION.set(Some(session()));
        observe(NativePanicCause::ASSERTION);

        let source = NativeSourceAnchor::new([7; 32], 2, 3, 9, 11);

        record_report(
            &NativePanicPrimary::new(NativePanicCause::ENTRY_FAILURE, source, NativePanicMessage::empty()),
            Some(bray_runtime_abi::NativeTypeIdentity::new([29; 32])),
        );

        let result = TEST_SESSION.take().expect("fixture owner must contain the value being taken");

        assert!(matches!(
            result.outcome.map(super::Observation::into_outcome),
            Some(TestOutcome::Panicked(_))
        ));

        assert_eq!(
            result
                .suppressed
                .into_iter()
                .map(super::Observation::into_outcome)
                .collect::<Vec<_>>(),
            [TestOutcome::ReturnedError {
                error_type: bray_test_protocol::TestErrorTypeIdentity::from_digest([29; 32]),
                source: super::test_source(source),
                formatted_value: None,
            }]
        );
    }
    #[test]
    fn worker_failure_capture_does_not_allocate_message_backing() {
        TEST_SESSION.set(Some(session()));
        DENY_CAPTURE.set(true);

        let failure = bray_runtime_abi::NativeWorkerFailure { stage: 2, category: 12, native_code: i64::MIN };

        let primary = NativePanicPrimary::from_worker_failure(failure);

        assert!(record_report(&primary, None).is_success());
        DENY_CAPTURE.set(false);

        let session = TEST_SESSION.take().expect("the fixture retains its session");

        assert_eq!(session.capture_failure, None);

        assert_eq!(
            session.outcome.map(super::Observation::into_outcome),
            Some(TestOutcome::Panicked(TestPanicReport::new(
                TestPanicCause::WorkerFormationFailure(failure),
                None,
                ""
            ),))
        );
    }

    #[test]
    fn denied_capture_returns_failure_without_protocol_allocation() {
        extern "C" fn copy(_: usize, _: usize, _: *mut u8, _: usize) -> bray_runtime_abi::NativeRuntimeStatus {
            panic!("denied message admission must not invoke its provider")
        }

        TEST_SESSION.set(Some(session()));
        DENY_CAPTURE.set(true);

        let primary = NativePanicPrimary::new(
            NativePanicCause::MESSAGE,
            NativeSourceAnchor::unavailable(),
            NativePanicMessage::new(0, 1, Some(copy), None),
        );

        assert_eq!(
            record_report(&primary, None),
            bray_runtime_abi::NativeRuntimeStatus::RUNTIME_FAILURE
        );

        assert_eq!(
            TEST_SESSION.with_borrow(|session| {
                session
                    .as_ref()
                    .expect("fixture test-host session must be active")
                    .capture_failure
                    .map(TestInfrastructureFailure::kind)
            }),
            Some(TestInfrastructureFailureKind::PanicMessageStorage)
        );

        // A typed primary needs no callback-time string or shared allocation.
        assert!(record_report(&primary, Some(bray_runtime_abi::NativeTypeIdentity::new([29; 32]))).is_success());

        assert_eq!(
            record_report(&primary, Some(bray_runtime_abi::NativeTypeIdentity::new([30; 32]))),
            bray_runtime_abi::NativeRuntimeStatus::RUNTIME_FAILURE
        );

        record_outcome(&NativeRunOutcome::new(NativeRunState::CANCELLED, 0));
        DENY_CAPTURE.set(false);

        let result = TEST_SESSION.take().expect("fixture owner must contain the value being taken");

        assert_eq!(
            result.capture_failure.map(TestInfrastructureFailure::kind),
            Some(TestInfrastructureFailureKind::PanicMessageStorage)
        );

        assert!(result.suppressed.is_empty());

        assert_eq!(
            result.outcome.map(super::Observation::into_outcome),
            Some(TestOutcome::Cancelled(TestCancellationSource::Invocation))
        );
    }

    #[test]
    fn capture_copy_failure_returns_without_losing_the_provider_owner() {
        extern "C" fn copy(_: usize, _: usize, _: *mut u8, _: usize) -> bray_runtime_abi::NativeRuntimeStatus {
            bray_runtime_abi::NativeRuntimeStatus::RUNTIME_FAILURE
        }

        thread_local! {
            static RELEASES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        }

        extern "C" fn release(_: usize, _: usize, _: &mut NativeRunOutcome) {
            RELEASES.set(RELEASES.get() + 1);
        }

        TEST_SESSION.set(Some(session()));
        RELEASES.set(0);

        for _ in 0..2 {
            let primary = NativePanicPrimary::new(
                NativePanicCause::MESSAGE,
                NativeSourceAnchor::unavailable(),
                NativePanicMessage::new(1, 1, Some(copy), Some(release)),
            );

            assert_eq!(
                record_report(&primary, None),
                bray_runtime_abi::NativeRuntimeStatus::RUNTIME_FAILURE
            );

            drop(primary);
        }

        assert_eq!(RELEASES.get(), 2);

        assert_eq!(
            TEST_SESSION
                .take()
                .expect("fixture owner must contain the value being taken")
                .capture_failure,
            Some(TestInfrastructureFailure::new(
                TestInfrastructureFailureKind::PanicMessageCopy,
                Some(u64::from(bray_runtime_abi::NativeRuntimeStatus::RUNTIME_FAILURE.code())),
            ))
        );
    }

    #[test]
    fn results_over_a_protocol_bound_report_that_bound_instead_of_failing_to_write() {
        let message = "x".repeat(1024 * 1024 + 1);

        let result = bray_test_protocol::TestHostResult::after_cleanup(
            TestHostCommandId::from_bytes([1; 32]),
            TestCatalogDigest::from_bytes([2; 32]),
            TestOutcome::Panicked(TestPanicReport::new(TestPanicCause::Message, None, message)),
            bray_test_protocol::CapturedStream::captured(*b"kept", 0, None),
            bray_test_protocol::CapturedStream::discarded(),
        );

        let encoded = super::encode_result(&result);
        let decoded = bray_test_protocol::read_host_result(&mut encoded.as_slice()).expect("replacement decodes");

        let TestOutcome::InfrastructureFailed(failure) = decoded.outcome() else {
            panic!("the replacement reports an infrastructure failure: {decoded:?}");
        };

        let bray_test_protocol::TestInfrastructureFailureKind::ResultResourceLimit(limit) = failure.kind() else {
            panic!("the replacement reports the exceeded bound: {failure:?}");
        };

        assert_eq!(limit.actual, 1024 * 1024 + 1);
        assert_eq!(limit.maximum, 1024 * 1024);
        assert_eq!(decoded.command_id(), result.command_id());
        assert_eq!(decoded.standard_output().bytes(), b"kept");
    }
}
