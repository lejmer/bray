use std::collections::BTreeMap;

use bray_base::lowercase_hex;
use bray_diagnostics::{
    DiagnosticBag, DiagnosticDocumentParseKind, DiagnosticProjectCommandFailure, DiagnosticProjectOperation,
};
use bray_messages::{
    ProgressField, TestReportActivity, TestReportLineKind, TestReportMessageRenderer, TestReportOutcome,
    TestReportSummaryStatus,
};
use bray_test_protocol::{
    CapturedStream, CapturedStreamPolicy, TestCancellationSource, TestCommandReport, TestHostTermination,
    TestInfrastructureFailureKind, TestInvocationResult, TestOutcome, TestPanicCause, TestProductReport,
    TestSourceAnchor,
};
use bray_tooling::OutputFormat;
use serde::Serialize;
use serde::ser::SerializeStruct;

use super::model::LoadedTestHost;
use crate::tack::error::operation_diagnostics;
use crate::tack::progress::{ProgressVisualState, max_column_width, padded, render_plain_line};

pub(super) fn product_reports(hosts: &[LoadedTestHost], results: Vec<TestInvocationResult>) -> Vec<TestProductReport> {
    let mut results = results
        .into_iter()
        .map(|result| (result.identity().product().clone(), result))
        .fold(BTreeMap::<_, Vec<_>>::new(), |mut results, (product, result)| {
            results.entry(product).or_default().push(result);

            results
        });

    hosts
        .iter()
        .map(|host| {
            TestProductReport::new(
                host.catalog.product().clone(),
                host.digest,
                results.remove(host.catalog.product()).unwrap_or_default(),
            )
        })
        .collect()
}

pub(super) fn render_report(
    report: &TestCommandReport,
    build: &TestBuildProvenance,
    output_format: OutputFormat,
    show_output: bool,
    interactive: bool,
) -> Result<String, DiagnosticBag> {
    match output_format {
        OutputFormat::Text => Ok(render_text_report(report, show_output, interactive)),
        OutputFormat::Json => serialize_json_report(&JsonTestCommandReport::new(report, build)),
    }
}

