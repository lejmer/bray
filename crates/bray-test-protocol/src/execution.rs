use std::sync::Arc;
use std::time::Duration;

use bray_base::shared_str;

use crate::{
    AssertionFailure, CapturedStream, ExplicitTestFailure, TestCapturePolicy, TestCatalogDigest, TestIdentity,
    TestSourceAnchor,
};

/// Unique identity of one admitted native host command.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TestHostCommandId([u8; 32]);

impl TestHostCommandId {
    /// Creates an identity from its exact 256-bit value.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the exact identity bytes.
    pub const fn bytes(self) -> [u8; 32] {
        self.0
    }
}

/// A control message sent to an active native test host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TestHostControl {
    /// Requests cooperative command cancellation.
    Cancel,
}

/// Stable nonnegative duration used by the runner protocol.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TestDuration(u64);

impl TestDuration {
    /// Creates a duration from an exact nanosecond count.
    pub const fn from_nanoseconds(nanoseconds: u64) -> Self {
        Self(nanoseconds)
    }

    /// Converts a host duration when its nanosecond count is representable.
    pub fn try_from_duration(duration: Duration) -> Option<Self> {
        u64::try_from(duration.as_nanos()).ok().map(Self)
    }

    /// Returns the exact protocol nanosecond count.
    pub const fn nanoseconds(self) -> u64 {
        self.0
    }

    /// Returns the corresponding host duration.
    pub const fn duration(self) -> Duration {
        Duration::from_nanos(self.0)
    }
}

/// Timeout behavior selected for one test invocation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TestTimeoutPolicy {
    /// No per-invocation timeout is enforced.
    Unlimited,
    /// Cooperative cancellation is requested after this duration.
    Limit(TestDuration),
}

/// Source of an explicit test cancellation outcome.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TestCancellationSource {
    /// The complete test command was cancelled.
    Command,
    /// One selected invocation was cancelled independently.
    Invocation,
}

/// Stable zero-based position of one entry in a published test catalog.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TestCatalogEntryId(u32);

impl TestCatalogEntryId {
    /// Creates an entry identity from its canonical catalog position.
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    /// Returns the zero-based catalog position.
    pub const fn value(self) -> u32 {
        self.0
    }
}

/// Stable identity of a recoverable error type crossing a test boundary.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TestErrorTypeIdentity(Arc<str>);

impl TestErrorTypeIdentity {
    /// Creates a nonempty durable type identity.
    pub fn try_new(identity: impl Into<Arc<str>>) -> Option<Self> {
        let identity = shared_str(identity);

        if identity.is_empty() {
            return None;
        }

        Some(Self(identity))
    }

    /// Creates the durable hexadecimal identity of a compiler-described cleanup error.
    pub fn from_digest(digest: [u8; 32]) -> Self {
        Self(shared_str(bray_base::lowercase_hex(&digest)))
    }

    /// Returns the durable type identity text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Stable panic category reported by one test root.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TestPanicCause {
    /// An explicit language panic.
    Message,
    /// A failed built-in assertion.
    Assertion,
    /// A panic caught at a runtime callback boundary.
    RuntimePanic,
    /// Storage could not be admitted.
    AllocationFailure,
    /// Native entry or its terminal cleanup failed.
    EntryFailure,
    /// A demanded worker could not establish its target thread or attachment.
    WorkerFormationFailure(bray_runtime_abi::NativeWorkerFailure),
    /// A requested memory layout exceeds the target address size.
    MemoryLayoutSizeOverflow,
    /// A requested memory layout requires unsupported alignment.
    MemoryLayoutUnsupportedAlignment,
}

/// Structured panic data crossing the native test-host boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TestPanicReport {
    cause: TestPanicCause,
    source: Option<TestSourceAnchor>,
    message: Arc<str>,
}

impl TestPanicReport {
    /// Creates a panic report without rendering user-facing prose.
    pub fn new(cause: TestPanicCause, source: Option<TestSourceAnchor>, message: impl Into<Arc<str>>) -> Self {
        Self { cause, source, message: shared_str(message) }
    }

    /// Returns the stable panic category.
    pub const fn cause(&self) -> TestPanicCause {
        self.cause
    }

    /// Returns the source occurrence when one was available.
    pub const fn source(&self) -> Option<TestSourceAnchor> {
        self.source
    }

