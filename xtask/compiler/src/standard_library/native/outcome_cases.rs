use bray_base::is_lowercase_hex;

use super::outcomes::OUTCOME_SOURCE;
use crate::native_test_report::NativeOutcome;
use crate::standard_library::command::BuildError;

/// The file that checks an allocation.
const ALLOCATION_SOURCE: &str = "core/src/runtime/memory.bray";

pub(super) const OUTCOME_CASES: &[OutcomeCase] = &[
    OutcomeCase::new(
        "assertion-failure",
        "assertion_failure",
        OutcomeExpectation::Assertion { message: "expected assertion failure" },
    ),
    OutcomeCase::new(
        "assertion-without-a-message",
        "assertion_without_a_message",
        OutcomeExpectation::Assertion { message: "assertion failed: one_less(1) > 0" },
    ),
    OutcomeCase::new(
        "integer-overflow",
        "integer_overflow",
        OutcomeExpectation::Assertion {
            message: "integer overflow: the result of the subtraction does not fit in u8",
        },
    ),
    OutcomeCase::new(
        "list-index-out-of-range",
        "list_index_out_of_range",
        OutcomeExpectation::Assertion {
            message: "index out of range: the index is not less than the length",
        },
    ),
    OutcomeCase::new(
        "list-range-out-of-range",
        "list_range_out_of_range",
        OutcomeExpectation::Assertion {
            message: "slice out of range: the end is greater than the length",
        },
    ),
    OutcomeCase::new(
        "text-range-out-of-range",
        "text_range_out_of_range",
        OutcomeExpectation::Assertion {
            message: "slice out of range: the start is after the end",
        },
    ),
    OutcomeCase::new(
        "deque-insertion-out-of-range",
        "deque_insertion_out_of_range",
        OutcomeExpectation::Assertion {
            message: "index out of range: the index is greater than the length",
        },
    ),
    OutcomeCase::new(
        "asserted-requirement-failure",
        "asserted_requirement_failure",
        OutcomeExpectation::Assertion { message: "expected asserted requirement failure" },
    ),
    OutcomeCase::new(
        "asserted-requirement-condition-failure",
        "asserted_requirement_condition_failure",
        OutcomeExpectation::Assertion { message: "requirement not met: value > 0" },
    ),
    OutcomeCase::new(
        "asserted-postcondition-failure",
        "asserted_postcondition_failure",
        OutcomeExpectation::Assertion { message: "expected asserted postcondition failure" },
    ),
    OutcomeCase::new(
        "asserted-order-failure",
        "asserted_order_failure",
        OutcomeExpectation::Assertion { message: "expected asserted order failure" },
    ),
    OutcomeCase::new(
        "asserted-cell-failure",
        "asserted_cell_failure",
        OutcomeExpectation::Assertion { message: "expected asserted cell failure" },
    ),
    OutcomeCase::new(
        "asserted-postcondition-after-move-failure",
        "asserted_postcondition_after_move_failure",
        OutcomeExpectation::Assertion {
            message: "expected asserted postcondition failure after a move",
        },
    ),
    OutcomeCase::new(
        "asserted-postcondition-after-with-exit-failure",
        "asserted_postcondition_after_with_exit_failure",
        OutcomeExpectation::Assertion {
            message: "expected asserted postcondition failure after a with exit",
        },
    ),
    OutcomeCase::new(
        "asserted-postcondition-after-local-destructor-failure",
        "asserted_postcondition_after_local_destructor_failure",
        OutcomeExpectation::Assertion {
            message: "expected asserted postcondition failure after a local destructor",
        },
    ),
    OutcomeCase::new(
        "asserted-postcondition-after-suspension-failure",
        "asserted_postcondition_after_suspension_failure",
        OutcomeExpectation::Assertion {
            message: "expected asserted postcondition failure after a suspension",
        },
    ),
    OutcomeCase::new(
        "lambda-postcondition-check-failure",
        "lambda_postcondition_check_failure",
        OutcomeExpectation::Assertion {
            message: "expected lambda postcondition check failure",
        },
    ),
    OutcomeCase::new(
        "explicit-failure",
        "explicit_failure",
        OutcomeExpectation::Explicit { message: "expected explicit failure" },
    ),
    OutcomeCase::new(
        "assert-ok-rejects-error",
        "assert_ok_rejects_an_error",
        OutcomeExpectation::Explicit { message: "expected Result.Ok, but the error is: 7" },
    ),
    OutcomeCase::new(
        "assert-equal-shows-both-values",
        "assert_equal_shows_both_values",
        OutcomeExpectation::Explicit { message: "expected \"b\\n\", but found \"a\"" },
    ),
    OutcomeCase::new(
        "assert-error-rejects-success",
        "assert_error_rejects_success",
        OutcomeExpectation::Explicit { message: "expected Result.Error" },
    ),
    OutcomeCase::new(
        "assert-present-rejects-absence",
        "assert_present_rejects_absence",
        OutcomeExpectation::Explicit { message: "expected a present nullable value" },
    ),
    OutcomeCase::new(
        "assert-absent-rejects-presence",
        "assert_absent_rejects_presence",
        OutcomeExpectation::Explicit { message: "expected an absent nullable value" },
    ),
    OutcomeCase::new(
        "assert-completed-rejects-cancellation",
        "assert_completed_rejects_cancellation",
        OutcomeExpectation::Explicit { message: "expected RunResult.Completed" },
    ),
    OutcomeCase::new(
        "assert-panicked-rejects-completion",
        "assert_panicked_rejects_completion",
        OutcomeExpectation::Explicit { message: "expected RunResult.Panicked" },
    ),
    OutcomeCase::new(
        "assert-cancelled-rejects-completion",
        "assert_cancelled_rejects_completion",
        OutcomeExpectation::Explicit { message: "expected RunResult.Cancelled" },
    ),
    OutcomeCase::new(
        "assert-not-completed-rejects-completion",
        "assert_not_completed_rejects_completion",
        OutcomeExpectation::Explicit {
            message: "expected RunResult.Panicked or RunResult.Cancelled",
        },
    ),
    OutcomeCase::new(
        "invalid-allocation-alignment",
        "invalid_allocation_alignment",
        OutcomeExpectation::LibraryAssertion {
            file: ALLOCATION_SOURCE,
            message: "memory allocation alignment must be a nonzero power of two",
        },
    ),
    OutcomeCase::new(
        "allocation-size-overflow",
        "allocation_size_overflow",
        OutcomeExpectation::LibraryAssertion {
            file: ALLOCATION_SOURCE,
            message: "memory allocation failed",
        },
    ),
    OutcomeCase::new(
        "allocation-then-panic-report",
        "allocation_then_panic_preserves_report",
        OutcomeExpectation::Panic {
            cause: "message",
            message: "panic after valid allocation",
            source_available: true,
        },
    ),
    OutcomeCase::new(
        "owned-allocation-then-panic-report",
        "owned_storage_then_panic_preserves_report",
        OutcomeExpectation::Panic {
            cause: "message",
            message: "panic after owned allocation",
            source_available: true,
        },
    ),
    OutcomeCase::new(
        "raw-buffer-release-destructor-panic",
        "raw_buffer_release_preserves_destructor_panic",
        OutcomeExpectation::Panic {
            cause: "message",
            message: "raw buffer element cleanup panic",
            source_available: true,
        },
    ),
    OutcomeCase::new(
        "raw-buffer-replace-destructor-panic",
        "raw_buffer_replace_preserves_destructor_panic",
        OutcomeExpectation::Panic {
            cause: "message",
            message: "raw buffer element cleanup panic",
            source_available: true,
        },
    ),
    OutcomeCase::new(
        "raw-buffer-implicit-release-destructor-panic",
        "raw_buffer_implicit_release_preserves_destructor_panic",
        OutcomeExpectation::Panic {
            cause: "message",
            message: "raw buffer element cleanup panic",
            source_available: true,
        },
    ),
    OutcomeCase::new(
        "raw-buffer-cleanup-progress",
        "raw_buffer_release_finishes_each_element_once",
        OutcomeExpectation::Panic {
            cause: "message",
            message: "raw buffer cleanup progress checked",
            source_available: true,
        },
    ),
    OutcomeCase::new(
        "channel-cleanup-progress",
        "channel_close_finishes_each_panicking_element_once",
        OutcomeExpectation::Panic {
            cause: "message",
            message: "channel cleanup progress checked",
            source_available: true,
        },
    ),
    OutcomeCase::new(
        "panic-failure",
        "panic_failure",
        OutcomeExpectation::Panic {
            cause: "message",
            message: "expected panic",
            source_available: true,
        },
    ),
    OutcomeCase::new(
        "checked-call-panic-report",
        "checked_call_panic_preserves_report",
        OutcomeExpectation::Panic {
            cause: "message",
            message: "checked call panic",
            source_available: true,
        },
    ),
    OutcomeCase::new(
        "once-indirect-reentry",
        "once_indirect_reentry_panics",
        OutcomeExpectation::Panic {
            cause: "message",
            message: "Once initialization reentered",
            source_available: true,
        },
    ),
    // More than the pipe of a stream holds, so the test host must read while the test writes.
    OutcomeCase::new(
        "output-before-panic",
        "output_before_a_panic_is_captured",
        OutcomeExpectation::Panic {
            cause: "message",
            message: "panic after output",
            source_available: true,
        },
    )
    .writing(&[b'x'; 200_000], b"started task|test|"),
    OutcomeCase::new(
        "failure-message-over-the-bound",
        "failure_message_over_the_bound",
        OutcomeExpectation::CutFailure {
            length: 1_048_511,
            note: " … (90 more bytes)",
        },
    ),
    OutcomeCase::new("recoverable-error", "recoverable_error", OutcomeExpectation::ReturnedError),
    OutcomeCase::timed(
        "timeout-observes-cancellation",
        "timeout_observes_cancellation",
        OutcomeExpectation::TimedOut,
    ),
    OutcomeCase::timed(
        "timeout-requires-forced-termination",
        "timeout_requires_forced_termination",
        OutcomeExpectation::ForcedAfterTimeout,
    ),
];