pub(super) fn render_batch_report(
    reports: &[(String, TestCommandReport)],
    build: &TestBuildProvenance,
) -> Result<String, DiagnosticBag> {
    serialize_json_report(&JsonTestBatchReport::new(reports, build))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TestBuildProvenance {
    reused: bool,
    products: Vec<TestProductGeneration>,
    diagnostics: Vec<serde_json::Value>,
}

impl TestBuildProvenance {
    pub(crate) const fn new(reused: bool) -> Self {
        Self {
            reused,
            products: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    /// Records the structured diagnostics, such as warnings, that the successful compiler builds reported.
    pub(crate) fn set_diagnostics(&mut self, diagnostics: Vec<serde_json::Value>) {
        self.diagnostics = diagnostics;
    }

    pub(crate) fn push(&mut self, product: String, generation: String) {
        self.products.push(TestProductGeneration { product, generation });
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct TestProductGeneration {
    product: String,
    generation: String,
}

fn serialize_json_report(report: &impl Serialize) -> Result<String, DiagnosticBag> {
    serde_json::to_string_pretty(report)
        .map(|report| format!("{report}\n"))
        .map_err(|error| {
            operation_diagnostics(DiagnosticProjectCommandFailure::Document {
                operation: DiagnosticProjectOperation::TestReportJson,
                path: None,
                problem: DiagnosticDocumentParseKind::Serialization,
                detail: Some(bray_diagnostics::DiagnosticForeignText::of(&error)),
            })
        })
}

fn render_text_report(report: &TestCommandReport, show_output: bool, interactive: bool) -> String {
    if interactive {
        return String::new();
    }

    let renderer = TestReportMessageRenderer::english();

    let results = report
        .products()
        .iter()
        .flat_map(TestProductReport::results)
        .collect::<Vec<_>>();

    let mut output = String::new();

    let (operation_width, subject_width) = append_result_rows(&mut output, &renderer, report, &results);

    output.push_str(&render_details(report, show_output));

    append_summary(&mut output, &renderer, report, operation_width, subject_width);

    output
}

pub(super) fn render_details(report: &TestCommandReport, show_output: bool) -> String {
    let renderer = TestReportMessageRenderer::english();
    let mut output = String::new();

    for result in report.products().iter().flat_map(TestProductReport::results) {
        let identity = result.identity().to_string();

        let admission = match result.outcome() {
            TestOutcome::Panicked(report) => renderer.worker_failure(&identity, report),
            TestOutcome::InfrastructureFailed(failure) => Some(renderer.infrastructure_failure(&identity, *failure)),
            _ => None,
        };

        if let Some(detail) = admission {
            output.push_str(&detail);
            output.push('\n');
        }

        if let TestOutcome::InfrastructureFailed(failure) = result.outcome()
            && let Some(termination) = failure.host_termination()
        {
            let identity = result.identity().to_string();

            let detail = match termination {
                TestHostTermination::ExitCode { code } => renderer.host_exit_code(&identity, code),
                TestHostTermination::Signal { signal } => renderer.host_signal(&identity, signal),
            };

            output.push_str(&detail);
            output.push('\n');
        }

        if show_output || !matches!(result.outcome(), TestOutcome::Passed) {
            append_captured_stream(&mut output, &renderer, result.standard_output(), false);
            append_captured_stream(&mut output, &renderer, result.standard_error(), true);
        }
    }

    output
}

fn append_result_rows(
    output: &mut String,
    renderer: &TestReportMessageRenderer,
    report: &TestCommandReport,
    results: &[&TestInvocationResult],
) -> (usize, usize) {
    output.push('\n');
    output.push_str(&renderer.heading(report.selection().selected()));
    output.push('\n');

    let operation_width = operation_width(*renderer);

    let identities = results.iter().map(|result| result.identity().to_string()).collect::<Vec<_>>();

    let subject_width = max_column_width(identities.iter().map(String::as_str));

    for (result, identity) in results.iter().zip(identities) {
        let outcome = report_outcome(result.outcome());

        let duration = result.duration().map(|duration| renderer.duration(duration.duration()));

        let line =
            render_plain_line(
                renderer.fields(TestReportLineKind::Result),
                outcome_state(outcome),
                |field| match field {
                    ProgressField::Operation => Some(padded(renderer.result_operation(outcome), operation_width)),
                    ProgressField::Subject => Some(padded(&identity, subject_width)),
                    ProgressField::Duration => duration.clone(),
                    ProgressField::Path
                    | ProgressField::Bar
                    | ProgressField::Percentage
                    | ProgressField::Count
                    | ProgressField::Detail => None,
                },
            );

        output.push_str(&line);
        output.push('\n');
    }

    (operation_width, subject_width)
}

fn append_summary(
    output: &mut String,
    renderer: &TestReportMessageRenderer,
    report: &TestCommandReport,
    operation_width: usize,
    subject_width: usize,
) {
    let status = summary_status(report.succeeded());
    let counts = report.counts();

    let detail = renderer.summary_counts(counts.passed(), counts.failed(), report.selection().filtered_out());

    let duration = report.duration().map(|duration| renderer.duration(duration.duration()));

    let line =
        render_plain_line(
            renderer.fields(TestReportLineKind::Summary),
            summary_state(status),
            |field| match field {
                ProgressField::Operation => Some(padded(renderer.summary_operation(status), operation_width)),
                ProgressField::Detail => Some(padded(&detail, subject_width)),
                ProgressField::Duration => duration.clone(),
                ProgressField::Subject
                | ProgressField::Path
                | ProgressField::Bar
                | ProgressField::Percentage
                | ProgressField::Count => None,
            },
        );

    output.push_str(&line);
    output.push('\n');
}

fn append_captured_stream(
    output: &mut String,
    renderer: &TestReportMessageRenderer,
    stream: &CapturedStream,
    standard_error: bool,
) {
    if stream.bytes().is_empty() {
        return;
    }

    output.push_str("--- ");
    output.push_str(renderer.captured_stream(standard_error));
    output.push_str(" ---\n");
    output.push_str(&String::from_utf8_lossy(stream.bytes()));

    if !output.ends_with('\n') {
        output.push('\n');
    }
}

pub(super) const fn report_outcome(outcome: &TestOutcome) -> TestReportOutcome {
    match outcome {
        TestOutcome::Passed => TestReportOutcome::Passed,
        TestOutcome::ReturnedError { .. } => TestReportOutcome::ReturnedError,
        TestOutcome::ExplicitFailure(_) => TestReportOutcome::ExplicitFailure,
        TestOutcome::AssertionFailure(_) => TestReportOutcome::AssertionFailure,
        TestOutcome::Panicked(_) => TestReportOutcome::Panicked,
        TestOutcome::TimedOut(_) => TestReportOutcome::TimedOut,
        TestOutcome::Cancelled(_) => TestReportOutcome::Cancelled,
        TestOutcome::InfrastructureFailed(_) => TestReportOutcome::InfrastructureFailed,
    }
}

#[derive(Serialize)]
struct JsonTestCommandReport<'report> {
    format: u32,
    diagnostics: &'report [serde_json::Value],
    build: JsonTestBuildProvenance<'report>,
    selection: JsonTestSelectionSummary,
    products: Vec<JsonTestProductReport<'report>>,
    summary: JsonTestOutcomeCounts,
    duration_nanoseconds: Option<u64>,
}

#[derive(Serialize)]
struct JsonTestBatchReport<'report> {
    format: u32,
    diagnostics: &'report [serde_json::Value],
    build: JsonTestBuildProvenance<'report>,
    plans: Vec<JsonTestBatchPlanReport<'report>>,
}

impl<'report> JsonTestBatchReport<'report> {
    fn new(reports: &'report [(String, TestCommandReport)], build: &'report TestBuildProvenance) -> Self {
        Self {
            format: 1,
            diagnostics: &build.diagnostics,
            build: build.into(),
            plans: reports
                .iter()
                .map(|(identity, report)| JsonTestBatchPlanReport {
                    identity,
                    succeeded: report.succeeded(),
                    report: JsonTestCommandReport::new(report, build),
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
struct JsonTestBatchPlanReport<'report> {
    identity: &'report str,
    succeeded: bool,
    report: JsonTestCommandReport<'report>,
}

impl<'report> JsonTestCommandReport<'report> {
    fn new(report: &'report TestCommandReport, build: &'report TestBuildProvenance) -> Self {
        let selection = report.selection();
        let counts = report.counts();

        Self {
            format: 1,
            diagnostics: &build.diagnostics,
            build: build.into(),
            selection: JsonTestSelectionSummary {
                discovered: selection.discovered(),
                selected: selection.selected(),
                filtered_out: selection.filtered_out(),
            },
            products: report.products().iter().map(Into::into).collect(),
            summary: JsonTestOutcomeCounts { passed: counts.passed(), failed: counts.failed() },
            duration_nanoseconds: report.duration().map(|duration| duration.nanoseconds()),
        }
    }
}

#[derive(Serialize)]
struct JsonTestBuildProvenance<'report> {
    reused: bool,
    compilation: bool,
    emission: bool,
    linking: bool,
    products: &'report [TestProductGeneration],
}

impl<'report> From<&'report TestBuildProvenance> for JsonTestBuildProvenance<'report> {
    fn from(build: &'report TestBuildProvenance) -> Self {
        Self {
            reused: build.reused,
            compilation: !build.reused,
            emission: !build.reused,
            linking: !build.reused,
            products: &build.products,
        }
    }
}

#[derive(Serialize)]
struct JsonTestSelectionSummary {
    discovered: usize,
    selected: usize,
    filtered_out: usize,
}

#[derive(Serialize)]
struct JsonTestOutcomeCounts {
    passed: usize,
    failed: usize,
}

#[derive(Serialize)]
struct JsonTestProductReport<'report> {
    package: &'report str,
    product: &'report str,
    catalog_digest: String,
    tests: Vec<JsonTestResult<'report>>,
}

impl<'report> From<&'report TestProductReport> for JsonTestProductReport<'report> {
    fn from(report: &'report TestProductReport) -> Self {
        Self {
            package: report.product().package().as_str(),
            product: report.product().name(),
            catalog_digest: lowercase_hex(&report.catalog_digest().bytes()),
            tests: report.results().iter().map(Into::into).collect(),
        }
    }
}

#[derive(Serialize)]
struct JsonTestResult<'report> {
    identity: String,
    outcome: JsonTestOutcome<'report>,
    suppressed: Vec<JsonTestOutcome<'report>>,
    stdout: JsonCapturedStream<'report>,
    stderr: JsonCapturedStream<'report>,
    duration_nanoseconds: Option<u64>,
}

impl<'report> From<&'report TestInvocationResult> for JsonTestResult<'report> {
    fn from(result: &'report TestInvocationResult) -> Self {
        Self {
            identity: result.identity().to_string(),
            outcome: result.outcome().into(),
            suppressed: result.suppressed().iter().map(Into::into).collect(),
            stdout: result.standard_output().into(),
            stderr: result.standard_error().into(),
            duration_nanoseconds: result.duration().map(|duration| duration.nanoseconds()),
        }
    }
}

pub(super) fn operation_width(renderer: TestReportMessageRenderer) -> usize {
    let activities = [TestReportActivity::Waiting, TestReportActivity::Running]
        .map(|activity| renderer.activity_operation(activity));

    let outcomes = [
        TestReportOutcome::Passed,
        TestReportOutcome::ReturnedError,
        TestReportOutcome::ExplicitFailure,
        TestReportOutcome::AssertionFailure,
        TestReportOutcome::Panicked,
        TestReportOutcome::TimedOut,
        TestReportOutcome::Cancelled,
        TestReportOutcome::InfrastructureFailed,
    ]
    .map(|outcome| renderer.result_operation(outcome));

    activities
        .into_iter()
        .chain(outcomes)
        .map(|operation| operation.chars().count())
        .max()
        .unwrap_or(0)
}

pub(super) const fn outcome_state(outcome: TestReportOutcome) -> ProgressVisualState {
    match outcome {
        TestReportOutcome::Passed => ProgressVisualState::Complete,
        TestReportOutcome::ReturnedError
        | TestReportOutcome::ExplicitFailure
        | TestReportOutcome::AssertionFailure
        | TestReportOutcome::Panicked
        | TestReportOutcome::TimedOut
        | TestReportOutcome::Cancelled
        | TestReportOutcome::InfrastructureFailed => ProgressVisualState::Failed,
    }
}

pub(super) const fn summary_status(succeeded: bool) -> TestReportSummaryStatus {
    if succeeded {
        TestReportSummaryStatus::Finished
    } else {
        TestReportSummaryStatus::Failed
    }
}

pub(super) const fn summary_state(status: TestReportSummaryStatus) -> ProgressVisualState {
    match status {
        TestReportSummaryStatus::Finished => ProgressVisualState::Complete,
        TestReportSummaryStatus::Failed => ProgressVisualState::Failed,
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum JsonTestOutcome<'report> {
    Passed,
    ReturnedError {
        error_type: &'report str,
        source: Option<JsonSourceAnchor>,
        formatted_value: Option<&'report str>,
    },
    ExplicitFailure {
        source: Option<JsonSourceAnchor>,
        message: &'report str,
    },
    AssertionFailure {
        source: JsonSourceAnchor,
        message: Option<&'report str>,
    },
    Panicked {
        cause: &'static str,
        #[serde(skip_serializing_if = "Option::is_none", serialize_with = "serialize_worker_failure")]
        worker_failure: Option<bray_runtime_abi::NativeWorkerFailure>,
        source: Option<JsonSourceAnchor>,
        message: &'report str,
    },
    TimedOut {
        nanoseconds: u64,
    },
    Cancelled {
        source: &'static str,
    },
    InfrastructureFailed {
        failure: &'static str,
        #[serde(skip_serializing_if = "Option::is_none", serialize_with = "serialize_platform_failure")]
        platform_failure: Option<bray_runtime_abi::NativePlatformStatus>,
        detail_code: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        protocol_failure: Option<serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cleanup_failures: Option<JsonCleanupFailures>,
        host_termination: Option<TestHostTermination>,
    },
}

impl<'report> From<&'report TestOutcome> for JsonTestOutcome<'report> {
    fn from(outcome: &'report TestOutcome) -> Self {
        match outcome {
            TestOutcome::Passed => Self::Passed,
            TestOutcome::ReturnedError { error_type, source, formatted_value } => Self::ReturnedError {
                error_type: error_type.as_str(),
                source: source.map(Into::into),
                formatted_value: formatted_value.as_deref(),
            },
            TestOutcome::ExplicitFailure(failure) => Self::ExplicitFailure {
                source: failure.source().map(Into::into),
                message: failure.message(),
            },
            TestOutcome::AssertionFailure(failure) => Self::AssertionFailure {
                source: failure.source().into(),
                message: failure.message(),
            },
            TestOutcome::Panicked(report) => Self::Panicked {
                cause: panic_cause(report.cause()),
                worker_failure: match report.cause() {
                    TestPanicCause::WorkerFormationFailure(failure) => Some(failure),
                    _ => None,
                },
                source: report.source().map(Into::into),
                message: report.message(),
            },
            TestOutcome::TimedOut(limit) => Self::TimedOut { nanoseconds: limit.nanoseconds() },
            TestOutcome::Cancelled(source) => Self::Cancelled { source: cancellation_source(*source) },
            TestOutcome::InfrastructureFailed(failure) => Self::InfrastructureFailed {
                failure: infrastructure_failure(failure.kind()),
                platform_failure: match failure.kind() {
                    TestInfrastructureFailureKind::TimeoutClock(status) => Some(status),
                    _ => None,
                },
                detail_code: failure.detail_code(),
                protocol_failure: match failure.kind() {
                    TestInfrastructureFailureKind::ResultMalformed(failure) => {
                        Some(bray_tooling::test_protocol_malformed_json(failure))
                    }
                    TestInfrastructureFailureKind::ResultResourceLimit(limit) => {
                        Some(bray_tooling::test_protocol_limit_json(limit))
                    }
                    _ => None,
                },
                cleanup_failures: match failure.kind() {
                    TestInfrastructureFailureKind::Cleanup(failures) => Some(failures.into()),
                    _ => None,
                },
                host_termination: failure.host_termination(),
            },
        }
    }
}

/// Every cleanup cause with its count and first status, zeros included, so the shape stays stable.
#[derive(Serialize)]
struct JsonCleanupFailures {
    execution_scopes: JsonCleanupCause,
    thread_attachments: JsonCleanupCause,
    retained_owners: JsonCleanupCause,
    entry_continuations: JsonCleanupCause,
    product_task_entries: JsonCleanupCause,
    timeout_registrations: JsonCleanupCause,
}

#[derive(Serialize)]
struct JsonCleanupCause {
    count: u32,
    first_status: Option<u32>,
}

impl From<bray_test_protocol::TestCleanupCause> for JsonCleanupCause {
    fn from(cause: bray_test_protocol::TestCleanupCause) -> Self {
        Self {
            count: cause.count,
            first_status: cause.first_status,
        }
    }
}

impl From<bray_test_protocol::TestCleanupFailures> for JsonCleanupFailures {
    fn from(failures: bray_test_protocol::TestCleanupFailures) -> Self {
        Self {
            execution_scopes: failures.execution_scopes.into(),
            thread_attachments: failures.thread_attachments.into(),
            retained_owners: failures.retained_owners.into(),
            entry_continuations: failures.entry_continuations.into(),
            product_task_entries: failures.product_task_entries.into(),
            timeout_registrations: failures.timeout_registrations.into(),
        }
    }
}

fn serialize_worker_failure<S: serde::Serializer>(
    failure: &Option<bray_runtime_abi::NativeWorkerFailure>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let Some(failure) = failure else {
        return serializer.serialize_none();
    };

    let mut value = serializer.serialize_struct("WorkerFormationFailure", 3)?;

    value.serialize_field("stage", &failure.stage)?;
    value.serialize_field("category", &failure.category)?;
    value.serialize_field("native_code", &failure.native_code)?;

    value.end()
}

fn serialize_platform_failure<S: serde::Serializer>(
    failure: &Option<bray_runtime_abi::NativePlatformStatus>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let Some(failure) = failure else {
        return serializer.serialize_none();
    };

    let mut value = serializer.serialize_struct("PlatformFailure", 2)?;

    value.serialize_field("category", &failure.category())?;
    value.serialize_field("native_code", &failure.native_code())?;

    value.end()
}

#[derive(Serialize)]
struct JsonCapturedStream<'report> {
    policy: &'static str,
    bytes: &'report [u8],
    truncated: bool,
    discarded_byte_count: u64,
    failure: Option<JsonStreamFailure>,
}