    /// Returns the retained panic payload text.
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// Exit status of a test host that could not read the runner's command, its only channel before a result exists.
pub const TEST_HOST_COMMAND_UNREADABLE_EXIT_CODE: i32 = 121;

/// Exit status of a test host that rejected the command the runner sent.
///
/// The runner encodes the command itself, so the status reports a defect in the runner or a host that another
/// protocol revision built. The host writes the decode failure to its standard error first.
pub const TEST_HOST_COMMAND_REJECTED_EXIT_CODE: i32 = 123;

/// Exit status of a test host that rejected a control message the runner sent.
///
/// The host writes the decode failure to its standard error first.
pub const TEST_HOST_CONTROL_REJECTED_EXIT_CODE: i32 = 124;

/// Exit status of a test host that could not write its result for the runner.
pub const TEST_HOST_RESULT_UNWRITABLE_EXIT_CODE: i32 = 122;

/// Stable category for a test-host or runner infrastructure failure.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TestInfrastructureFailureKind {
    /// The test entry returned an error, but the command declares no error type for it.
    EntryErrorWithoutDeclaredType,
    /// The test runtime reported a failure. The detail code is the native status when the runtime supplied one.
    RuntimeFailure,
    /// A host-process operation that the runner performs failed. The runner reports this itself.
    HostOperation(TestHostOperationFailure),
    /// The host exited unsuccessfully without a readable result and without a status that names a protocol step.
    HostExitedUnsuccessfully,
    /// The host could not reserve storage to retain a suppressed outcome.
    SuppressedOutcomeStorage,
    /// The host could not reserve storage to retain a panic message.
    PanicMessageStorage,
    /// The host could not copy a panic message. The detail code is the native status.
    PanicMessageCopy,
    /// The test entry finished without recording an outcome.
    EntryWithoutOutcome,
    /// The host's result file does not exist after the host exited.
    ResultFileMissing,
    /// The host's result file is empty after the host exited.
    ResultFileEmpty,
    /// Runtime cleanup after the test entry failed, with the number of failures per cause.
    Cleanup(TestCleanupFailures),
    /// The host did not stop within the grace period after its timeout. The detail code is that period in
    /// milliseconds.
    ForcedAfterTimeout,
    /// The host did not stop within the grace period after a cancellation request. The detail code is that period in
    /// milliseconds.
    ForcedAfterCancellation,
    /// The host could not read the runner's command from its input stream.
    HostCommandUnreadable,
    /// The host rejected the command that the runner sent.
    HostCommandRejected,
    /// The host rejected a control message that the runner sent.
    HostControlRejected,
    /// The host could not write its result for the runner.
    HostResultUnwritable,
    /// The host's result names another command than the runner sent.
    ResultCommandMismatch,
    /// The host's result names another test catalog than the runner's command.
    ResultCatalogMismatch,
    /// The host's result file does not follow the protocol encoding.
    ResultMalformed(bray_diagnostics::DiagnosticTestProtocolMalformed),
    /// The host's result uses a protocol version this runner does not support. The detail code is that version.
    ResultUnsupportedVersion,
    /// The host's result exceeds a protocol bound.
    ResultResourceLimit(bray_diagnostics::DiagnosticTestProtocolLimitExceeded),
    /// Execution services for a test timeout could not be formed or retained.
    TimeoutRuntime,
    /// A timeout's native cancellation callback backing could not be admitted.
    TimeoutCallbackResources,
    /// A relative timeout cannot be represented in target nanoseconds.
    TimeoutDeadlineOverflow,
    /// The configured pending timeout capacity was reached.
    TimeoutCapacity,
    /// Pending timeout storage could not be admitted.
    TimeoutStorage,
    /// Pending timeout identities were exhausted.
    TimeoutIdentityExhausted,
    /// Timeout admission has closed.
    TimeoutClosed,
    /// The target monotonic clock failed with its original platform cause.
    TimeoutClock(bray_runtime_abi::NativePlatformStatus),
}

/// Failed cleanups of one cause, with the status of the first failure when the cause reports one.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct TestCleanupCause {
    /// Number of failed cleanups.
    pub count: u32,
    /// Status of the first failure, absent when the cause reports none or nothing failed.
    pub first_status: Option<u32>,
}

