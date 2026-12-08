use crate::{ProgressField, TestReportActivity, TestReportLineKind, TestReportOutcome, TestReportSummaryStatus};

const WAITING_RESULT_FIELDS: &[ProgressField] = &[ProgressField::Operation, ProgressField::Subject];

const RESULT_FIELDS: &[ProgressField] = &[
    ProgressField::Operation,
    ProgressField::Subject,
    ProgressField::Duration,
];

const SUMMARY_FIELDS: &[ProgressField] = &[
    ProgressField::Operation,
    ProgressField::Detail,
    ProgressField::Duration,
];

pub(crate) const fn fields(kind: TestReportLineKind) -> &'static [ProgressField] {
    match kind {
        TestReportLineKind::WaitingResult => WAITING_RESULT_FIELDS,
        TestReportLineKind::Result => RESULT_FIELDS,
        TestReportLineKind::Summary => SUMMARY_FIELDS,
    }
}

pub(crate) const fn activity_operation(activity: TestReportActivity) -> &'static str {
    match activity {
        TestReportActivity::Waiting => "Waiting",
        TestReportActivity::Running => "Running",
    }
}

pub(crate) fn heading(count: usize) -> String {
    let noun = if count == 1 {
        "test"
    } else {
        "tests"
    };

    format!("Running {count} {noun}")
}

pub(crate) const fn result_operation(outcome: TestReportOutcome) -> &'static str {
    match outcome {
        TestReportOutcome::Passed => "Passed",
        TestReportOutcome::ReturnedError => "Returned error",
        TestReportOutcome::ExplicitFailure => "Failed",
        TestReportOutcome::AssertionFailure => "Assertion failed",
        TestReportOutcome::Panicked => "Panicked",
        TestReportOutcome::TimedOut => "Timed out",
        TestReportOutcome::Cancelled => "Cancelled",
        TestReportOutcome::InfrastructureFailed => "Infrastructure failed",
    }
}

pub(crate) const fn summary_operation(status: TestReportSummaryStatus) -> &'static str {
    match status {
        TestReportSummaryStatus::Finished => "Finished",
        TestReportSummaryStatus::Failed => "Failed",
    }
}

pub(crate) fn summary_counts(passed: usize, failed: usize, filtered: usize) -> String {
    let mut counts = format!("{passed} passed, {failed} failed");

    if filtered > 0 {
        counts.push_str(&format!(", {filtered} filtered out"));
    }

    counts
}

pub(crate) const fn captured_stream(standard_error: bool) -> &'static str {
    if standard_error {
        "captured stderr"
    } else {
        "captured stdout"
    }
}

pub(crate) fn host_exit_code(identity: &str, code: i32) -> String {
    format!("Test {identity}: host exited with code {code}")
}

pub(crate) fn host_signal(identity: &str, signal: i64) -> String {
    format!("Test {identity}: host terminated by signal {signal}")
}

pub(crate) fn worker_failure(identity: &str, report: &bray_test_protocol::TestPanicReport) -> Option<String> {
    let bray_test_protocol::TestPanicCause::WorkerFormationFailure(failure) = report.cause() else {
        return None;
    };

    let stage = match failure.stage {
        1 => "allocation",
        2 => "native thread creation",
        3 => "thread attachment",
        4 => "closed admission",
        stage => panic!("worker formation reports retain a defined stage: {stage}"),
    };

    Some(format!(
        "Test {identity}: worker {stage} failed (category {}, native code {})",
        failure.category, failure.native_code
    ))
}