impl<'report> From<&'report CapturedStream> for JsonCapturedStream<'report> {
    fn from(stream: &'report CapturedStream) -> Self {
        Self {
            policy: stream_policy(stream.policy()),
            bytes: stream.bytes(),
            truncated: stream.truncated(),
            discarded_byte_count: stream.discarded_byte_count(),
            failure: stream.failure().map(|failure| JsonStreamFailure {
                kind: stream_failure(failure.kind()),
                platform_code: failure.platform_code(),
            }),
        }
    }
}

#[derive(Serialize)]
struct JsonStreamFailure {
    kind: &'static str,
    platform_code: Option<i64>,
}

#[derive(Clone, Serialize)]
struct JsonSourceAnchor {
    package: String,
    source: u32,
    start: u32,
    end: u32,
    version: u64,
}

impl From<TestSourceAnchor> for JsonSourceAnchor {
    fn from(source: TestSourceAnchor) -> Self {
        let span = source.span();

        Self {
            package: lowercase_hex(&source.package()),
            source: span.source_id().raw(),
            start: span.start().bytes(),
            end: span.end().bytes(),
            version: source.version().raw(),
        }
    }
}

const fn panic_cause(cause: TestPanicCause) -> &'static str {
    match cause {
        TestPanicCause::Message => "message",
        TestPanicCause::Assertion => "assertion",
        TestPanicCause::RuntimePanic => "runtime_panic",
        TestPanicCause::AllocationFailure => "allocation_failure",
        TestPanicCause::EntryFailure => "entry_failure",
        TestPanicCause::WorkerFormationFailure(_) => "worker_formation_failure",
        TestPanicCause::MemoryLayoutSizeOverflow => "memory_layout_size_overflow",
        TestPanicCause::MemoryLayoutUnsupportedAlignment => "memory_layout_unsupported_alignment",
    }
}

