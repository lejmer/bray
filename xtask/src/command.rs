use std::io::{Read, Write};
use std::process::{Command, ExitCode, Output, Stdio};

/// Rejects any argument left after a task has read the arguments it accepts.
pub fn reject_trailing_argument(mut arguments: impl Iterator<Item = String>) -> Result<(), String> {
    match arguments.next() {
        Some(argument) => Err(format!("unexpected argument: {argument}")),
        None => Ok(()),
    }
}

/// Returns `path` as a command argument that another task can read.
pub(crate) fn utf8_argument(path: &std::path::Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("the path is not valid UTF-8: {}", path.display()))
}

/// Runs a command to completion and returns its output, or a failure that includes its output.
pub fn require_success(mut command: Command, operation: &str) -> Result<Output, String> {
    let output = command
        .output()
        .map_err(|error| format!("could not start {operation}: {error}"))?;

    if output.status.success() {
        return Ok(output);
    }

    Err(failure(operation, &output))
}

/// Runs a C, C++ or Rust compiler like [`require_success`] and also prints its standard error when it succeeds, so
/// compiler warnings reach the log.
pub fn require_compiler_success(command: Command, operation: &str) -> Result<Output, String> {
    let output = require_success(command, operation)?;

    print_compiler_warnings(operation, &output);

    Ok(output)
}

/// Prints the standard error of a successful compiler run, so compiler warnings reach the log.
pub fn print_compiler_warnings(operation: &str, output: &Output) {
    let warnings = String::from_utf8_lossy(&output.stderr);

    if !warnings.trim().is_empty() {
        eprintln!("{operation}:\n{}", warnings.trim_end());
    }
}

/// Runs a command, streaming its standard error while also capturing it for failure reports.
pub fn output_with_streamed_stderr(command: &mut Command) -> std::io::Result<Output> {
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;

    let child_stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("child stderr pipe is unavailable"))?;

    let stderr_reader = std::thread::spawn(move || stream_and_capture(child_stderr));
    let output = child.wait_with_output();

    let stderr = stderr_reader
        .join()
        .unwrap_or_else(|payload| std::panic::resume_unwind(payload))?;

    output.map(|mut output| {
        output.stderr = stderr;

        output
    })
}

fn stream_and_capture(source: impl Read) -> std::io::Result<Vec<u8>> {
    copy_and_capture(source, std::io::stderr().lock())
}

fn copy_and_capture(mut source: impl Read, mut destination: impl Write) -> std::io::Result<Vec<u8>> {
    let mut captured = Vec::new();
    let mut buffer = [0_u8; 8 * 1024];

    loop {
        let read = source.read(&mut buffer)?;

        if read == 0 {
            break;
        }

        destination.write_all(&buffer[..read])?;
        destination.flush()?;
        captured.extend_from_slice(&buffer[..read]);
    }

    Ok(captured)
}

/// Describes a failed command with its status and any captured output.
pub fn failure(operation: &str, output: &Output) -> String {
    let mut details = Vec::new();
    let standard_output = String::from_utf8_lossy(&output.stdout);
    let standard_error = String::from_utf8_lossy(&output.stderr);

    if !standard_output.trim().is_empty() {
        details.push(format!("stdout: {}", standard_output.trim()));
    }

    if !standard_error.trim().is_empty() {
        details.push(format!("stderr: {}", standard_error.trim()));
    }

    let details = if details.is_empty() {
        String::new()
    } else {
        format!(": {}", details.join(". "))
    };

    format!("{operation} failed with status {}{details}", output.status)
}

const USAGE: &str = "usage: cargo xtask <compiler-known | composition | editor | format | install | language-server | message-catalogs | package-interface | performance | pull-request | readiness | runtime-artifact | standard-library | style | test> ...";

/// Tasks that link the compiler run in the `xtask-compiler` executable.
const COMPILER_TASKS: [&str; 8] = [
    "compiler-known",
    "composition",
    "message-catalogs",
    "package-interface",
    "performance",
    "readiness",
    "runtime-artifact",
    "standard-library",
];

/// Runs the repository task command selected by process arguments.
pub fn run() -> ExitCode {
    let mut arguments = std::env::args().skip(1);

    match arguments.next().as_deref() {
        Some("editor") => crate::editor::run(arguments),
        Some("format") => crate::source_format::run(arguments),
        Some("install") => crate::install::run(arguments),
        Some("language-server") => crate::language_server::run(arguments),
        Some("pull-request") => crate::pull_request::run(arguments),
        Some("style") => crate::style::run(arguments),
        Some("test") => crate::testing::run(arguments),
        Some(task) if COMPILER_TASKS.contains(&task) => match run_compiler_task(task, arguments) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");

                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("{USAGE}");

            ExitCode::FAILURE
        }
    }
}

/// Runs a task in `xtask-compiler`, which Cargo builds in the Cargo profile of this executable.
///
/// This executable does not link the compiler, so source style, formatting and test running never wait for a
/// compiler rebuild.
pub(crate) fn run_compiler_task(task: &str, arguments: impl Iterator<Item = String>) -> Result<(), String> {
    let root = crate::workspace::root()?;

    // Keep the caller's directory so relative path arguments resolve as typed. The root manifest is virtual, so Cargo
    // still selects the default members and keeps their shared feature set.
    let mut command = Command::new("cargo");

    command
        .arg("run")
        .arg("--manifest-path")
        .arg(root.join("Cargo.toml"))
        .args([
            "--profile",
            &crate::workspace::task_profile(),
            "--bin",
            "xtask-compiler",
            "--",
            task,
        ])
        .args(arguments);

    require_status(command, "xtask-compiler")
}

/// Runs a command with inherited standard streams, so its own progress reaches the terminal.
pub(crate) fn require_status(mut command: Command, operation: &str) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|error| format!("could not start {operation}: {error}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("{operation} failed with status {status}"))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::copy_and_capture;

    #[test]
    fn streamed_child_output_is_also_retained_for_failure_diagnostics() {
        let mut streamed = Vec::new();

        let captured = copy_and_capture(Cursor::new(b"compiler progress"), &mut streamed)
            .unwrap_or_else(|error| panic!("test stream must copy: {error}"));

        assert_eq!(streamed, b"compiler progress");
        assert_eq!(captured, b"compiler progress");
    }
}
