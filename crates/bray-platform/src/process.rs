use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};

use crate::{PlatformError, PlatformErrorKind, PlatformOperation};

/// Native child-process stream policy.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum NativeStdio {
    /// Inherit the corresponding host stream.
    Inherit,
    /// Attach the host null device.
    Null,
    /// Create an owned parent-child pipe.
    Piped,
}

impl NativeStdio {
    fn into_stdio(self) -> Stdio {
        match self {
            Self::Inherit => Stdio::inherit(),
            Self::Null => Stdio::null(),
            Self::Piped => Stdio::piped(),
        }
    }
}

/// Owned child-process construction request.
#[derive(Debug)]
pub struct NativeProcessCommand {
    command: Command,
    stdin: NativeStdio,
    stdout: NativeStdio,
    stderr: NativeStdio,
}

impl NativeProcessCommand {
    /// Creates a command for a nonempty native program path.
    pub fn new(program: impl AsRef<OsStr>) -> Result<Self, PlatformError> {
        if program.as_ref().is_empty() {
            return Err(PlatformError::new(
                PlatformOperation::ProcessSpawn,
                PlatformErrorKind::Io(std::io::ErrorKind::InvalidInput),
            ));
        }

        Ok(Self {
            command: Command::new(program),
            stdin: NativeStdio::Inherit,
            stdout: NativeStdio::Inherit,
            stderr: NativeStdio::Inherit,
        })
    }

    /// Appends one argument without shell interpretation.
    pub fn arg(&mut self, argument: impl AsRef<OsStr>) -> &mut Self {
        self.command.arg(argument);

        self
    }

    /// Sets one child environment variable.
    pub fn env(&mut self, name: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Self {
        self.command.env(name, value);

        self
    }

    /// Removes one inherited environment variable from the child environment.
    pub fn env_remove(&mut self, name: impl AsRef<OsStr>) -> &mut Self {
        self.command.env_remove(name);

        self
    }

    /// Removes inherited environment variables from the child environment.
    pub fn env_clear(&mut self) -> &mut Self {
        self.command.env_clear();

        self
    }

    /// Sets the child working directory.
    pub fn current_dir(&mut self, directory: impl AsRef<Path>) -> &mut Self {
        self.command.current_dir(directory);

        self
    }

    /// Selects the child standard-input policy.
    pub const fn stdin(&mut self, policy: NativeStdio) -> &mut Self {
        self.stdin = policy;

        self
    }

    /// Selects the child standard-output policy.
    pub const fn stdout(&mut self, policy: NativeStdio) -> &mut Self {
        self.stdout = policy;

        self
    }

    /// Selects the child standard-error policy.
    pub const fn stderr(&mut self, policy: NativeStdio) -> &mut Self {
        self.stderr = policy;

        self
    }

    /// Creates the child and transfers stream ownership to the returned handle.
    pub fn spawn(mut self) -> Result<NativeChildProcess, PlatformError> {
        self.command.stdin(self.stdin.into_stdio());
        self.command.stdout(self.stdout.into_stdio());
        self.command.stderr(self.stderr.into_stdio());

        let child = self
            .command
            .spawn()
            .map_err(|error| PlatformError::from_io(PlatformOperation::ProcessSpawn, &error))?;

        Ok(NativeChildProcess { child })
    }

    /// Runs the child to completion and captures both output streams.
    pub fn capture(mut self, input: Option<Vec<u8>>) -> Result<NativeProcessOutput, PlatformError> {
        self.command.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });

        self.command.stdout(Stdio::piped());
        self.command.stderr(Stdio::piped());

        let mut child = self
            .command
            .spawn()
            .map_err(|error| PlatformError::from_io(PlatformOperation::ProcessSpawn, &error))?;

        let input_writer = input.and_then(|input| {
            child
                .stdin
                .take()
                .map(|mut stdin| std::thread::spawn(move || stdin.write_all(&input)))
        });

        let output = child
            .wait_with_output()
            .map_err(|error| PlatformError::from_io(PlatformOperation::ProcessWait, &error))?;

        if let Some(writer) = input_writer {
            writer
                .join()
                .map_err(|_| {
                    PlatformError::new(PlatformOperation::ProcessWait, PlatformErrorKind::SynchronizationPoisoned)
                })?
                .map_err(|error| PlatformError::from_io(PlatformOperation::ProcessWait, &error))?;
        }