const fn cancellation_source(source: TestCancellationSource) -> &'static str {
    match source {
        TestCancellationSource::Command => "command",
        TestCancellationSource::Invocation => "invocation",
    }
}

const fn infrastructure_failure(kind: TestInfrastructureFailureKind) -> &'static str {
    match kind {
        TestInfrastructureFailureKind::EntryErrorWithoutDeclaredType => "entry_error_without_declared_type",
        TestInfrastructureFailureKind::RuntimeFailure => "runtime_failure",
        TestInfrastructureFailureKind::HostOperation(_) => "host_operation",
        TestInfrastructureFailureKind::HostExitedUnsuccessfully => "host_exited_unsuccessfully",
        TestInfrastructureFailureKind::SuppressedOutcomeStorage => "suppressed_outcome_storage",
        TestInfrastructureFailureKind::PanicMessageStorage => "panic_message_storage",
        TestInfrastructureFailureKind::PanicMessageCopy => "panic_message_copy",
        TestInfrastructureFailureKind::EntryWithoutOutcome => "entry_without_outcome",
        TestInfrastructureFailureKind::ResultFileMissing => "result_file_missing",
        TestInfrastructureFailureKind::ResultFileEmpty => "result_file_empty",
        TestInfrastructureFailureKind::Cleanup(_) => "cleanup",
        TestInfrastructureFailureKind::ForcedAfterTimeout => "forced_after_timeout",
        TestInfrastructureFailureKind::ForcedAfterCancellation => "forced_after_cancellation",
        TestInfrastructureFailureKind::HostCommandUnreadable => "host_command_unreadable",
        TestInfrastructureFailureKind::HostCommandRejected => "host_command_rejected",
        TestInfrastructureFailureKind::HostControlRejected => "host_control_rejected",
        TestInfrastructureFailureKind::ResultCommandMismatch => "result_command_mismatch",
        TestInfrastructureFailureKind::ResultCatalogMismatch => "result_catalog_mismatch",
        TestInfrastructureFailureKind::HostResultUnwritable => "host_result_unwritable",
        TestInfrastructureFailureKind::ResultMalformed(_) => "result_malformed",
        TestInfrastructureFailureKind::ResultUnsupportedVersion => "result_unsupported_version",
        TestInfrastructureFailureKind::ResultResourceLimit(_) => "result_resource_limit",
        TestInfrastructureFailureKind::TimeoutRuntime => "timeout_runtime",
        TestInfrastructureFailureKind::TimeoutCallbackResources => "timeout_callback_resources",
        TestInfrastructureFailureKind::TimeoutDeadlineOverflow => "timeout_deadline_overflow",
        TestInfrastructureFailureKind::TimeoutCapacity => "timeout_capacity",
        TestInfrastructureFailureKind::TimeoutStorage => "timeout_storage",
        TestInfrastructureFailureKind::TimeoutIdentityExhausted => "timeout_identity_exhausted",
        TestInfrastructureFailureKind::TimeoutClosed => "timeout_closed",
        TestInfrastructureFailureKind::TimeoutClock(_) => "timeout_clock",
    }
}

