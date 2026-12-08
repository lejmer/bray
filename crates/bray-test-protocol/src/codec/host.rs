use std::io::{Read, Write};
use std::sync::Arc;

use bray_diagnostics::{
    DiagnosticTestProtocolContext as Context, DiagnosticTestProtocolField as Field,
    DiagnosticTestProtocolLimit as Limit, DiagnosticTestProtocolLimitExceeded,
    DiagnosticTestProtocolMalformedCause as Cause,
};

use crate::{
    AssertionFailure, CapturedStream, CapturedStreamPolicy, ExplicitTestFailure, TestCancellationSource,
    TestCaptureLimits, TestCapturePolicy, TestCatalogDigest, TestCatalogEntryId, TestCleanupCause, TestCleanupFailures,
    TestDuration, TestHostCommand, TestHostCommandId, TestHostControl, TestHostResult, TestHostTermination,
    TestInfrastructureFailure, TestInfrastructureFailureKind, TestOutcome, TestPanicCause, TestPanicReport,
    TestSourceAnchor, TestStreamFailure, TestStreamFailureKind, TestTimeoutPolicy,
};

use super::support::{
    Decoder, Encoder, TestProtocolError, decode_error_type, decode_optional_error_type, decode_source,
    encode_optional_error_type, encode_source, read_frame, write_frame,
};

const COMMAND_MAGIC: &[u8; 8] = b"BRAYTSCM";
const CONTROL_MAGIC: &[u8; 8] = b"BRAYTSCT";
const RESULT_MAGIC: &[u8; 8] = b"BRAYTSRS";

/// Writes one bounded native host startup command.
pub fn write_host_command(writer: &mut impl Write, command: &TestHostCommand) -> Result<(), TestProtocolError> {
    let mut encoder = Encoder::new(COMMAND_MAGIC);

    encoder.bytes(Field::CommandId, &command.id().bytes())?;
    encoder.bytes(Field::CatalogDigest, &command.catalog_digest().bytes())?;
    encoder.u32(command.entry().value());
    encode_timeout(&mut encoder, command.timeout());
    encode_capture_policy(&mut encoder, command.capture());

    encode_optional_error_type(&mut encoder, command.error_type())?;

    write_frame(writer, &encoder.finish()?)
}

/// Reads one bounded native host startup command.
pub fn read_host_command(reader: &mut impl Read) -> Result<TestHostCommand, TestProtocolError> {
    let payload = read_frame(reader)?;
    let mut decoder = Decoder::new(&payload, COMMAND_MAGIC)?;
    let id = TestHostCommandId::from_bytes(decoder.digest(Field::CommandId)?);
    let catalog_digest = TestCatalogDigest::from_bytes(decoder.digest(Field::CatalogDigest)?);
    let entry = TestCatalogEntryId::new(decoder.u32(Field::EntryId)?);
    let timeout = decode_timeout(&mut decoder)?;
    let capture = decode_capture_policy(&mut decoder)?;

    let error_type = decode_optional_error_type(&mut decoder)?;

    decoder.finish()?;

    Ok(TestHostCommand::new(id, catalog_digest, entry, timeout, capture, error_type))
}

/// Writes one control message to an active native test host.
pub fn write_host_control(writer: &mut impl Write, control: TestHostControl) -> Result<(), TestProtocolError> {
    let mut encoder = Encoder::new(CONTROL_MAGIC);

    encoder.u8(match control {
        TestHostControl::Cancel => 0,
    });

    write_frame(writer, &encoder.finish()?)
}

/// Reads one control message for an active native test host.
pub fn read_host_control(reader: &mut impl Read) -> Result<TestHostControl, TestProtocolError> {
    let payload = read_frame(reader)?;
    let mut decoder = Decoder::new(&payload, CONTROL_MAGIC)?;

    let control = match decoder.u8(Field::ControlKind)? {
        0 => TestHostControl::Cancel,
        actual => return Err(unknown(&decoder, Field::ControlKind, actual)),
    };

    decoder.finish()?;

    Ok(control)
}

/// Writes one terminal native host result after cleanup.
pub fn write_host_result(writer: &mut impl Write, result: &TestHostResult) -> Result<(), TestProtocolError> {
    let mut encoder = Encoder::new(RESULT_MAGIC);

    encoder.bytes(Field::CommandId, &result.command_id().bytes())?;
    encoder.bytes(Field::CatalogDigest, &result.catalog_digest().bytes())?;
    encoder.context = Context::Outcome;
    encode_outcome(&mut encoder, result.outcome())?;
    encoder.context = Context::Record;
    encoder.count(Field::SuppressedOutcomes, result.suppressed().len())?;

    for (index, incident) in (0_u64..).zip(result.suppressed()) {
        encoder.context = Context::SuppressedOutcome { index };
        encode_outcome(&mut encoder, incident)?;
    }

    encoder.context = Context::StandardOutput;
    encode_stream(&mut encoder, result.standard_output())?;
    encoder.context = Context::StandardError;
    encode_stream(&mut encoder, result.standard_error())?;

    write_frame(writer, &encoder.finish()?)
}

/// Reads one terminal native host result after cleanup.
pub fn read_host_result(reader: &mut impl Read) -> Result<TestHostResult, TestProtocolError> {
    let payload = read_frame(reader)?;
    let mut decoder = Decoder::new(&payload, RESULT_MAGIC)?;
    let command_id = TestHostCommandId::from_bytes(decoder.digest(Field::CommandId)?);
    let catalog_digest = TestCatalogDigest::from_bytes(decoder.digest(Field::CatalogDigest)?);

    decoder.context = Context::Outcome;

    let outcome = decode_outcome(&mut decoder)?;

    decoder.context = Context::Record;

    let count = decoder.count(Field::SuppressedOutcomes)?;
    let mut suppressed = Vec::new();

    for index in 0..count as u64 {
        decoder.context = Context::SuppressedOutcome { index };
        suppressed.push(decode_outcome(&mut decoder)?);
    }

    decoder.context = Context::StandardOutput;

    let standard_output = decode_stream(&mut decoder)?;

    decoder.context = Context::StandardError;

    let standard_error = decode_stream(&mut decoder)?;

    decoder.context = Context::Record;
    decoder.finish()?;

    Ok(
        TestHostResult::after_cleanup(command_id, catalog_digest, outcome, standard_output, standard_error)
            .with_suppressed(suppressed),
    )
}

