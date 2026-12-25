use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use bray_test_protocol::{
    TEST_HOST_COMMAND_REJECTED_EXIT_CODE, TEST_HOST_COMMAND_UNREADABLE_EXIT_CODE, TEST_HOST_CONTROL_REJECTED_EXIT_CODE,
    TEST_HOST_RESULT_UNWRITABLE_EXIT_CODE, TestCancellationSource, TestCaptureLimits, TestCapturePolicy,
    TestCatalogDigest, TestCatalogEntryId, TestDuration, TestErrorTypeIdentity, TestHostCommand, TestHostCommandId,
    TestHostControl, TestOutcome, TestTimeoutPolicy, read_host_command, read_host_result, write_host_command,
    write_host_control,
};

use crate::standard_library::command::BuildError;

const CHECK: &str = "test process messages";

/// Bytes of the length that comes before every message.
const PREFIX: usize = 4;

/// Talks to a test process directly, as the runner never sends a damaged message.
/// `entry` is the position of a test that runs until it is cancelled.
pub(super) fn audit_messages(executable: &Path, directory: &Path, entry: usize) -> Result<(), BuildError> {
    let command = command(entry)?;
    let result = directory.join("message-result");

    for payload in damaged_payloads(&command[PREFIX..]) {
        let message = framed(&payload);

        // The Rust decoder of the protocol decides which damage matters.
        if read_host_command(&mut message.as_slice()).is_ok() {
            continue;
        }

        let output = run(executable, &result, &message)?;

        require_exit(&output, TEST_HOST_COMMAND_REJECTED_EXIT_CODE, &format!("command {payload:?}"))?;

        if output.stderr.is_empty() {
            return Err(failure(format!("command {payload:?} was rejected without a reason")));
        }
    }

    for length in [0, PREFIX - 1, PREFIX, command.len() - 1] {
        require_exit(
            &run(executable, &result, &command[..length])?,
            TEST_HOST_COMMAND_UNREADABLE_EXIT_CODE,
            &format!("command that ends after {length} bytes"),
        )?;
    }

    if result.exists() {
        return Err(failure("a rejected command produced a result"));
    }

    let mut cancelled = command.clone();

    write_host_control(&mut cancelled, TestHostControl::Cancel)
        .map_err(|error| failure(format!("could not encode the request to cancel: {error:?}")))?;

    let control = &cancelled[command.len() + PREFIX..];

    // Neither a longer control message nor one of an unknown kind may cancel the test.
    let longer = [control, &[0]].concat();
    let mut unknown = control.to_vec();

    *unknown.last_mut().expect("a control message has a kind") = 1;

    for damaged in [longer, unknown] {
        let message = [command.as_slice(), &framed(&damaged)].concat();

        require_exit(
            &run(executable, &result, &message)?,
            TEST_HOST_CONTROL_REJECTED_EXIT_CODE,
            &format!("control message {damaged:?}"),
        )?;
    }

    require_exit(
        &run(executable, &directory.join("missing").join("result"), &cancelled)?,
        TEST_HOST_RESULT_UNWRITABLE_EXIT_CODE,
        "result in a missing directory",
    )?;

    run(executable, &result, &cancelled)?;

    let mut file = std::fs::File::open(&result).map_err(|error| BuildError::read(&result, error))?;

    let answer = read_host_result(&mut file)
        .map_err(|error| failure(format!("could not decode the result of a cancelled test: {error:?}")))?;

    if !matches!(answer.outcome(), TestOutcome::Cancelled(TestCancellationSource::Command))
        || !answer.suppressed().is_empty()
    {
        return Err(failure(format!("a cancelled test reported {answer:?}")));
    }

    Ok(())
}

fn command(entry: usize) -> Result<Vec<u8>, BuildError> {
    let entry = u32::try_from(entry).expect("a test product has fewer entries than u32 can count");
    let mut bytes = Vec::new();

    write_host_command(
        &mut bytes,
        &TestHostCommand::new(
            TestHostCommandId::from_bytes([0xA1; 32]),
            TestCatalogDigest::from_bytes([0xB2; 32]),
            TestCatalogEntryId::new(entry),
            TestTimeoutPolicy::Limit(TestDuration::from_nanoseconds(60_000_000_000)),
            TestCapturePolicy::Captured(TestCaptureLimits::new(1 << 20, 1 << 20)),
            Some(TestErrorTypeIdentity::try_new("example.Error").expect("the error type has a name")),
        ),
    )
    .map_err(|error| failure(format!("could not encode the command: {error:?}")))?;

    Ok(bytes)
}

/// Returns the payload with its end missing at every position, with a byte too many, and with every byte changed.
fn damaged_payloads(payload: &[u8]) -> impl Iterator<Item = Vec<u8>> + '_ {
    let shortened = (0..payload.len()).map(|length| payload[..length].to_vec());

    let changed = (0..payload.len()).map(|index| {
        let mut bytes = payload.to_vec();

        bytes[index] ^= 0x80;

        bytes
    });

    shortened.chain(changed).chain([[payload, &[0]].concat()])
}

fn framed(payload: &[u8]) -> Vec<u8> {
    let length = u32::try_from(payload.len()).expect("a damaged message stays short");

    [&length.to_le_bytes(), payload].concat()
}

fn run(executable: &Path, result: &Path, input: &[u8]) -> Result<Output, BuildError> {
    let started = |error: std::io::Error| failure(format!("could not run {}: {error}", executable.display()));

    let mut child = Command::new(executable)
        .env("BRAY_TEST_RESULT_PATH", result)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(started)?;

    // A process that rejects a message stops reading, and its exit status says why.
    let _ = child
        .stdin
        .take()
        .expect("the process owns its configured stdin pipe")
        .write_all(input);

    child.wait_with_output().map_err(started)
}

fn require_exit(output: &Output, expected: i32, subject: &str) -> Result<(), BuildError> {
    if output.status.code() == Some(expected) {
        return Ok(());
    }

    Err(failure(format!(
        "{subject} ended the process with {}, expected {expected}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr),
    )))
}

fn failure(detail: impl Into<String>) -> BuildError {
    BuildError::conformance(CHECK, detail)
}