const fn stream_policy(policy: CapturedStreamPolicy) -> &'static str {
    match policy {
        CapturedStreamPolicy::Captured => "captured",
        CapturedStreamPolicy::Inherited => "inherited",
        CapturedStreamPolicy::Discarded => "discarded",
    }
}

const fn stream_failure(kind: bray_test_protocol::TestStreamFailureKind) -> &'static str {
    match kind {
        bray_test_protocol::TestStreamFailureKind::ResourceExhausted => "resource_exhausted",
        bray_test_protocol::TestStreamFailureKind::SinkUnavailable => "sink_unavailable",
        bray_test_protocol::TestStreamFailureKind::Platform => "platform",
    }
}

#[cfg(test)]
mod tests {
    use bray_source::{SourceId, SourceSpan, SourceVersion, TextRange, TextSize};
    use bray_symbols::{ModulePathKey, ProductIdentity, SymbolName};
    use bray_test_protocol::{
        AssertionFailure, CapturedStream, TestCatalog, TestCatalogDigest, TestCommandReport, TestDeclarationPath,
        TestDuration, TestIdentity, TestInvocationResult, TestOutcome, TestProductReport, TestSelectionSummary,
        TestSourceAnchor, encode_test_catalog,
    };
    use bray_tooling::OutputFormat;