impl TestCleanupCause {
    /// Counts failed cleanups, keeping the status of the first failure.
    pub fn record(&mut self, count: u32, status: Option<u32>) {
        if self.count == 0 {
            self.first_status = status;
        }

        self.count = self.count.saturating_add(count);
    }
}

/// Runtime cleanup failures per cause after one test entry.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct TestCleanupFailures {
    /// Execution scopes that could not be retired. The status is a runtime status code.
    pub execution_scopes: TestCleanupCause,
    /// Thread attachments that could not be released. The status is the attachment exit code.
    pub thread_attachments: TestCleanupCause,
    /// Retained runtime owners that could not be released. This cause reports no status.
    pub retained_owners: TestCleanupCause,
    /// Failed runtime steps around the test entry, before or after it. The status comes from whichever step failed, so
    /// it has no single code space.
    pub entry_continuations: TestCleanupCause,
    /// Product task entries that could not be retired. The status is a runtime status code.
    pub product_task_entries: TestCleanupCause,
    /// Rejected timeout registrations that could not be released. The status is a runtime status code.
    pub timeout_registrations: TestCleanupCause,
}

impl TestCleanupFailures {
    /// Returns the number of failures across every cause.
    pub const fn total(self) -> u64 {
        self.execution_scopes.count as u64
            + self.thread_attachments.count as u64
            + self.retained_owners.count as u64
            + self.entry_continuations.count as u64
            + self.product_task_entries.count as u64
            + self.timeout_registrations.count as u64
    }
}

/// Native termination observed after a test host stopped.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[cfg_attr(feature = "serialization", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serialization", serde(tag = "kind", rename_all = "snake_case"))]
pub enum TestHostTermination {
    /// The host returned a native exit code.
    ExitCode {
        /// Signed native exit code, preserving the host's complete value.
        code: i32,
    },
    /// The host was terminated by a native signal.
    Signal {
        /// Native signal number.
        signal: i64,
    },
}

/// A host-process operation that the runner performs for one invocation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TestHostOperation {
    /// Starting the host process.
    Start,
    /// Sending the invocation command to the host.
    SendCommand,
    /// Checking whether the host has exited.
    CheckStatus,
    /// Stopping a host that did not exit by itself.
    Stop,
    /// Waiting for a stopped host to exit.
    Wait,
    /// Creating the file the host writes its result to.
    CreateResultFile,
    /// Reading the file the host wrote its result to.
    ReadResultFile,
}

/// A host-process operation that failed on the runner side, with the platform's failure.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TestHostOperationFailure {
    /// The operation that failed.
    pub operation: TestHostOperation,
    /// The failure the platform reported.
    pub failure: bray_diagnostics::DiagnosticProjectProcessFailure,
}

/// Structured infrastructure failure without rendered user-facing text.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TestInfrastructureFailure {
    kind: TestInfrastructureFailureKind,
    detail_code: Option<u64>,
    host_termination: Option<TestHostTermination>,
}

impl TestInfrastructureFailure {
    /// Creates an infrastructure failure with an optional domain-specific code.
    pub const fn new(kind: TestInfrastructureFailureKind, detail_code: Option<u64>) -> Self {
        Self { kind, detail_code, host_termination: None }
    }

    /// Creates the runner's failure for a host-process operation that failed.
    pub const fn host_operation(failure: TestHostOperationFailure) -> Self {
        Self::new(TestInfrastructureFailureKind::HostOperation(failure), None)
    }

    /// Retains native termination alongside the failure that prevented a host result.
    pub const fn with_host_termination(self, termination: TestHostTermination) -> Self {
        Self { host_termination: Some(termination), ..self }
    }

    /// Returns the native termination when the runner observed a stopped host.
    pub const fn host_termination(self) -> Option<TestHostTermination> {
        self.host_termination
    }

    /// Returns the stable failure category.
    pub const fn kind(self) -> TestInfrastructureFailureKind {
        self.kind
    }

    /// Returns the optional domain-specific code.
    pub const fn detail_code(self) -> Option<u64> {
        self.detail_code
    }
}