fn unknown(decoder: &Decoder<'_>, field: Field, actual: u8) -> TestProtocolError {
    decoder.malformed(Cause::InvalidDiscriminant { field, actual: u64::from(actual) })
}

fn encode_timeout(encoder: &mut Encoder, timeout: TestTimeoutPolicy) {
    match timeout {
        TestTimeoutPolicy::Unlimited => encoder.u8(0),
        TestTimeoutPolicy::Limit(limit) => {
            encoder.u8(1);
            encoder.u64(limit.nanoseconds());
        }
    }
}

fn decode_timeout(decoder: &mut Decoder<'_>) -> Result<TestTimeoutPolicy, TestProtocolError> {
    match decoder.u8(Field::TimeoutPolicy)? {
        0 => Ok(TestTimeoutPolicy::Unlimited),
        1 => Ok(TestTimeoutPolicy::Limit(TestDuration::from_nanoseconds(
            decoder.u64(Field::TimeoutLimit)?,
        ))),
        actual => Err(unknown(decoder, Field::TimeoutPolicy, actual)),
    }
}

fn encode_capture_policy(encoder: &mut Encoder, capture: TestCapturePolicy) {
    match capture {
        TestCapturePolicy::Captured(limits) => {
            encoder.u8(0);
            encoder.u64(limits.per_stream_byte_limit());
            encoder.u64(limits.invocation_byte_limit());
        }
        TestCapturePolicy::Inherited => encoder.u8(1),
        TestCapturePolicy::Discarded => encoder.u8(2),
    }
}

fn decode_capture_policy(decoder: &mut Decoder<'_>) -> Result<TestCapturePolicy, TestProtocolError> {
    match decoder.u8(Field::CapturePolicy)? {
        0 => Ok(TestCapturePolicy::Captured(TestCaptureLimits::new(
            decoder.u64(Field::PerStreamByteLimit)?,
            decoder.u64(Field::InvocationByteLimit)?,
        ))),
        1 => Ok(TestCapturePolicy::Inherited),
        2 => Ok(TestCapturePolicy::Discarded),
        actual => Err(unknown(decoder, Field::CapturePolicy, actual)),
    }
}

fn encode_outcome(encoder: &mut Encoder, outcome: &TestOutcome) -> Result<(), TestProtocolError> {
    match outcome {
        TestOutcome::Passed => encoder.u8(0),
        TestOutcome::ReturnedError { error_type, source, formatted_value } => {
            encoder.u8(1);
            encoder.string(Field::ErrorType, error_type.as_str())?;
            encode_optional_source(encoder, *source)?;
            encode_optional_string(encoder, Field::FormattedValue, formatted_value.as_deref())?;
        }
        TestOutcome::ExplicitFailure(failure) => {
            encoder.u8(2);

            encode_optional_source(encoder, failure.source())?;

            encoder.string(Field::FailureMessage, failure.message())?;
        }
        TestOutcome::AssertionFailure(failure) => {
            encoder.u8(3);
            encode_source(encoder, failure.source())?;
            encode_optional_string(encoder, Field::AssertionMessage, failure.message())?;
        }
        TestOutcome::Panicked(report) => {
            encoder.u8(4);

            encoder.u8(match report.cause() {
                TestPanicCause::Message => 0,
                TestPanicCause::Assertion => 1,
                TestPanicCause::RuntimePanic => 3,
                TestPanicCause::AllocationFailure => 4,
                TestPanicCause::EntryFailure => 5,
                TestPanicCause::WorkerFormationFailure(_) => 8,
                TestPanicCause::MemoryLayoutSizeOverflow => 6,
                TestPanicCause::MemoryLayoutUnsupportedAlignment => 7,
            });

            if let TestPanicCause::WorkerFormationFailure(failure) = report.cause() {
                encoder.u32(failure.stage);
                encoder.u32(failure.category);
                encoder.u64(u64::from_le_bytes(failure.native_code.to_le_bytes()));
            }

            encode_optional_source(encoder, report.source())?;

            encoder.string(Field::PanicMessage, report.message())?;
        }
        TestOutcome::TimedOut(limit) => {
            encoder.u8(5);
            encoder.u64(limit.nanoseconds());
        }
        TestOutcome::Cancelled(source) => {
            encoder.u8(6);

            encoder.u8(match source {
                TestCancellationSource::Command => 0,
                TestCancellationSource::Invocation => 1,
            });
        }
        TestOutcome::InfrastructureFailed(failure) => {
            encoder.u8(7);
            encode_infrastructure_failure(encoder, *failure);
        }
    }

    Ok(())
}

fn decode_outcome(decoder: &mut Decoder<'_>) -> Result<TestOutcome, TestProtocolError> {
    match decoder.u8(Field::OutcomeKind)? {
        0 => Ok(TestOutcome::Passed),
        1 => {
            let error_type = decode_error_type(decoder)?;
            let source = decode_optional_source(decoder)?;
            let formatted_value = decode_optional_string(decoder, Field::FormattedValue)?.map(Arc::from);

            Ok(TestOutcome::ReturnedError { error_type, source, formatted_value })
        }
        2 => {
            let source = decode_optional_source(decoder)?;

            Ok(TestOutcome::ExplicitFailure(ExplicitTestFailure::new(
                source,
                decoder.string(Field::FailureMessage)?,
            )))
        }
        3 => {
            let source = decode_source(decoder)?;

            match decode_optional_string(decoder, Field::AssertionMessage)? {
                Some(message) => Ok(TestOutcome::AssertionFailure(AssertionFailure::with_message(source, message))),
                None => Ok(TestOutcome::AssertionFailure(AssertionFailure::without_message(source))),
            }
        }
        4 => {
            let cause = decode_panic_cause(decoder)?;
            let source = decode_optional_source(decoder)?;

            Ok(TestOutcome::Panicked(TestPanicReport::new(
                cause,
                source,
                decoder.string(Field::PanicMessage)?,
            )))
        }
        5 => Ok(TestOutcome::TimedOut(TestDuration::from_nanoseconds(
            decoder.u64(Field::TimeoutLimit)?,
        ))),
        6 => Ok(TestOutcome::Cancelled(match decoder.u8(Field::CancellationSource)? {
            0 => TestCancellationSource::Command,
            1 => TestCancellationSource::Invocation,
            actual => return Err(unknown(decoder, Field::CancellationSource, actual)),
        })),
        7 => Ok(TestOutcome::InfrastructureFailed(decode_infrastructure_failure(decoder)?)),
        actual => Err(unknown(decoder, Field::OutcomeKind, actual)),
    }
}