    use super::super::test_support::product;
    use super::{TestBuildProvenance, render_batch_report, render_report};

    #[test]
    fn text_reports_scale_test_and_summary_durations_without_changing_json_units() {
        let product = product();

        let invocation = result(product.clone(), "fast", TestOutcome::Passed, b"")
            .with_duration(TestDuration::from_nanoseconds(125_125));

        let report = TestCommandReport::new(
            TestSelectionSummary::new(1, 1),
            [TestProductReport::new(
                product.clone(),
                catalog_digest(&product),
                [invocation],
            )],
        )
        .with_duration(TestDuration::from_nanoseconds(90_000_000_000));

        let build = TestBuildProvenance::new(false);

        let text = render_report(&report, &build, OutputFormat::Text, false, false).expect("test report must render");

        assert!(
            text.lines()
                .find(|line| line.contains("fast"))
                .expect("test row must exist")
                .ends_with("125.125 us")
        );

        assert!(text.lines().last().expect("summary must exist").ends_with("1.5 min"));

        let json =
            render_report(&report, &build, OutputFormat::Json, false, false).expect("test report must serialize");

        let json: serde_json::Value = serde_json::from_str(&json).expect("test report must be valid JSON");

        assert_eq!(json["duration_nanoseconds"], 90_000_000_000_u64);

        assert_eq!(json["products"][0]["tests"][0]["duration_nanoseconds"], 125_125);
    }