pub(crate) fn infrastructure_failure(
    identity: &str,
    failure: bray_test_protocol::TestInfrastructureFailure,
) -> Option<String> {
    use bray_test_protocol::{TestHostOperation, TestInfrastructureFailureKind};

    if let Some(host) = failure.failed_host_operation() {
        let operation = match host.operation {
            TestHostOperation::Start => "start the test host",
            TestHostOperation::SendCommand => "send the test host its command",
            TestHostOperation::CheckStatus => "check the test host's status",
            TestHostOperation::Stop => "stop the test host",
            TestHostOperation::Wait => "wait for the test host",
            TestHostOperation::CreateResultFile => "create the result file",
            TestHostOperation::ReadResultFile => "read the result file",
        };

        return Some(format!(
            "Test {identity}: could not {operation}: {}",
            super::argument::format_english_process_failure_cause(host.failure)
        ));
    }

    let description = match failure.kind() {
        TestInfrastructureFailureKind::TimeoutRuntime => "execution services are unavailable",
        TestInfrastructureFailureKind::TimeoutCallbackResources => "cancellation callback storage is unavailable",
        TestInfrastructureFailureKind::TimeoutDeadlineOverflow => "deadline is outside the target clock range",
        TestInfrastructureFailureKind::TimeoutCapacity => "pending timeout capacity is exhausted",
        TestInfrastructureFailureKind::TimeoutStorage => "pending timeout storage is unavailable",
        TestInfrastructureFailureKind::TimeoutIdentityExhausted => "pending timeout identities are exhausted",
        TestInfrastructureFailureKind::TimeoutClosed => "timeout admission is closed",
        TestInfrastructureFailureKind::HostCommandUnreadable => {
            return Some(format!(
                "Test {identity}: the test host exited with status {}, which means it could not read the command that \
                 the runner sent",
                bray_test_protocol::TEST_HOST_COMMAND_UNREADABLE_EXIT_CODE
            ));
        }
        TestInfrastructureFailureKind::HostCommandRejected => {
            return Some(format!(
                "Test {identity}: the test host exited with status {}, which means it rejected the command that the \
                 runner sent",
                bray_test_protocol::TEST_HOST_COMMAND_REJECTED_EXIT_CODE
            ));
        }
        TestInfrastructureFailureKind::HostControlRejected => {
            return Some(format!(
                "Test {identity}: the test host exited with status {}, which means it rejected a control message \
                 that the runner sent",
                bray_test_protocol::TEST_HOST_CONTROL_REJECTED_EXIT_CODE
            ));
        }
        TestInfrastructureFailureKind::ResultCommandMismatch => {
            return Some(format!(
                "Test {identity}: the test host's result belongs to another command than the runner sent"
            ));
        }
        TestInfrastructureFailureKind::ResultCatalogMismatch => {
            return Some(format!(
                "Test {identity}: the test host's result belongs to another test catalog than the runner's command"
            ));
        }
        TestInfrastructureFailureKind::HostResultUnwritable => {
            return Some(format!(
                "Test {identity}: the test host exited with status {}, which means it could not write its result",
                bray_test_protocol::TEST_HOST_RESULT_UNWRITABLE_EXIT_CODE
            ));
        }
        TestInfrastructureFailureKind::ResultMalformed(malformed) => {
            return Some(format!(
                "Test {identity}: {}",
                super::argument::format_english_test_protocol_malformed("the test host's result", malformed)
            ));
        }
        TestInfrastructureFailureKind::ResultUnsupportedVersion => {
            return Some(match failure.detail_code() {
                Some(version) => format!(
                    "Test {identity}: the test host wrote its result in test protocol version {version}, which \
                     this runner does not support"
                ),
                None => format!(
                    "Test {identity}: the test host wrote its result in a test protocol version that this runner \
                     does not support"
                ),
            });
        }
        TestInfrastructureFailureKind::ResultResourceLimit(limit) => {
            return Some(format!(
                "Test {identity}: {}",
                super::argument::format_english_test_protocol_limit("the test host's result", limit)
            ));
        }
        TestInfrastructureFailureKind::TimeoutClock(status) => {
            return Some(format!(
                "Test {identity}: timeout clock failed (category {}, native code {})",
                status.category(),
                status.native_code(),
            ));
        }
        TestInfrastructureFailureKind::Protocol
        | TestInfrastructureFailureKind::Host
        | TestInfrastructureFailureKind::Capture
        | TestInfrastructureFailureKind::ResourceExhausted
        | TestInfrastructureFailureKind::MissingOutcome
        | TestInfrastructureFailureKind::Cleanup
        | TestInfrastructureFailureKind::ForcedTermination => return None,
    };

    Some(match failure.detail_code() {
        Some(code) => format!("Test {identity}: {description} (status {code})"),
        None => format!("Test {identity}: {description}"),
    })
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticTestProtocolContext, DiagnosticTestProtocolField, DiagnosticTestProtocolLimit,
        DiagnosticTestProtocolLimitExceeded, DiagnosticTestProtocolMalformed, DiagnosticTestProtocolMalformedCause,
    };
    use bray_test_protocol::{TestInfrastructureFailure, TestInfrastructureFailureKind};

    use super::infrastructure_failure;

    #[test]
    fn host_protocol_failures_name_the_failed_step_and_its_detail() {
        let cases = [
            (
                TestInfrastructureFailureKind::HostCommandUnreadable,
                None,
                "Test app.example: the test host exited with status 121, which means it could not read the command \
                 that the runner sent",
            ),
            (
                TestInfrastructureFailureKind::HostCommandRejected,
                None,
                "Test app.example: the test host exited with status 123, which means it rejected the command that the \
                 runner sent",
            ),
            (
                TestInfrastructureFailureKind::HostControlRejected,
                None,
                "Test app.example: the test host exited with status 124, which means it rejected a control message \
                 that the runner sent",
            ),
            (
                TestInfrastructureFailureKind::ResultCommandMismatch,
                None,
                "Test app.example: the test host's result belongs to another command than the runner sent",
            ),
            (
                TestInfrastructureFailureKind::ResultCatalogMismatch,
                None,
                "Test app.example: the test host's result belongs to another test catalog than the runner's command",
            ),
            (
                TestInfrastructureFailureKind::HostResultUnwritable,
                None,
                "Test app.example: the test host exited with status 122, which means it could not write its result",
            ),
            (
                TestInfrastructureFailureKind::ResultMalformed(DiagnosticTestProtocolMalformed {
                    context: DiagnosticTestProtocolContext::SuppressedOutcome { index: 1 },
                    cause: DiagnosticTestProtocolMalformedCause::InvalidUtf8 {
                        field: DiagnosticTestProtocolField::PanicMessage,
                        offset: 7,
                    },
                }),
                None,
                "Test app.example: suppressed outcome 1 in the test host's result has a panic message that is not \
                 valid UTF-8 at byte 7",
            ),
            (
                TestInfrastructureFailureKind::ResultUnsupportedVersion,
                Some(9),
                "Test app.example: the test host wrote its result in test protocol version 9, which this runner \
                 does not support",
            ),
            (
                TestInfrastructureFailureKind::ResultResourceLimit(DiagnosticTestProtocolLimitExceeded {
                    context: DiagnosticTestProtocolContext::Record,
                    limit: DiagnosticTestProtocolLimit::RecordBytes,
                    actual: 544_501_614,
                    maximum: 16_777_216,
                }),
                None,
                "Test app.example: the test host's result has 544501614 bytes, but at most 16777216 are supported",
            ),
        ];

        for (kind, detail, expected) in cases {
            assert_eq!(
                infrastructure_failure("app.example", TestInfrastructureFailure::new(kind, detail)).as_deref(),
                Some(expected)
            );
        }
    }
}