fn decode_panic_cause(decoder: &mut Decoder<'_>) -> Result<TestPanicCause, TestProtocolError> {
    Ok(match decoder.u8(Field::PanicCause)? {
        0 => TestPanicCause::Message,
        1 => TestPanicCause::Assertion,
        3 => TestPanicCause::RuntimePanic,
        4 => TestPanicCause::AllocationFailure,
        5 => TestPanicCause::EntryFailure,
        6 => TestPanicCause::MemoryLayoutSizeOverflow,
        7 => TestPanicCause::MemoryLayoutUnsupportedAlignment,
        8 => {
            let stage = decoder.u32(Field::WorkerStage)?;

            if !(1..=4).contains(&stage) {
                return Err(decoder.malformed(Cause::InvalidDiscriminant {
                    field: Field::WorkerStage,
                    actual: u64::from(stage),
                }));
            }

            TestPanicCause::WorkerFormationFailure(bray_runtime_abi::NativeWorkerFailure {
                stage,
                category: decoder.u32(Field::WorkerStatusCategory)?,
                native_code: i64::from_le_bytes(decoder.u64(Field::WorkerNativeCode)?.to_le_bytes()),
            })
        }
        actual => return Err(unknown(decoder, Field::PanicCause, actual)),
    })
}

fn encode_stream(encoder: &mut Encoder, stream: &CapturedStream) -> Result<(), TestProtocolError> {
    encoder.u8(match stream.policy() {
        CapturedStreamPolicy::Captured => 0,
        CapturedStreamPolicy::Inherited => 1,
        CapturedStreamPolicy::Discarded => 2,
    });

    encoder.bytes(Field::CapturedBytes, stream.bytes())?;
    encoder.u64(stream.discarded_byte_count());

    match stream.failure() {
        Some(failure) => {
            encoder.u8(1);

            encoder.u8(match failure.kind() {
                TestStreamFailureKind::ResourceExhausted => 0,
                TestStreamFailureKind::SinkUnavailable => 1,
                TestStreamFailureKind::Platform => 2,
            });

            match failure.platform_code() {
                Some(code) => {
                    encoder.u8(1);
                    encoder.u64(u64::from_le_bytes(code.to_le_bytes()));
                }
                None => encoder.u8(0),
            }
        }
        None => encoder.u8(0),
    }

    Ok(())
}

fn decode_stream(decoder: &mut Decoder<'_>) -> Result<CapturedStream, TestProtocolError> {
    let policy = match decoder.u8(Field::StreamPolicy)? {
        0 => CapturedStreamPolicy::Captured,
        1 => CapturedStreamPolicy::Inherited,
        2 => CapturedStreamPolicy::Discarded,
        actual => return Err(unknown(decoder, Field::StreamPolicy, actual)),
    };

    let bytes = decoder.bytes(Field::CapturedBytes)?.to_vec();
    let discarded = decoder.u64(Field::DiscardedByteCount)?;

    let failure = if decoder.present(Field::StreamFailure)? {
        let kind = match decoder.u8(Field::StreamFailureKind)? {
            0 => TestStreamFailureKind::ResourceExhausted,
            1 => TestStreamFailureKind::SinkUnavailable,
            2 => TestStreamFailureKind::Platform,
            actual => return Err(unknown(decoder, Field::StreamFailureKind, actual)),
        };

        let platform_code = if decoder.present(Field::PlatformCode)? {
            Some(i64::from_le_bytes(decoder.u64(Field::PlatformCode)?.to_le_bytes()))
        } else {
            None
        };

        Some(TestStreamFailure::new(kind, platform_code))
    } else {
        None
    };

    let captured = bytes.len() as u64;

    let cause = match policy {
        CapturedStreamPolicy::Captured => return Ok(CapturedStream::captured(bytes, discarded, failure)),
        CapturedStreamPolicy::Inherited if captured > 0 => Cause::InheritedStreamBytes { count: captured },
        CapturedStreamPolicy::Inherited if discarded > 0 => Cause::InheritedStreamDiscardedBytes { count: discarded },
        CapturedStreamPolicy::Inherited => return Ok(CapturedStream::inherited(failure)),
        CapturedStreamPolicy::Discarded if captured > 0 => Cause::DiscardedStreamBytes { count: captured },
        CapturedStreamPolicy::Discarded if discarded > 0 => Cause::DiscardedStreamDiscardedBytes { count: discarded },
        CapturedStreamPolicy::Discarded if failure.is_some() => Cause::DiscardedStreamFailure,
        CapturedStreamPolicy::Discarded => return Ok(CapturedStream::discarded()),
    };

    Err(decoder.malformed(cause))
}

fn encode_optional_source(encoder: &mut Encoder, source: Option<TestSourceAnchor>) -> Result<(), TestProtocolError> {
    match source {
        Some(source) => {
            encoder.u8(1);
            encode_source(encoder, source)?;
        }
        None => encoder.u8(0),
    }

    Ok(())
}