fn is_lowercase_sha256(value: &str) -> bool {
    value.len() == 64 && is_lowercase_hex(value)
}

#[derive(Clone, Copy)]
pub(super) struct OutcomeCase {
    pub(super) plan_identity: &'static str,
    pub(super) test_identity: &'static str,
    pub(super) expectation: OutcomeExpectation,
    pub(super) timed: bool,
    pub(super) stdout: &'static [u8],
    pub(super) stderr: &'static [u8],
}

impl OutcomeCase {
    const fn new(plan_identity: &'static str, test_identity: &'static str, expectation: OutcomeExpectation) -> Self {
        Self {
            plan_identity,
            test_identity,
            expectation,
            timed: false,
            stdout: &[],
            stderr: &[],
        }
    }

    const fn timed(plan_identity: &'static str, test_identity: &'static str, expectation: OutcomeExpectation) -> Self {
        Self {
            plan_identity,
            test_identity,
            expectation,
            timed: true,
            stdout: &[],
            stderr: &[],
        }
    }

    /// Expects the test to have written exactly these bytes.
    const fn writing(mut self, stdout: &'static [u8], stderr: &'static [u8]) -> Self {
        self.stdout = stdout;
        self.stderr = stderr;

        self
    }
}

#[derive(Clone, Copy)]
pub(super) enum OutcomeExpectation {
    /// An assertion of the test itself failed.
    Assertion {
        message: &'static str,
    },
    /// An assertion in a function of the library failed.
    LibraryAssertion {
        file: &'static str,
        message: &'static str,
    },
    Explicit {
        message: &'static str,
    },
    Panic {
        cause: &'static str,
        message: &'static str,
        source_available: bool,
    },
    ReturnedError,
    /// The test failed with a message that is longer than the result of a test keeps.
    CutFailure {
        /// How many bytes of the message are left.
        length: usize,
        note: &'static str,
    },
    TimedOut,
    ForcedAfterTimeout,
}