        Ok(NativeProcessOutput {
            status: NativeExitStatus(output.status),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

/// Captured native child-process outcome.
#[derive(Debug)]
pub struct NativeProcessOutput {
    status: NativeExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl NativeProcessOutput {
    /// Returns the child termination status.
    pub const fn status(&self) -> NativeExitStatus {
        self.status
    }

    /// Returns bytes captured from child standard output.
    pub fn stdout(&self) -> &[u8] {
        &self.stdout
    }

    /// Returns bytes captured from child standard error.
    pub fn stderr(&self) -> &[u8] {
        &self.stderr
    }

    /// Consumes the outcome into its status and output bytes.
    pub fn into_parts(self) -> (NativeExitStatus, Vec<u8>, Vec<u8>) {
        (self.status, self.stdout, self.stderr)
    }
}

/// Owned native child-process handle.
///
/// Dropping this handle closes parent-owned handles but does not terminate the child. Runtime and
/// standard-library owners must explicitly wait, terminate, or deliberately detach it.
#[derive(Debug)]
pub struct NativeChildProcess {
    child: Child,
}

impl NativeChildProcess {
    /// Returns the host process identity.
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Takes the parent writer connected to piped child input.
    pub fn take_stdin(&mut self) -> Option<NativePipeWriter> {
        self.child.stdin.take().map(NativePipeWriter)
    }

    /// Takes the parent reader connected to piped child output.
    pub fn take_stdout(&mut self) -> Option<NativePipeReader> {
        self.child.stdout.take().map(NativePipeReader::Stdout)
    }

    /// Takes the parent reader connected to piped child error output.
    pub fn take_stderr(&mut self) -> Option<NativePipeReader> {
        self.child.stderr.take().map(NativePipeReader::Stderr)
    }

    /// Requests forceful host termination.
    pub fn terminate(&mut self) -> Result<(), PlatformError> {
        self.child
            .kill()
            .map_err(|error| PlatformError::from_io(PlatformOperation::ProcessSignal, &error))
    }

    /// Reaps the child after it terminates.
    pub fn wait(&mut self) -> Result<NativeExitStatus, PlatformError> {
        self.child
            .wait()
            .map(NativeExitStatus)
            .map_err(|error| PlatformError::from_io(PlatformOperation::ProcessWait, &error))
    }

    /// Observes termination without blocking and reaps a completed child.
    pub fn try_wait(&mut self) -> Result<Option<NativeExitStatus>, PlatformError> {
        self.child
            .try_wait()
            .map(|status| status.map(NativeExitStatus))
            .map_err(|error| PlatformError::from_io(PlatformOperation::ProcessWait, &error))
    }
}

/// Native child exit status without host-authored text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeExitStatus(ExitStatus);

impl NativeExitStatus {
    /// Returns whether the child reported successful termination.
    pub fn success(self) -> bool {
        self.0.success()
    }

    /// Returns the portable numeric exit code when available.
    pub fn code(self) -> Option<i32> {
        self.0.code()
    }

    /// Returns the exception that ended the child. A Windows process that an exception ends has the exception code as
    /// its exit code.
    pub fn exception(self) -> Option<u32> {
        if cfg!(windows) {
            self.code().and_then(exception_code)
        } else {
            None
        }
    }

    /// Returns the target termination value when no portable exit code exists.
    #[cfg(unix)]
    pub fn target_termination(self) -> Option<i64> {
        use std::os::unix::process::ExitStatusExt;

        self.0.signal().map(i64::from)
    }

    /// Returns the target termination value when no portable exit code exists.
    #[cfg(not(unix))]
    pub const fn target_termination(self) -> Option<i64> {
        None
    }
}

/// Error exceptions have the two highest bits set. A breakpoint and a single step only have the highest one.
fn exception_code(exit_code: i32) -> Option<u32> {
    let code = exit_code.cast_unsigned();

    (code >> 30 == 0b11 || matches!(code, 0x8000_0003 | 0x8000_0004)).then_some(code)
}

/// Owned parent writer connected to child standard input.
#[derive(Debug)]
pub struct NativePipeWriter(ChildStdin);

impl Write for NativePipeWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.0.write(buffer)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// Owned parent reader connected to child output.
#[derive(Debug)]
pub enum NativePipeReader {
    /// Child standard output.
    Stdout(ChildStdout),
    /// Child standard error.
    Stderr(ChildStderr),
}

impl NativePipeReader {
    /// Reads bytes already available without waiting for additional child output.
    /// A zero count means no bytes are ready and does not distinguish an open pipe from EOF.
    #[cfg(any(unix, windows))]
    pub fn read_available(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        #[cfg(unix)]
        let ready = {
            use system_interface::io::ReadReady;

            let ready = match self {
                Self::Stdout(reader) => reader.num_ready_bytes()?,
                Self::Stderr(reader) => reader.num_ready_bytes()?,
            };

            usize::try_from(ready).unwrap_or(usize::MAX).min(buffer.len())
        };

        #[cfg(windows)]
        let ready = {
            use std::os::windows::io::AsHandle;
            use system_interface::io::IoExt;

            let handle = match &*self {
                Self::Stdout(reader) => reader.as_handle(),
                Self::Stderr(reader) => reader.as_handle(),
            };

            let file = std::fs::File::from(handle.try_clone_to_owned()?);

            match IoExt::peek(&file, buffer) {
                Ok(count) => count,
                Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => 0,
                Err(error) => return Err(error),
            }
        };

        if ready == 0 {
            return Ok(0);
        }

        self.read(&mut buffer[..ready])
    }

    /// Reports that ready-byte pipe reads are unsupported on this host.
    #[cfg(not(any(unix, windows)))]
    pub fn read_available(&mut self, _buffer: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

impl Read for NativePipeReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Stdout(reader) => reader.read(buffer),
            Self::Stderr(reader) => reader.read(buffer),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::{NativeProcessCommand, NativeStdio};

    #[test]
    fn only_exception_codes_are_exceptions() {
        assert_eq!(super::exception_code(0xC000_0005_u32.cast_signed()), Some(0xC000_0005));
        assert_eq!(super::exception_code(0x8000_0003_u32.cast_signed()), Some(0x8000_0003));
        assert_eq!(super::exception_code(1), None);
        assert_eq!(super::exception_code(i32::MIN), None);
    }

    #[test]
    fn child_processes_transfer_piped_output_and_are_reaped() {
        let mut command = if cfg!(target_os = "windows") {
            let mut command = NativeProcessCommand::new("cmd")
                .unwrap_or_else(|error| panic!("test command must be valid: {error:?}"));

            command.arg("/D").arg("/C").arg("echo bray");

            command
        } else {
            let mut command = NativeProcessCommand::new("printf")
                .unwrap_or_else(|error| panic!("test command must be valid: {error:?}"));

            command.arg("bray");

            command
        };

        command.stdout(NativeStdio::Piped);

        let mut child = command
            .spawn()
            .unwrap_or_else(|error| panic!("test child must spawn: {error:?}"));

        let Some(mut output) = child.take_stdout() else {
            panic!("piped output must be owned by the parent");
        };

        let mut bytes = Vec::new();

        output
            .read_to_end(&mut bytes)
            .unwrap_or_else(|error| panic!("test output must be readable: {error:?}"));

        let status = child
            .wait()
            .unwrap_or_else(|error| panic!("test child must be reaped: {error:?}"));

        assert!(status.success());

        let expected: &[u8] = if cfg!(target_os = "windows") {
            b"bray\r\n"
        } else {
            b"bray"
        };

        assert_eq!(bytes, expected);
    }

    #[test]
    fn completed_processes_capture_output_and_supplied_input() {
        let command = if cfg!(target_os = "windows") {
            let mut command = NativeProcessCommand::new("cmd")
                .unwrap_or_else(|error| panic!("test command must be valid: {error:?}"));

            command.arg("/D").arg("/V:ON").arg("/C").arg("set /p input=& echo !input!");

            command
        } else {
            NativeProcessCommand::new("cat").unwrap_or_else(|error| panic!("test command must be valid: {error:?}"))
        };

        let output = command
            .capture(Some(b"bray\n".to_vec()))
            .unwrap_or_else(|error| panic!("test child must complete: {error:?}"));

        assert!(output.status().success());

        let expected: &[u8] = if cfg!(target_os = "windows") {
            b"bray\r\n"
        } else {
            b"bray\n"
        };

        assert_eq!(output.stdout(), expected);
        assert!(output.stderr().is_empty());
    }
}