fn decode_optional_source(decoder: &mut Decoder<'_>) -> Result<Option<TestSourceAnchor>, TestProtocolError> {
    if decoder.present(Field::Source)? {
        decode_source(decoder).map(Some)
    } else {
        Ok(None)
    }
}

fn encode_optional_string(encoder: &mut Encoder, field: Field, value: Option<&str>) -> Result<(), TestProtocolError> {
    match value {
        Some(value) => {
            encoder.u8(1);
            encoder.string(field, value)?;
        }
        None => encoder.u8(0),
    }

    Ok(())
}

fn decode_optional_string<'bytes>(
    decoder: &mut Decoder<'bytes>,
    field: Field,
) -> Result<Option<&'bytes str>, TestProtocolError> {
    if decoder.present(field)? {
        decoder.string(field).map(Some)
    } else {
        Ok(None)
    }
}

fn encode_infrastructure_failure(encoder: &mut Encoder, failure: TestInfrastructureFailure) {
    encoder.u8(match failure.kind() {
        kind @ (TestInfrastructureFailureKind::HostCommandUnreadable
        | TestInfrastructureFailureKind::HostCommandRejected
        | TestInfrastructureFailureKind::HostControlRejected
        | TestInfrastructureFailureKind::ResultCommandMismatch
        | TestInfrastructureFailureKind::ResultCatalogMismatch
        | TestInfrastructureFailureKind::HostResultUnwritable
        | TestInfrastructureFailureKind::ResultMalformed(_)
        | TestInfrastructureFailureKind::ResultUnsupportedVersion
        | TestInfrastructureFailureKind::HostOperation(_)
        | TestInfrastructureFailureKind::HostExitedUnsuccessfully
        | TestInfrastructureFailureKind::ResultFileMissing
        | TestInfrastructureFailureKind::ResultFileEmpty
        | TestInfrastructureFailureKind::ForcedAfterTimeout
        | TestInfrastructureFailureKind::ForcedAfterCancellation) => {
            panic!("only the runner observes this failure, so a host never reports it: {kind:?}")
        }
        // Numbers 1 to 6 belonged to retired kinds and stay unused.
        TestInfrastructureFailureKind::EntryErrorWithoutDeclaredType => 0,
        TestInfrastructureFailureKind::TimeoutRuntime => 7,
        TestInfrastructureFailureKind::TimeoutCallbackResources => 8,
        TestInfrastructureFailureKind::TimeoutDeadlineOverflow => 9,
        TestInfrastructureFailureKind::TimeoutCapacity => 10,
        TestInfrastructureFailureKind::TimeoutStorage => 11,
        TestInfrastructureFailureKind::TimeoutIdentityExhausted => 12,
        TestInfrastructureFailureKind::TimeoutClosed => 13,
        TestInfrastructureFailureKind::TimeoutClock(_) => 14,
        TestInfrastructureFailureKind::ResultResourceLimit(_) => 15,
        TestInfrastructureFailureKind::RuntimeFailure => 16,
        TestInfrastructureFailureKind::SuppressedOutcomeStorage => 17,
        TestInfrastructureFailureKind::PanicMessageStorage => 18,
        TestInfrastructureFailureKind::PanicMessageCopy => 19,
        TestInfrastructureFailureKind::EntryWithoutOutcome => 20,
        TestInfrastructureFailureKind::Cleanup(_) => 21,
    });

    if let TestInfrastructureFailureKind::TimeoutClock(status) = failure.kind() {
        encoder.u32(status.category());
        encoder.u64(status.native_code().cast_unsigned());
    }

    if let TestInfrastructureFailureKind::ResultResourceLimit(limit) = failure.kind() {
        encode_limit(encoder, limit);
    }

    if let TestInfrastructureFailureKind::Cleanup(failures) = failure.kind() {
        for cause in [
            failures.execution_scopes,
            failures.thread_attachments,
            failures.retained_owners,
            failures.entry_continuations,
            failures.product_task_entries,
            failures.timeout_registrations,
        ] {
            encoder.u32(cause.count);

            match cause.first_status {
                Some(status) => {
                    encoder.u8(1);
                    encoder.u32(status);
                }
                None => encoder.u8(0),
            }
        }
    }

    match failure.detail_code() {
        Some(code) => {
            encoder.u8(1);
            encoder.u64(code);
        }
        None => encoder.u8(0),
    }

    match failure.host_termination() {
        None => encoder.u8(0),
        Some(TestHostTermination::ExitCode { code }) => {
            encoder.u8(1);
            encoder.u32(code.cast_unsigned());
        }
        Some(TestHostTermination::Signal { signal }) => {
            encoder.u8(2);
            encoder.u64(signal.cast_unsigned());
        }
    }
}