    #[test]
    fn text_reports_keep_result_order_and_show_failed_output() {
        let product = product();
        let digest = catalog_digest(&product);

        let results = [
            result(product.clone(), "first", TestOutcome::Passed, b"hidden"),
            result(
                product.clone(),
                "second",
                TestOutcome::AssertionFailure(AssertionFailure::with_message(source(), "expected equality")),
                b"visible",
            ),
        ];

        let report = TestCommandReport::new(
            TestSelectionSummary::new(2, 2),
            [TestProductReport::new(product, digest, results)],
        )
        .with_duration(TestDuration::from_nanoseconds(9_000_000));

        let build = TestBuildProvenance::new(false);

        let rendered = render_report(&report, &build, OutputFormat::Text, false, false)
            .unwrap_or_else(|diagnostics| panic!("report must render: {diagnostics:?}"));

        let first = rendered
            .find("first")
            .unwrap_or_else(|| panic!("first result must be rendered"));

        let second = rendered
            .find("second")
            .unwrap_or_else(|| panic!("second result must be rendered"));

        assert!(first < second);
        assert!(rendered.starts_with("\nRunning 2 tests\n"));
        assert!(rendered.contains("✓ Passed"));
        assert!(rendered.contains("× Assertion failed"));
        assert!(!rendered.contains("hidden"));
        assert!(rendered.contains("visible"));

        let result_line = rendered
            .lines()
            .find(|line| line.contains("second"))
            .unwrap_or_else(|| panic!("test result line must be rendered"));

        let summary_line = rendered
            .lines()
            .last()
            .unwrap_or_else(|| panic!("test summary line must be rendered"));

        assert!(summary_line.starts_with("   × Failed"));
        assert!(summary_line.contains("1 passed, 1 failed"));

        let result_duration = result_line.find("6 ms").expect("the failed result renders its duration");
        let summary_duration = summary_line.find("9 ms").expect("the summary renders its duration");

        assert_eq!(result_duration, summary_duration);
    }