impl OutcomeExpectation {
    pub(super) fn validate(self, identity: &str, outcome: &NativeOutcome) -> Result<(), BuildError> {
        let valid = match (self, outcome) {
            (Self::Assertion { message: expected_message }, NativeOutcome::AssertionFailure { source, message }) => {
                source.file == OUTCOME_SOURCE && message.as_deref() == Some(expected_message)
            }
            (
                Self::LibraryAssertion { file, message: expected_message },
                NativeOutcome::AssertionFailure { source, message },
            ) => source.file == file && message.as_deref() == Some(expected_message),
            (Self::Explicit { message: expected_message }, NativeOutcome::ExplicitFailure { source, message }) => {
                source.as_ref().is_some_and(|source| source.file == OUTCOME_SOURCE) && message == expected_message
            }
            (
                Self::Panic {
                    cause: expected_cause,
                    message: expected_message,
                    source_available,
                },
                NativeOutcome::Panicked { cause, source, message },
            ) => cause == expected_cause && source.is_some() == source_available && message == expected_message,
            (Self::ReturnedError, NativeOutcome::ReturnedError { error_type, formatted_value }) => {
                is_lowercase_sha256(error_type) && formatted_value.is_none()
            }
            (Self::TimedOut, NativeOutcome::TimedOut { nanoseconds }) => *nanoseconds == 100_000_000,
            (Self::CutFailure { length, note }, NativeOutcome::ExplicitFailure { message, .. }) => {
                message.get(length..) == Some(note)
            }
            // The runner's cancellation grace period is one second, and the failure reports it in milliseconds.
            (
                Self::ForcedAfterTimeout,
                NativeOutcome::InfrastructureFailed { failure, detail_code, host_termination },
            ) => failure == "forced_after_timeout" && *detail_code == Some(1000) && host_termination.is_none(),
            _ => false,
        };

        if !valid {
            return Err(BuildError::conformance(
                "native outcomes",
                format!("{identity} produced an invalid {} payload: {outcome:?}", outcome.kind()),
            ));
        }

        Ok(())
    }
}