fn decode_infrastructure_failure(decoder: &mut Decoder<'_>) -> Result<TestInfrastructureFailure, TestProtocolError> {
    let kind = match decoder.u8(Field::InfrastructureFailureKind)? {
        0 => TestInfrastructureFailureKind::EntryErrorWithoutDeclaredType,
        7 => TestInfrastructureFailureKind::TimeoutRuntime,
        8 => TestInfrastructureFailureKind::TimeoutCallbackResources,
        9 => TestInfrastructureFailureKind::TimeoutDeadlineOverflow,
        10 => TestInfrastructureFailureKind::TimeoutCapacity,
        11 => TestInfrastructureFailureKind::TimeoutStorage,
        12 => TestInfrastructureFailureKind::TimeoutIdentityExhausted,
        13 => TestInfrastructureFailureKind::TimeoutClosed,
        14 => TestInfrastructureFailureKind::TimeoutClock(bray_runtime_abi::NativePlatformStatus::new(
            decoder.u32(Field::ClockStatusCategory)?,
            decoder.u64(Field::ClockNativeCode)?.cast_signed(),
        )),
        15 => TestInfrastructureFailureKind::ResultResourceLimit(decode_limit(decoder)?),
        16 => TestInfrastructureFailureKind::RuntimeFailure,
        17 => TestInfrastructureFailureKind::SuppressedOutcomeStorage,
        18 => TestInfrastructureFailureKind::PanicMessageStorage,
        19 => TestInfrastructureFailureKind::PanicMessageCopy,
        20 => TestInfrastructureFailureKind::EntryWithoutOutcome,
        21 => TestInfrastructureFailureKind::Cleanup(TestCleanupFailures {
            execution_scopes: decode_cleanup_cause(decoder, Field::CleanupExecutionScopes)?,
            thread_attachments: decode_cleanup_cause(decoder, Field::CleanupThreadAttachments)?,
            retained_owners: decode_cleanup_cause(decoder, Field::CleanupRetainedOwners)?,
            entry_continuations: decode_cleanup_cause(decoder, Field::CleanupEntryContinuations)?,
            product_task_entries: decode_cleanup_cause(decoder, Field::CleanupProductTaskEntries)?,
            timeout_registrations: decode_cleanup_cause(decoder, Field::CleanupTimeoutRegistrations)?,
        }),
        actual => return Err(unknown(decoder, Field::InfrastructureFailureKind, actual)),
    };

    let detail = if decoder.present(Field::DetailCode)? {
        Some(decoder.u64(Field::DetailCode)?)
    } else {
        None
    };

    let termination = match decoder.u8(Field::HostTermination)? {
        0 => return Ok(TestInfrastructureFailure::new(kind, detail)),
        1 => TestHostTermination::ExitCode { code: decoder.u32(Field::ExitCode)?.cast_signed() },
        2 => TestHostTermination::Signal { signal: decoder.u64(Field::Signal)?.cast_signed() },
        actual => return Err(unknown(decoder, Field::HostTermination, actual)),
    };

    Ok(TestInfrastructureFailure::new(kind, detail).with_host_termination(termination))
}

fn decode_cleanup_cause(decoder: &mut Decoder<'_>, field: Field) -> Result<TestCleanupCause, TestProtocolError> {
    let count = decoder.u32(field)?;

    let first_status = if decoder.present(field)? {
        Some(decoder.u32(field)?)
    } else {
        None
    };

    Ok(TestCleanupCause { count, first_status })
}

/// Encodes a protocol bound that the host's original result exceeded.
fn encode_limit(encoder: &mut Encoder, limit: DiagnosticTestProtocolLimitExceeded) {
    match limit.context {
        Context::Record => encoder.u8(0),
        Context::CatalogEntry { index } => {
            encoder.u8(1);
            encoder.u64(index);
        }
        Context::ModulePathSegment { entry, segment } => {
            encoder.u8(2);
            encoder.u64(entry);
            encoder.u64(segment);
        }
        Context::Outcome => encoder.u8(3),
        Context::SuppressedOutcome { index } => {
            encoder.u8(4);
            encoder.u64(index);
        }
        Context::StandardOutput => encoder.u8(5),
        Context::StandardError => encoder.u8(6),
    }

    match limit.limit {
        Limit::RecordBytes => encoder.u8(0),
        Limit::Items(field) => {
            encoder.u8(1);
            encoder.u8(field_number(field));
        }
        Limit::Bytes(field) => {
            encoder.u8(2);
            encoder.u8(field_number(field));
        }
    }

    encoder.u64(limit.actual);
    encoder.u64(limit.maximum);
}

fn decode_limit(decoder: &mut Decoder<'_>) -> Result<DiagnosticTestProtocolLimitExceeded, TestProtocolError> {
    let context = match decoder.u8(Field::LimitContext)? {
        0 => Context::Record,
        1 => Context::CatalogEntry { index: decoder.u64(Field::LimitContextIndex)? },
        2 => Context::ModulePathSegment {
            entry: decoder.u64(Field::LimitContextIndex)?,
            segment: decoder.u64(Field::LimitContextSegment)?,
        },
        3 => Context::Outcome,
        4 => Context::SuppressedOutcome { index: decoder.u64(Field::LimitContextIndex)? },
        5 => Context::StandardOutput,
        6 => Context::StandardError,
        actual => return Err(unknown(decoder, Field::LimitContext, actual)),
    };

    let limit = match decoder.u8(Field::LimitKind)? {
        0 => Limit::RecordBytes,
        1 => Limit::Items(decode_field(decoder)?),
        2 => Limit::Bytes(decode_field(decoder)?),
        actual => return Err(unknown(decoder, Field::LimitKind, actual)),
    };

    Ok(DiagnosticTestProtocolLimitExceeded {
        context,
        limit,
        actual: decoder.u64(Field::LimitActual)?,
        maximum: decoder.u64(Field::LimitMaximum)?,
    })
}

/// Returns a field's stable wire number, its position in the field list.
fn field_number(field: Field) -> u8 {
    let position = Field::ALL
        .iter()
        .position(|candidate| *candidate == field)
        .expect("the field list holds every field");

    u8::try_from(position).expect("the field list fits one byte")
}