/// Terminal semantic outcome of one test invocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TestOutcome {
    /// The test returned normally without an error.
    Passed,
    /// The test returned a recoverable error value.
    ReturnedError {
        /// Durable identity of the concrete error type.
        error_type: TestErrorTypeIdentity,
        /// Source of the cleanup operation when this is a cleanup error.
        source: Option<TestSourceAnchor>,
        /// Formatted value when checked formatting support exists.
        formatted_value: Option<Arc<str>>,
    },
    /// `std.testing.fail` terminated the test.
    ExplicitFailure(ExplicitTestFailure),
    /// A built-in assertion failed.
    AssertionFailure(AssertionFailure),
    /// A panic crossed the isolated test root.
    Panicked(TestPanicReport),
    /// The invocation exceeded its configured limit and completed cancellation cleanup.
    TimedOut(TestDuration),
    /// Explicit cancellation completed normally.
    Cancelled(TestCancellationSource),
    /// The host or protocol could not complete the invocation contract.
    InfrastructureFailed(TestInfrastructureFailure),
}

/// Immutable runner instructions for one selected test invocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TestInvocationPlan {
    identity: TestIdentity,
    timeout: TestTimeoutPolicy,
    capture: TestCapturePolicy,
}

/// One admitted invocation command sent to a native product host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TestHostCommand {
    id: TestHostCommandId,
    catalog_digest: TestCatalogDigest,
    entry: TestCatalogEntryId,
    timeout: TestTimeoutPolicy,
    capture: TestCapturePolicy,
    error_type: Option<TestErrorTypeIdentity>,
}

impl TestHostCommand {
    /// Creates the complete bounded policy for one native host invocation.
    pub fn new(
        id: TestHostCommandId,
        catalog_digest: TestCatalogDigest,
        entry: TestCatalogEntryId,
        timeout: TestTimeoutPolicy,
        capture: TestCapturePolicy,
        error_type: Option<TestErrorTypeIdentity>,
    ) -> Self {
        Self {
            id,
            catalog_digest,
            entry,
            timeout,
            capture,
            error_type,
        }
    }

    /// Returns the unique command identity.
    pub const fn id(&self) -> TestHostCommandId {
        self.id
    }

    /// Returns the catalog digest selected by the runner.
    pub const fn catalog_digest(&self) -> TestCatalogDigest {
        self.catalog_digest
    }

    /// Returns the selected entry's canonical catalog position.
    pub const fn entry(&self) -> TestCatalogEntryId {
        self.entry
    }

    /// Returns the invocation timeout policy.
    pub const fn timeout(&self) -> TestTimeoutPolicy {
        self.timeout
    }

    /// Returns the invocation stream policy.
    pub const fn capture(&self) -> TestCapturePolicy {
        self.capture
    }

    /// Returns the checked recoverable error type for a fallible test entry.
    pub const fn error_type(&self) -> Option<&TestErrorTypeIdentity> {
        self.error_type.as_ref()
    }
}

/// Terminal native host state before the runner attaches a test identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TestHostResult {
    command_id: TestHostCommandId,
    catalog_digest: TestCatalogDigest,
    outcome: TestOutcome,
    suppressed: Vec<TestOutcome>,
    standard_output: CapturedStream,
    standard_error: CapturedStream,
}

impl TestHostResult {
    /// Creates one result after test-local cleanup has completed.
    pub const fn after_cleanup(
        command_id: TestHostCommandId,
        catalog_digest: TestCatalogDigest,
        outcome: TestOutcome,
        standard_output: CapturedStream,
        standard_error: CapturedStream,
    ) -> Self {
        Self {
            command_id,
            catalog_digest,
            outcome,
            suppressed: Vec::new(),
            standard_output,
            standard_error,
        }
    }

    /// Returns the command identity that produced this result.
    pub const fn command_id(&self) -> TestHostCommandId {
        self.command_id
    }

    /// Returns the catalog digest used by the host command.
    pub const fn catalog_digest(&self) -> TestCatalogDigest {
        self.catalog_digest
    }

    /// Attaches independent observations in encounter order after the primary outcome.
    pub fn with_suppressed(mut self, suppressed: Vec<TestOutcome>) -> Self {
        self.suppressed = suppressed;

        self
    }

    /// Returns the ordered incidents observed after the primary outcome.
    pub fn suppressed(&self) -> &[TestOutcome] {
        &self.suppressed
    }

    /// Returns the terminal semantic outcome.
    pub const fn outcome(&self) -> &TestOutcome {
        &self.outcome
    }

    /// Returns completed standard-output state.
    pub const fn standard_output(&self) -> &CapturedStream {
        &self.standard_output
    }

