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

pub(crate) fn infrastructure_failure(identity: &str, failure: bray_test_protocol::TestInfrastructureFailure) -> String {
    use bray_test_protocol::{TestHostOperation, TestInfrastructureFailureKind as Kind};

    let detail = failure.detail_code();

    let cause = match failure.kind() {
        Kind::EntryErrorWithoutDeclaredType => {
            "the test returned an error, but its catalog entry declares no error type".to_owned()
        }
        Kind::RuntimeFailure => match detail {
            Some(_) => with_runtime_status("the test runtime failed", detail),
            None => "the test runtime failed without a status".to_owned(),
        },
        Kind::HostOperation(host) => {
            let operation = match host.operation {
                TestHostOperation::Start => "start the test host",
                TestHostOperation::SendCommand => "send the test host its command",
                TestHostOperation::CheckStatus => "check the test host's status",
                TestHostOperation::Stop => "stop the test host",
                TestHostOperation::Wait => "wait for the test host",
                TestHostOperation::CreateResultFile => "create the result file",
                TestHostOperation::ReadResultFile => "read the result file",
            };

            format!(
                "could not {operation}: {}",
                super::argument::format_english_process_failure_cause(host.failure)
            )
        }
        Kind::HostExitedUnsuccessfully => "the test host exited unsuccessfully without writing a result".to_owned(),
        Kind::SuppressedOutcomeStorage => {
            "the test host could not reserve memory to keep a suppressed outcome".to_owned()
        }
        Kind::PanicMessageStorage => "the test host could not reserve memory to keep a panic message".to_owned(),
        Kind::PanicMessageCopy => with_runtime_status("the test host could not copy a panic message", detail),
        Kind::EntryWithoutOutcome => "the test entry finished without recording an outcome".to_owned(),
        Kind::ResultFileMissing => "the test host's result file no longer exists".to_owned(),
        Kind::ResultFileEmpty => "the test host exited without writing its result file".to_owned(),
        Kind::Cleanup(failures) => format!("{} failed during test cleanup", cleanup_failures(failures)),
        Kind::ForcedAfterTimeout => match detail {
            Some(grace) => {
                format!("the test host did not stop within {grace} ms after its timeout, so the runner stopped it")
            }
            None => "the test host did not stop after its timeout, so the runner stopped it".to_owned(),
        },
        Kind::ForcedAfterCancellation => match detail {
            Some(grace) => format!(
                "the test host did not stop within {grace} ms after the run was cancelled, so the runner stopped it"
            ),
            None => "the test host did not stop after the run was cancelled, so the runner stopped it".to_owned(),
        },
        Kind::HostCommandUnreadable => format!(
            "the test host exited with status {}, which means it could not read the command that the runner sent",
            bray_test_protocol::TEST_HOST_COMMAND_UNREADABLE_EXIT_CODE
        ),
        Kind::HostCommandRejected => format!(
            "the test host exited with status {}, which means it rejected the command that the runner sent",
            bray_test_protocol::TEST_HOST_COMMAND_REJECTED_EXIT_CODE
        ),
        Kind::HostControlRejected => format!(
            "the test host exited with status {}, which means it rejected a control message that the runner sent",
            bray_test_protocol::TEST_HOST_CONTROL_REJECTED_EXIT_CODE
        ),
        Kind::ResultCommandMismatch => {
            "the test host's result belongs to another command than the runner sent".to_owned()
        }
        Kind::ResultCatalogMismatch => {
            "the test host's result belongs to another test catalog than the runner's command".to_owned()
        }
        Kind::HostResultUnwritable => format!(
            "the test host exited with status {}, which means it could not write its result",
            bray_test_protocol::TEST_HOST_RESULT_UNWRITABLE_EXIT_CODE
        ),
        Kind::ResultMalformed(malformed) => {
            super::argument::format_english_test_protocol_malformed("the test host's result", malformed)
        }
        Kind::ResultUnsupportedVersion => match detail {
            Some(version) => format!(
                "the test host wrote its result in test protocol version {version}, which this runner does not support"
            ),
            None => {
                "the test host wrote its result in a test protocol version that this runner does not support".to_owned()
            }
        },
        Kind::ResultResourceLimit(limit) => {
            super::argument::format_english_test_protocol_limit("the test host's result", limit)
        }
        Kind::TimeoutClock(status) => format!(
            "timeout clock failed (category {}, native code {})",
            status.category(),
            status.native_code()
        ),
        Kind::TimeoutRuntime => with_runtime_status("execution services are unavailable", detail),
        Kind::TimeoutCallbackResources => with_runtime_status("cancellation callback storage is unavailable", detail),
        Kind::TimeoutDeadlineOverflow => "deadline is outside the target clock range".to_owned(),
        Kind::TimeoutCapacity => "pending timeout capacity is exhausted".to_owned(),
        Kind::TimeoutStorage => "pending timeout storage is unavailable".to_owned(),
        Kind::TimeoutIdentityExhausted => "pending timeout identities are exhausted".to_owned(),
        Kind::TimeoutClosed => "timeout admission is closed".to_owned(),
    };

    format!("Test {identity}: {cause}")
}