fn decode_field(decoder: &mut Decoder<'_>) -> Result<Field, TestProtocolError> {
    let number = decoder.u8(Field::LimitField)?;

    Field::ALL
        .get(usize::from(number))
        .copied()
        .ok_or_else(|| unknown(decoder, Field::LimitField, number))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use crate::{
        CapturedStream, ExplicitTestFailure, TestCaptureLimits, TestCapturePolicy, TestCatalogDigest,
        TestCatalogEntryId, TestDuration, TestErrorTypeIdentity, TestHostCommand, TestHostCommandId, TestHostControl,
        TestHostResult, TestInfrastructureFailureKind, TestOutcome, TestPanicCause, TestPanicReport, TestSourceAnchor,
        TestTimeoutPolicy,
    };
    use bray_diagnostics::{
        DiagnosticTestProtocolContext as Context, DiagnosticTestProtocolField as Field,
        DiagnosticTestProtocolMalformedCause as Cause,
    };
    use bray_source::{SourceId, SourceSpan, SourceVersion, TextRange, TextSize};

    #[test]
    fn infrastructure_failures_preserve_causes_and_native_termination() {
        let failures = [
            (TestInfrastructureFailureKind::EntryErrorWithoutDeclaredType, None),
            (TestInfrastructureFailureKind::RuntimeFailure, Some(9)),
            (TestInfrastructureFailureKind::SuppressedOutcomeStorage, None),
            (TestInfrastructureFailureKind::PanicMessageStorage, None),
            (TestInfrastructureFailureKind::PanicMessageCopy, Some(4)),
            (TestInfrastructureFailureKind::EntryWithoutOutcome, None),
            (
                TestInfrastructureFailureKind::Cleanup(crate::TestCleanupFailures {
                    execution_scopes: crate::TestCleanupCause { count: 1, first_status: Some(4) },
                    thread_attachments: crate::TestCleanupCause { count: 2, first_status: Some(1) },
                    retained_owners: crate::TestCleanupCause { count: 3, first_status: None },
                    ..Default::default()
                }),
                None,
            ),
            (TestInfrastructureFailureKind::TimeoutRuntime, Some(5)),
            (TestInfrastructureFailureKind::TimeoutCallbackResources, Some(3)),
            (TestInfrastructureFailureKind::TimeoutDeadlineOverflow, None),
            (TestInfrastructureFailureKind::TimeoutCapacity, None),
            (TestInfrastructureFailureKind::TimeoutStorage, None),
            (TestInfrastructureFailureKind::TimeoutIdentityExhausted, None),
            (TestInfrastructureFailureKind::TimeoutClosed, None),
            (
                TestInfrastructureFailureKind::TimeoutClock(bray_runtime_abi::NativePlatformStatus::new(12, i64::MIN)),
                None,
            ),
            (
                TestInfrastructureFailureKind::ResultResourceLimit(
                    bray_diagnostics::DiagnosticTestProtocolLimitExceeded {
                        context: Context::ModulePathSegment { entry: 2, segment: 1 },
                        limit: bray_diagnostics::DiagnosticTestProtocolLimit::Bytes(Field::PanicMessage),
                        actual: 2_000_000,
                        maximum: 1_048_576,
                    },
                ),
                None,
            ),
        ];

        for (kind, detail) in failures {
            for termination in [
                crate::TestHostTermination::ExitCode { code: 0 },
                crate::TestHostTermination::ExitCode { code: i32::MIN },
                crate::TestHostTermination::Signal { signal: 6 },
            ] {
                let result = TestHostResult::after_cleanup(
                    TestHostCommandId::from_bytes([3; 32]),
                    TestCatalogDigest::from_bytes([4; 32]),
                    TestOutcome::InfrastructureFailed(
                        crate::TestInfrastructureFailure::new(kind, detail).with_host_termination(termination),
                    ),
                    CapturedStream::captured(b"startup".iter().copied(), 9, None),
                    CapturedStream::discarded(),
                );

                let mut bytes = Vec::new();

                super::write_host_result(&mut bytes, &result).expect("encode native failure result");

                let decoded = super::read_host_result(&mut bytes.as_slice()).expect("decode native failure result");

                assert_eq!(decoded, result);
            }
        }
    }

    #[test]
    fn host_commands_and_results_round_trip_through_bounded_frames() {
        let command = TestHostCommand::new(
            TestHostCommandId::from_bytes([3; 32]),
            TestCatalogDigest::from_bytes([4; 32]),
            TestCatalogEntryId::new(7),
            TestTimeoutPolicy::Limit(TestDuration::from_nanoseconds(50)),
            TestCapturePolicy::Captured(TestCaptureLimits::new(1024, 1536)),
            TestErrorTypeIdentity::try_new("example.tests.Error"),
        );

        let mut command_bytes = Vec::new();

        super::write_host_command(&mut command_bytes, &command)
            .unwrap_or_else(|error| panic!("test command must encode: {error:?}"));

        let decoded_command = super::read_host_command(&mut Cursor::new(command_bytes))
            .unwrap_or_else(|error| panic!("test command must decode: {error:?}"));

        assert_eq!(decoded_command, command);

        let source = TestSourceAnchor::new(
            [0; 32],
            SourceSpan::new(SourceId::new(3), TextRange::new(TextSize::new(4), TextSize::new(9))),
            SourceVersion::new(2),
        );

        let result = TestHostResult::after_cleanup(
            command.id(),
            command.catalog_digest(),
            TestOutcome::ExplicitFailure(ExplicitTestFailure::new(Some(source), "failed")),
            CapturedStream::captured(b"out".iter().copied(), 2, None),
            CapturedStream::discarded(),
        );

        let mut result_bytes = Vec::new();

        super::write_host_result(&mut result_bytes, &result)
            .unwrap_or_else(|error| panic!("test result must encode: {error:?}"));

        let decoded_result = super::read_host_result(&mut Cursor::new(result_bytes))
            .unwrap_or_else(|error| panic!("test result must decode: {error:?}"));

        assert_eq!(decoded_result, result);

        let source_free = TestHostResult::after_cleanup(
            command.id(),
            command.catalog_digest(),
            TestOutcome::ExplicitFailure(ExplicitTestFailure::new(None, "source unavailable")),
            CapturedStream::discarded(),
            CapturedStream::discarded(),
        );

        let mut source_free_bytes = Vec::new();

        super::write_host_result(&mut source_free_bytes, &source_free)
            .expect("source-free explicit failure must encode");

        let decoded = super::read_host_result(&mut Cursor::new(source_free_bytes))
            .expect("source-free explicit failure must decode");

        assert_eq!(decoded, source_free);
    }

    #[test]
    fn panic_causes_survive_host_result_transport() {
        for cause in [
            TestPanicCause::Message,
            TestPanicCause::Assertion,
            TestPanicCause::RuntimePanic,
            TestPanicCause::AllocationFailure,
            TestPanicCause::EntryFailure,
            TestPanicCause::MemoryLayoutSizeOverflow,
            TestPanicCause::MemoryLayoutUnsupportedAlignment,
            TestPanicCause::WorkerFormationFailure(bray_runtime_abi::NativeWorkerFailure {
                stage: 2,
                category: 12,
                native_code: i64::MIN,
            }),
            TestPanicCause::WorkerFormationFailure(bray_runtime_abi::NativeWorkerFailure {
                stage: 3,
                category: 3,
                native_code: i64::MAX,
            }),
        ] {
            let result = TestHostResult::after_cleanup(
                TestHostCommandId::from_bytes([3; 32]),
                TestCatalogDigest::from_bytes([4; 32]),
                TestOutcome::Panicked(TestPanicReport::new(cause, None, "retained incident")),
                CapturedStream::discarded(),
                CapturedStream::discarded(),
            );

            let mut bytes = Vec::new();

            super::write_host_result(&mut bytes, &result).expect("panic result must encode");

            let decoded = super::read_host_result(&mut Cursor::new(bytes)).expect("panic result must decode");

            assert_eq!(decoded, result);
        }
    }

    #[test]
    fn suppression_preserves_every_cause_in_encounter_order() {
        let source = TestSourceAnchor::new(
            [9; 32],
            SourceSpan::new(SourceId::new(2), TextRange::new(TextSize::new(3), TextSize::new(7))),
            SourceVersion::new(11),
        );

        let result = TestHostResult::after_cleanup(
            TestHostCommandId::from_bytes([3; 32]),
            TestCatalogDigest::from_bytes([4; 32]),
            TestOutcome::Panicked(TestPanicReport::new(TestPanicCause::Message, Some(source), "body")),
            CapturedStream::discarded(),
            CapturedStream::discarded(),
        )
        .with_suppressed(vec![
            TestOutcome::ReturnedError {
                error_type: TestErrorTypeIdentity::from_digest([29; 32]),
                source: Some(source),
                formatted_value: None,
            },
            TestOutcome::Panicked(TestPanicReport::new(TestPanicCause::Assertion, Some(source), "destruction")),
            TestOutcome::Panicked(TestPanicReport::new(TestPanicCause::AllocationFailure, None, "release")),
        ]);

        let mut bytes = Vec::new();

        super::write_host_result(&mut bytes, &result).expect("fixture `super::write_host_result` call must succeed");

        assert_eq!(
            super::read_host_result(&mut Cursor::new(bytes))
                .expect("fixture `super::read_host_result` call must succeed"),
            result
        );
    }

    #[test]
    fn host_control_messages_round_trip() {
        let mut bytes = Vec::new();

        super::write_host_control(&mut bytes, TestHostControl::Cancel)
            .unwrap_or_else(|error| panic!("test control must encode: {error:?}"));

        let decoded = super::read_host_control(&mut Cursor::new(bytes))
            .unwrap_or_else(|error| panic!("test control must decode: {error:?}"));

        assert_eq!(decoded, TestHostControl::Cancel);
    }

    #[test]
    fn captured_streams_accept_the_default_one_mebibyte_limit() {
        let command_id = TestHostCommandId::from_bytes([8; 32]);
        let catalog_digest = TestCatalogDigest::from_bytes([9; 32]);
        let bytes = vec![b'x'; 1024 * 1024];

        let result = TestHostResult::after_cleanup(
            command_id,
            catalog_digest,
            TestOutcome::Passed,
            CapturedStream::captured(bytes, 0, None),
            CapturedStream::discarded(),
        );

        let mut encoded = Vec::new();

        super::write_host_result(&mut encoded, &result)
            .unwrap_or_else(|error| panic!("bounded capture must encode: {error:?}"));

        let decoded = super::read_host_result(&mut Cursor::new(encoded))
            .unwrap_or_else(|error| panic!("bounded capture must decode: {error:?}"));

        assert_eq!(decoded, result);
    }

    fn raw_result(outcome: &[u8], suppressed: &[&[u8]], standard_output: &[u8]) -> Vec<u8> {
        let mut encoder = super::Encoder::new(super::RESULT_MAGIC);

        encoder.bytes(Field::CommandId, &[3; 32]).expect("command id");
        encoder.bytes(Field::CatalogDigest, &[4; 32]).expect("catalog digest");
        raw(&mut encoder, outcome);

        encoder
            .count(Field::SuppressedOutcomes, suppressed.len())
            .expect("suppressed count");

        for incident in suppressed {
            raw(&mut encoder, incident);
        }

        raw(&mut encoder, standard_output);
        raw(&mut encoder, &DISCARDED_STREAM);

        let mut frame = Vec::new();

        super::write_frame(&mut frame, &encoder.finish().expect("raw result")).expect("raw frame");

        frame
    }

    fn raw(encoder: &mut super::Encoder, bytes: &[u8]) {
        for byte in bytes {
            encoder.u8(*byte);
        }
    }

    /// Policy, empty captured bytes, no discarded bytes and no failure.
    const DISCARDED_STREAM: [u8; 14] = [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

    fn stream(policy: u8, captured: &[u8], discarded: u8, failure: bool) -> Vec<u8> {
        let mut bytes = vec![policy];

        bytes.extend_from_slice(&u32::try_from(captured.len()).expect("small capture").to_le_bytes());
        bytes.extend_from_slice(captured);
        bytes.extend_from_slice(&u64::from(discarded).to_le_bytes());

        bytes.extend_from_slice(if failure {
            &[1, 0, 0]
        } else {
            &[0]
        });

        bytes
    }

    fn malformed(context: Context, cause: Cause) -> Result<(), super::TestProtocolError> {
        Err(super::TestProtocolError::Malformed(
            bray_diagnostics::DiagnosticTestProtocolMalformed { context, cause },
        ))
    }

    #[test]
    fn decoded_results_name_the_exact_part_and_defect() {
        let valid_stream = stream(0, b"", 0, false);

        let panic_with_text = |text: &[u8]| {
            let mut bytes = vec![4, 0, 0];

            bytes.extend_from_slice(&u32::try_from(text.len()).expect("small text").to_le_bytes());
            bytes.extend_from_slice(text);

            bytes
        };

        let cases: [(Vec<u8>, Context, Cause); 10] = [
            (
                raw_result(&[9], &[], &valid_stream),
                Context::Outcome,
                Cause::InvalidDiscriminant { field: Field::OutcomeKind, actual: 9 },
            ),
            (
                raw_result(&[0], &[&[0], &[6, 2]], &valid_stream),
                Context::SuppressedOutcome { index: 1 },
                Cause::InvalidDiscriminant { field: Field::CancellationSource, actual: 2 },
            ),
            (
                raw_result(&[2, 5], &[], &valid_stream),
                Context::Outcome,
                Cause::InvalidPresence { field: Field::Source, actual: 5 },
            ),
            (
                raw_result(&[4, 8, 9, 0, 0, 0], &[], &valid_stream),
                Context::Outcome,
                Cause::InvalidDiscriminant { field: Field::WorkerStage, actual: 9 },
            ),
            (
                raw_result(&panic_with_text(b"ok\xff"), &[], &valid_stream),
                Context::Outcome,
                Cause::InvalidUtf8 { field: Field::PanicMessage, offset: 2 },
            ),
            (
                raw_result(&[0], &[], &stream(1, b"abc", 0, false)),
                Context::StandardOutput,
                Cause::InheritedStreamBytes { count: 3 },
            ),
            (
                raw_result(&[0], &[], &stream(1, b"", 4, false)),
                Context::StandardOutput,
                Cause::InheritedStreamDiscardedBytes { count: 4 },
            ),
            (
                raw_result(&[0], &[], &stream(2, b"a", 0, false)),
                Context::StandardOutput,
                Cause::DiscardedStreamBytes { count: 1 },
            ),
            (
                raw_result(&[0], &[], &stream(2, b"", 6, false)),
                Context::StandardOutput,
                Cause::DiscardedStreamDiscardedBytes { count: 6 },
            ),
            (
                raw_result(&[0], &[], &stream(2, b"", 0, true)),
                Context::StandardOutput,
                Cause::DiscardedStreamFailure,
            ),
        ];

        for (bytes, context, cause) in cases {
            assert_eq!(
                super::read_host_result(&mut bytes.as_slice()).map(|_| ()),
                malformed(context, cause)
            );
        }

        // An inherited stream may still report why its sink failed.
        let inherited_failure = raw_result(&[0], &[], &stream(1, b"", 0, true));

        assert!(super::read_host_result(&mut inherited_failure.as_slice()).is_ok());
    }

    #[test]
    fn decoded_host_messages_name_the_exact_defect() {
        let mut control = super::Encoder::new(super::CONTROL_MAGIC);

        control.u8(4);

        let mut control_frame = Vec::new();

        super::write_frame(&mut control_frame, &control.finish().expect("raw control")).expect("raw frame");

        assert_eq!(
            super::read_host_control(&mut control_frame.as_slice()).map(|_| ()),
            malformed(
                Context::Record,
                Cause::InvalidDiscriminant { field: Field::ControlKind, actual: 4 }
            )
        );

        let mut command = super::Encoder::new(super::COMMAND_MAGIC);

        command.bytes(Field::CommandId, &[3; 31]).expect("short command id");

        let mut command_frame = Vec::new();

        super::write_frame(&mut command_frame, &command.finish().expect("raw command")).expect("raw frame");

        assert_eq!(
            super::read_host_command(&mut command_frame.as_slice()).map(|_| ()),
            malformed(
                Context::Record,
                Cause::LengthMismatch { field: Field::CommandId, expected: 32, actual: 31 }
            )
        );

        let mut truncated = super::Encoder::new(super::RESULT_MAGIC);

        truncated.bytes(Field::CommandId, &[3; 32]).expect("command id");
        truncated.bytes(Field::CatalogDigest, &[4; 32]).expect("catalog digest");
        raw(&mut truncated, &[5, 1, 2]);

        let mut truncated_frame = Vec::new();

        super::write_frame(&mut truncated_frame, &truncated.finish().expect("raw result")).expect("raw frame");

        assert_eq!(
            super::read_host_result(&mut truncated_frame.as_slice()).map(|_| ()),
            malformed(
                Context::Outcome,
                Cause::Truncated {
                    field: Field::TimeoutLimit,
                    part: bray_diagnostics::DiagnosticTestProtocolPart::Value,
                    required: 8,
                    remaining: 2
                }
            )
        );

        let oversized = (16_u32 * 1024 * 1024 + 1).to_le_bytes();

        assert_eq!(
            super::read_host_result(&mut oversized.as_slice()).map(|_| ()),
            Err(super::TestProtocolError::ResourceLimit(
                bray_diagnostics::DiagnosticTestProtocolLimitExceeded {
                    context: Context::Record,
                    limit: bray_diagnostics::DiagnosticTestProtocolLimit::RecordBytes,
                    actual: 16 * 1024 * 1024 + 1,
                    maximum: 16 * 1024 * 1024,
                }
            ))
        );
    }

    #[test]
    fn decoded_results_reject_retired_failure_numbers() {
        let failure = [7, 1, 0, 0];

        assert_eq!(
            super::read_host_result(&mut raw_result(&failure, &[], &stream(0, b"", 0, false)).as_slice()).map(|_| ()),
            malformed(
                Context::Outcome,
                Cause::InvalidDiscriminant { field: Field::InfrastructureFailureKind, actual: 1 }
            )
        );
    }

    #[test]
    #[should_panic(expected = "only the runner observes this failure")]
    fn hosts_never_encode_failures_that_only_the_runner_observes() {
        let result = TestHostResult::after_cleanup(
            TestHostCommandId::from_bytes([3; 32]),
            TestCatalogDigest::from_bytes([4; 32]),
            TestOutcome::InfrastructureFailed(crate::TestInfrastructureFailure::new(
                TestInfrastructureFailureKind::HostCommandRejected,
                None,
            )),
            CapturedStream::discarded(),
            CapturedStream::discarded(),
        );

        let _ = super::write_host_result(&mut Vec::new(), &result);
    }
}