    /// Returns completed standard-error state.
    pub const fn standard_error(&self) -> &CapturedStream {
        &self.standard_error
    }

    /// Attaches the runner-owned stable identity.
    pub fn into_invocation_result(self, identity: TestIdentity) -> TestInvocationResult {
        TestInvocationResult::after_cleanup(identity, self.outcome, self.standard_output, self.standard_error)
            .with_suppressed(self.suppressed)
    }
}

impl TestInvocationPlan {
    /// Creates one invocation plan after selection and admission policy are known.
    pub const fn new(identity: TestIdentity, timeout: TestTimeoutPolicy, capture: TestCapturePolicy) -> Self {
        Self { identity, timeout, capture }
    }

    /// Returns the selected test identity.
    pub const fn identity(&self) -> &TestIdentity {
        &self.identity
    }

    /// Returns the selected timeout behavior.
    pub const fn timeout(&self) -> TestTimeoutPolicy {
        self.timeout
    }

    /// Returns the selected stream behavior.
    pub const fn capture(&self) -> TestCapturePolicy {
        self.capture
    }
}

/// Completed immutable result for one invocation after test-local cleanup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TestInvocationResult {
    identity: TestIdentity,
    outcome: TestOutcome,
    suppressed: Vec<TestOutcome>,
    standard_output: CapturedStream,
    standard_error: CapturedStream,
    duration: Option<TestDuration>,
}

impl TestInvocationResult {
    /// Creates a terminal result after the invocation and its cleanup have completed.
    pub const fn after_cleanup(
        identity: TestIdentity,
        outcome: TestOutcome,
        standard_output: CapturedStream,
        standard_error: CapturedStream,
    ) -> Self {
        Self {
            identity,
            outcome,
            suppressed: Vec::new(),
            standard_output,
            standard_error,
            duration: None,
        }
    }

    /// Returns a new result carrying its runner-observed execution duration.
    pub const fn with_duration(mut self, duration: TestDuration) -> Self {
        self.duration = Some(duration);

        self
    }

    /// Returns the exact selected test identity.
    pub const fn identity(&self) -> &TestIdentity {
        &self.identity
    }

    /// Attaches independent observations in encounter order after the primary outcome.
    pub fn with_suppressed(mut self, suppressed: Vec<TestOutcome>) -> Self {
        self.suppressed = suppressed;

        self
    }

    /// Returns the ordered incidents observed after the primary outcome.
    pub fn suppressed(&self) -> &[TestOutcome] {
        &self.suppressed
    }

    /// Returns the terminal semantic outcome.
    pub const fn outcome(&self) -> &TestOutcome {
        &self.outcome
    }

    /// Returns completed standard-output state.
    pub const fn standard_output(&self) -> &CapturedStream {
        &self.standard_output
    }

    /// Returns completed standard-error state.
    pub const fn standard_error(&self) -> &CapturedStream {
        &self.standard_error
    }

    /// Returns the runner-observed execution duration when one was measured.
    pub const fn duration(&self) -> Option<TestDuration> {
        self.duration
    }
}

#[cfg(test)]
mod tests {
    use bray_symbols::{ModulePathKey, SymbolName};

    use super::{TestDuration, TestInvocationPlan, TestTimeoutPolicy};
    use crate::test_support::product;
    use crate::{TestCaptureLimits, TestCapturePolicy, TestDeclarationPath, TestIdentity};

    #[test]
    fn invocation_plans_retain_typed_timeout_and_capture_policy() {
        let module =
            ModulePathKey::try_new(["example", "tests"]).unwrap_or_else(|_| panic!("test module path must be valid"));

        let name = SymbolName::try_new("runs").unwrap_or_else(|| panic!("test name must be valid"));

        let identity = TestIdentity::new(product(), TestDeclarationPath::new(module, name));
        let timeout = TestDuration::from_nanoseconds(2_000_000);

        let plan = TestInvocationPlan::new(
            identity.clone(),
            TestTimeoutPolicy::Limit(timeout),
            TestCapturePolicy::Captured(TestCaptureLimits::new(4096, 6144)),
        );

        assert_eq!(plan.identity(), &identity);
        assert_eq!(plan.timeout(), TestTimeoutPolicy::Limit(timeout));

        assert_eq!(plan.capture(), TestCapturePolicy::Captured(TestCaptureLimits::new(4096, 6144)));
    }
}