/// Lists every cleanup cause with failures and the first failure's status, such as
/// "1 execution scope retirement (first failure: runtime contract failure)".
fn cleanup_failures(failures: bray_test_protocol::TestCleanupFailures) -> String {
    let runtime = |status| format!(" (first failure: {})", runtime_status(status));

    let attachment = |status| format!(" (first failure: {})", attachment_exit(status));

    // The entry continuation returns statuses from several runtime steps with different code spaces, so it keeps
    // the number.
    let entry = |status| format!(" (first failure: entry status {status})");

    let causes: [(_, _, _, &dyn Fn(u32) -> String); 6] = [
        (
            failures.execution_scopes,
            "execution scope retirement",
            "execution scope retirements",
            &runtime,
        ),
        (
            failures.thread_attachments,
            "thread attachment release",
            "thread attachment releases",
            &attachment,
        ),
        (
            failures.retained_owners,
            "retained runtime owner release",
            "retained runtime owner releases",
            &runtime,
        ),
        (
            failures.entry_continuations,
            "runtime step around the test entry",
            "runtime steps around the test entry",
            &entry,
        ),
        (
            failures.product_task_entries,
            "product task entry retirement",
            "product task entry retirements",
            &runtime,
        ),
        (
            failures.timeout_registrations,
            "timeout registration release",
            "timeout registration releases",
            &runtime,
        ),
    ];

    let phrases = causes
        .into_iter()
        .filter(|(cause, ..)| cause.count != 0)
        .map(|(cause, singular, plural, status)| {
            let counted = match cause.count {
                1 => format!("1 {singular}"),
                count => format!("{count} {plural}"),
            };

            format!("{counted}{}", cause.first_status.map(status).unwrap_or_default())
        })
        .collect::<Vec<_>>();

    match phrases.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => panic!("a cleanup failure reports at least one failed cause"),
    }
}

/// Names a status code of the native runtime.
fn runtime_status(code: u32) -> String {
    use bray_runtime_abi::NativeRuntimeStatus as Status;

    match Status::from_code(code) {
        Status::SUCCESS => "success",
        Status::NOT_INITIALIZED => "runtime not initialized on this thread",
        Status::ALREADY_INITIALIZED => "runtime already initialized on this thread",
        Status::INVALID_ARGUMENT => "invalid argument to a runtime call",
        Status::RUNTIME_FAILURE => "runtime contract failure",
        Status::PANICKED => "panic inside the runtime",
        Status::PENDING => "task not yet finished",
        Status::UNKNOWN_TASK => "unknown task",
        Status::IDENTITY_EXHAUSTED => "runtime identities exhausted",
        Status::OUTGOING_STORAGE_UNAVAILABLE => "no storage for outgoing cleanup",
        _ => return format!("unknown runtime status {code}"),
    }
    .to_owned()
}

/// Names the exit code of a thread attachment release.
fn attachment_exit(code: u32) -> String {
    match code {
        1 => "attachment left with cleanup incidents".to_owned(),
        4 => "the runtime rejected the attachment release request".to_owned(),
        code => format!("attachment exit code {code}"),
    }
}