    #[test]
    fn json_reports_preserve_typed_failure_and_capture_details() {
        let product = product();

        let outcome = TestOutcome::AssertionFailure(AssertionFailure::with_message(source(), "expected equality"));

        let report = TestCommandReport::new(
            TestSelectionSummary::new(3, 1),
            [TestProductReport::new(
                product.clone(),
                catalog_digest(&product),
                [result(product, "fails", outcome, b"prefix")],
            )],
        )
        .with_duration(TestDuration::from_nanoseconds(12_000_000));

        let mut build = TestBuildProvenance::new(false);

        build.push("example/tests".to_owned(), "0123".to_owned());

        let rendered = render_report(&report, &build, OutputFormat::Json, false, false)
            .unwrap_or_else(|diagnostics| panic!("report must render: {diagnostics:?}"));

        let report: serde_json::Value =
            serde_json::from_str(&rendered).unwrap_or_else(|error| panic!("report must be valid JSON: {error}"));

        assert_eq!(report["format"], 1);
        assert_eq!(report["diagnostics"], serde_json::json!([]));
        assert_eq!(report["build"]["reused"], false);
        assert_eq!(report["build"]["compilation"], true);
        assert_eq!(report["build"]["emission"], true);
        assert_eq!(report["build"]["linking"], true);
        assert_eq!(report["build"]["products"][0]["generation"], "0123");
        assert_eq!(report["selection"]["filtered_out"], 2);

        assert_eq!(report["products"][0]["tests"][0]["outcome"]["kind"], "assertion_failure");

        assert_eq!(report["products"][0]["tests"][0]["outcome"]["message"], "expected equality");

        assert_eq!(report["products"][0]["tests"][0]["stdout"]["policy"], "captured");

        assert_eq!(
            report["products"][0]["tests"][0]["stdout"]["bytes"],
            serde_json::json!(b"prefix")
        );

        assert_eq!(report["summary"]["failed"], 1);
        assert_eq!(report["duration_nanoseconds"], 12_000_000);

        assert_eq!(report["products"][0]["tests"][0]["duration_nanoseconds"], 6_000_000);
    }

    #[test]
    fn json_reports_carry_the_build_diagnostics_of_a_passing_run() {
        let product = product();

        let report = TestCommandReport::new(
            TestSelectionSummary::new(1, 1),
            [TestProductReport::new(
                product.clone(),
                catalog_digest(&product),
                [result(product, "passes", TestOutcome::Passed, b"")],
            )],
        );

        let warning = serde_json::json!({
            "kind": "binding_unused_using",
            "severity": "warning",
        });

        let mut build = TestBuildProvenance::new(false);

        build.set_diagnostics(vec![warning.clone()]);

        let rendered = render_report(&report, &build, OutputFormat::Json, false, false)
            .unwrap_or_else(|diagnostics| panic!("report must render: {diagnostics:?}"));

        let rendered: serde_json::Value =
            serde_json::from_str(&rendered).unwrap_or_else(|error| panic!("report must be valid JSON: {error}"));

        assert_eq!(rendered["summary"]["passed"], 1);
        assert_eq!(rendered["diagnostics"], serde_json::json!([warning]));

        let batch = render_batch_report(&[("plan".to_owned(), report)], &build)
            .unwrap_or_else(|diagnostics| panic!("batch report must render: {diagnostics:?}"));

        let batch: serde_json::Value =
            serde_json::from_str(&batch).unwrap_or_else(|error| panic!("batch report must be valid JSON: {error}"));

        assert_eq!(batch["diagnostics"], serde_json::json!([warning]));
    }

    fn result(product: ProductIdentity, name: &str, outcome: TestOutcome, output: &[u8]) -> TestInvocationResult {
        let module = ModulePathKey::try_new(["example", "tests"])
            .unwrap_or_else(|error| panic!("test module path must be valid: {error:?}"));

        let name = SymbolName::try_new(name).unwrap_or_else(|| panic!("test name must be valid"));

        let identity = TestIdentity::new(product, TestDeclarationPath::new(module, name));

        TestInvocationResult::after_cleanup(
            identity,
            outcome,
            CapturedStream::captured(output.iter().copied(), 0, None),
            CapturedStream::captured([], 0, None),
        )
        .with_duration(TestDuration::from_nanoseconds(6_000_000))
    }

    fn source() -> TestSourceAnchor {
        TestSourceAnchor::new(
            [0; 32],
            SourceSpan::new(SourceId::new(4), TextRange::new(TextSize::new(8), TextSize::new(13))),
            SourceVersion::new(2),
        )
    }

    fn catalog_digest(product: &ProductIdentity) -> TestCatalogDigest {
        let catalog = TestCatalog::try_new(product.clone(), [])
            .unwrap_or_else(|error| panic!("empty test catalog must be valid: {error:?}"));

        encode_test_catalog(&catalog)
            .unwrap_or_else(|error| panic!("test catalog must encode: {error:?}"))
            .1
    }
}