/// Describes a failure with the runtime status that caused it, when one is known.
fn with_runtime_status(description: &str, detail: Option<u64>) -> String {
    match detail {
        Some(code) => match u32::try_from(code) {
            Ok(code) => format!("{description}: {}", runtime_status(code)),
            Err(_) => format!("{description}: unknown runtime status {code}"),
        },
        None => description.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticTestProtocolContext, DiagnosticTestProtocolField, DiagnosticTestProtocolLimit,
        DiagnosticTestProtocolLimitExceeded, DiagnosticTestProtocolMalformed, DiagnosticTestProtocolMalformedCause,
    };
    use bray_test_protocol::{TestCleanupFailures, TestInfrastructureFailure, TestInfrastructureFailureKind};

    use super::{infrastructure_failure, runtime_status};

    const fn cause(count: u32, first_status: Option<u32>) -> bray_test_protocol::TestCleanupCause {
        bray_test_protocol::TestCleanupCause { count, first_status }
    }

    #[test]
    fn every_runtime_status_has_its_own_phrase() {
        let phrases = (0..=9).map(runtime_status).collect::<std::collections::BTreeSet<_>>();

        assert_eq!(phrases.len(), 10);
        assert!(phrases.iter().all(|phrase| !phrase.starts_with("unknown runtime status")));
        assert_eq!(runtime_status(10), "unknown runtime status 10");
    }

    #[test]
    fn host_protocol_failures_name_the_failed_step_and_its_detail() {
        let cases = [
            (
                TestInfrastructureFailureKind::EntryErrorWithoutDeclaredType,
                None,
                "Test app.example: the test returned an error, but its catalog entry declares no error type",
            ),
            (
                TestInfrastructureFailureKind::RuntimeFailure,
                Some(5),
                "Test app.example: the test runtime failed: panic inside the runtime",
            ),
            (
                TestInfrastructureFailureKind::HostOperation(bray_test_protocol::TestHostOperationFailure {
                    operation: bray_test_protocol::TestHostOperation::Wait,
                    failure: bray_diagnostics::DiagnosticProjectProcessFailure::Io(
                        bray_diagnostics::DiagnosticIoErrorKind::from(std::io::ErrorKind::NotFound),
                    ),
                }),
                None,
                "Test app.example: could not wait for the test host: not found",
            ),
            (
                TestInfrastructureFailureKind::HostExitedUnsuccessfully,
                None,
                "Test app.example: the test host exited unsuccessfully without writing a result",
            ),
            (
                TestInfrastructureFailureKind::SuppressedOutcomeStorage,
                None,
                "Test app.example: the test host could not reserve memory to keep a suppressed outcome",
            ),
            (
                TestInfrastructureFailureKind::PanicMessageStorage,
                None,
                "Test app.example: the test host could not reserve memory to keep a panic message",
            ),
            (
                TestInfrastructureFailureKind::PanicMessageCopy,
                Some(3),
                "Test app.example: the test host could not copy a panic message: invalid argument to a runtime call",
            ),
            (
                TestInfrastructureFailureKind::EntryWithoutOutcome,
                None,
                "Test app.example: the test entry finished without recording an outcome",
            ),
            (
                TestInfrastructureFailureKind::ResultFileMissing,
                None,
                "Test app.example: the test host's result file no longer exists",
            ),
            (
                TestInfrastructureFailureKind::ResultFileEmpty,
                None,
                "Test app.example: the test host exited without writing its result file",
            ),
            (
                TestInfrastructureFailureKind::Cleanup(TestCleanupFailures {
                    thread_attachments: cause(1, Some(1)),
                    ..Default::default()
                }),
                None,
                "Test app.example: 1 thread attachment release (first failure: attachment left with cleanup \
                 incidents) failed during test cleanup",
            ),
            (
                TestInfrastructureFailureKind::Cleanup(TestCleanupFailures {
                    execution_scopes: cause(2, Some(4)),
                    timeout_registrations: cause(1, Some(9)),
                    ..Default::default()
                }),
                None,
                "Test app.example: 2 execution scope retirements (first failure: runtime contract failure) and 1 \
                 timeout registration release (first failure: no storage for outgoing cleanup) failed during test \
                 cleanup",
            ),
            (
                TestInfrastructureFailureKind::Cleanup(TestCleanupFailures {
                    execution_scopes: cause(1, Some(1)),
                    thread_attachments: cause(2, Some(7)),
                    retained_owners: cause(1, None),
                    entry_continuations: cause(1, Some(5)),
                    product_task_entries: cause(3, Some(37)),
                    timeout_registrations: cause(1, Some(4)),
                }),
                None,
                "Test app.example: 1 execution scope retirement (first failure: runtime not initialized on this \
                 thread), 2 thread attachment releases (first failure: attachment exit code 7), 1 retained runtime \
                 owner release, 1 runtime step around the test entry (first failure: entry status 5), 3 product task \
                 entry retirements (first failure: unknown runtime status 37) and 1 timeout registration release \
                 (first failure: runtime contract failure) failed during test cleanup",
            ),
            (
                TestInfrastructureFailureKind::Cleanup(TestCleanupFailures {
                    thread_attachments: cause(1, Some(4)),
                    ..Default::default()
                }),
                None,
                "Test app.example: 1 thread attachment release (first failure: the runtime rejected the attachment \
                 release request) failed during test cleanup",
            ),
            (
                TestInfrastructureFailureKind::TimeoutRuntime,
                Some(8),
                "Test app.example: execution services are unavailable: runtime identities exhausted",
            ),
            (
                TestInfrastructureFailureKind::ForcedAfterTimeout,
                Some(1000),
                "Test app.example: the test host did not stop within 1000 ms after its timeout, so the runner stopped it",
            ),
            (
                TestInfrastructureFailureKind::ForcedAfterCancellation,
                Some(1000),
                "Test app.example: the test host did not stop within 1000 ms after the run was cancelled, so the \
                 runner stopped it",
            ),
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
                infrastructure_failure("app.example", TestInfrastructureFailure::new(kind, detail)),
                expected
            );
        }
    }
}
