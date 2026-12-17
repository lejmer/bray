use std::ffi::OsString;
use std::hash::Hasher;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use bray_base::StableDigestHasher;
use bray_platform::{
    NativeChildProcess, NativeProcessCommand, NativeStdio, PlatformError, PlatformErrorKind, PlatformOperation,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tool {
    Compiler,
    Formatter,
    LanguageServer,
}

impl Tool {
    const fn environment_variable(self) -> &'static str {
        match self {
            Self::Compiler => "BRAYC",
            Self::Formatter => "BRAYFMT",
            Self::LanguageServer => "BRAY_LSP",
        }
    }

    const fn executable_name(self) -> &'static str {
        match self {
            Self::Compiler => "brayc",
            Self::Formatter => "brayfmt",
            Self::LanguageServer => "bray-lsp",
        }
    }
}

#[derive(Debug)]
pub(crate) struct ToolRequest {
    tool: Tool,
    arguments: Vec<OsString>,
    working_directory: PathBuf,
    input: Option<Vec<u8>>,
}

impl ToolRequest {
    pub(crate) fn new(tool: Tool, working_directory: impl Into<PathBuf>) -> Self {
        Self {
            tool,
            arguments: Vec::new(),
            working_directory: working_directory.into(),
            input: None,
        }
    }

    pub(crate) fn arg(&mut self, argument: impl Into<OsString>) -> &mut Self {
        self.arguments.push(argument.into());

        self
    }

    pub(crate) fn args(&mut self, arguments: impl IntoIterator<Item = impl Into<OsString>>) -> &mut Self {
        self.arguments.extend(arguments.into_iter().map(Into::into));

        self
    }

    pub(crate) fn input(&mut self, input: Vec<u8>) -> &mut Self {
        self.input = Some(input);

        self
    }

    #[cfg(test)]
    pub(crate) const fn tool(&self) -> Tool {
        self.tool
    }

    #[cfg(test)]
    pub(crate) fn arguments(&self) -> &[OsString] {
        &self.arguments
    }

    #[cfg(test)]
    pub(crate) fn working_directory(&self) -> &Path {
        &self.working_directory
    }

    #[cfg(test)]
    pub(crate) fn input_bytes(&self) -> Option<&[u8]> {
        self.input.as_deref()
    }
}

#[derive(Debug)]
pub(crate) struct ToolOutput {
    success: bool,
    exit_code: Option<i32>,
    subject: Option<bray_symbols::ProductIdentity>,
    stdout: String,
    stderr: String,
}

impl ToolOutput {
    #[cfg(test)]
    pub(crate) fn new(success: bool, stdout: String, stderr: String) -> Self {
        Self {
            success,
            exit_code: None,
            subject: None,
            stdout,
            stderr,
        }
    }

    pub(crate) fn from_process(success: bool, exit_code: Option<i32>, stdout: String, stderr: String) -> Self {
        Self { success, exit_code, subject: None, stdout, stderr }
    }

    pub(crate) fn with_subject(mut self, subject: bray_symbols::ProductIdentity) -> Self {
        self.subject = Some(subject);

        self
    }

    pub(crate) const fn success(&self) -> bool {
        self.success
    }

    pub(crate) fn into_parts(self) -> (bool, Option<i32>, Option<bray_symbols::ProductIdentity>, String, String) {
        (self.success, self.exit_code, self.subject, self.stdout, self.stderr)
    }
}

pub(crate) trait ToolExecutor: Sync {
    fn identity(&self, tool: Tool, _working_directory: &Path) -> Result<[u8; 32], ToolIdentityError> {
        let mut identity = StableDigestHasher::new();

        identity.write(tool.executable_name().as_bytes());

        Ok(identity.finalize())
    }

    fn capture(&self, request: ToolRequest) -> Result<ToolOutput, ToolExecutionError>;

    fn serve(
        &self,
        request: ToolRequest,
        input: Box<dyn Read + Send>,
        output: &mut dyn Write,
    ) -> Result<ToolOutput, ToolExecutionError>;
}

#[derive(Debug)]
pub(crate) enum ToolIdentityError {
    /// The running executable, whose directory holds the sibling tools, could not be located.
    CurrentExecutable(std::io::Error),
    /// A tool path could not be resolved or read.
    Path {
        path: PathBuf,
        error: std::io::Error,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ToolStream {
    StandardOutput,
    StandardError,
}

#[derive(Debug)]
pub(crate) enum ToolExecutionError {
    Platform {
        program: PathBuf,
        error: PlatformError,
    },
    StreamIo {
        stream: ToolStream,
        error: std::io::ErrorKind,
    },
    InvalidUtf8 {
        stream: ToolStream,
        /// Byte offset of the first byte that is not part of valid UTF-8.
        byte_offset: u64,
    },
    /// The running executable, whose directory holds the sibling tools, could not be located.
    CurrentExecutable(std::io::ErrorKind),
    /// Writing the language server's protocol output to the editor failed.
    ProtocolOutput(std::io::ErrorKind),
}

pub(crate) struct NativeToolExecutor;

/// Decodes one child-tool stream, which must be UTF-8.
pub(crate) fn tool_text(bytes: Vec<u8>, stream: ToolStream) -> Result<String, ToolExecutionError> {
    String::from_utf8(bytes).map_err(|error| ToolExecutionError::InvalidUtf8 {
        stream,
        byte_offset: error.utf8_error().valid_up_to() as u64,
    })
}

impl ToolExecutor for NativeToolExecutor {
    fn identity(&self, tool: Tool, working_directory: &Path) -> Result<[u8; 32], ToolIdentityError> {
        let path = resolved_tool_path(tool, working_directory)?;

        bray_emitter::path_digest(&path).map_err(|error| {
            let (path, error) = error.into_parts();

            ToolIdentityError::Path { path, error }
        })
    }

    fn capture(&self, mut request: ToolRequest) -> Result<ToolOutput, ToolExecutionError> {
        // Compiler arguments can exceed command-line limits, so they travel on standard input.
        if request.tool == Tool::Compiler {
            assert!(request.input.is_none(), "compiler requests own the compiler's standard input");

            request.input = Some(bray_tooling::encode_compiler_request(&request.arguments));
            request.arguments = vec![bray_tooling::COMPILER_REQUEST_ARGUMENT.into()];
        }

        let (command, program) = native_command(&request)?;

        let output = command
            .capture(request.input)
            .map_err(|error| ToolExecutionError::Platform { program, error })?;

        let (status, stdout, stderr) = output.into_parts();

        let stdout = tool_text(stdout, ToolStream::StandardOutput)?;

        let stderr = tool_text(stderr, ToolStream::StandardError)?;

        Ok(ToolOutput::from_process(status.success(), status.code(), stdout, stderr))
    }

    fn serve(
        &self,
        request: ToolRequest,
        input: Box<dyn Read + Send>,
        output: &mut dyn Write,
    ) -> Result<ToolOutput, ToolExecutionError> {
        let (mut command, program) = native_command(&request)?;

        command
            .stdin(NativeStdio::Piped)
            .stdout(NativeStdio::Piped)
            .stderr(NativeStdio::Piped);

        let mut child = command
            .spawn()
            .map_err(|error| ToolExecutionError::Platform { program: program.clone(), error })?;

        let Some(mut child_input) = child.take_stdin() else {
            cleanup_child(&mut child);

            panic!("spawned child must retain its configured StandardInput pipe: {program:?}");
        };

        let Some(mut child_output) = child.take_stdout() else {
            cleanup_child(&mut child);

            panic!("spawned child must retain its configured StandardOutput pipe: {program:?}");
        };

        let Some(mut child_error) = child.take_stderr() else {
            cleanup_child(&mut child);

            panic!("spawned child must retain its configured StandardError pipe: {program:?}");
        };

        // The editor can keep input open after the server exits, so the child owns this detached
        // pump and its eventual I/O result cannot delay server completion.
        let _input_thread = std::thread::spawn(move || {
            let mut input = input;

            std::io::copy(&mut input, &mut child_input)
        });

        let error_thread = std::thread::spawn(move || {
            let mut bytes = Vec::new();

            child_error.read_to_end(&mut bytes).map(|_| bytes)
        });

        if let Err(error) = forward_protocol_output(&mut child_output, output) {
            let _ = child.terminate();
            let _ = child.wait();

            let _ = error_thread.join().unwrap_or_else(|payload| std::panic::resume_unwind(payload));

            return Err(error);
        }

        let status = child.wait();

        if status.is_err() {
            cleanup_child(&mut child);
        }

        let stderr = error_thread.join().unwrap_or_else(|payload| std::panic::resume_unwind(payload));

        let status = status.map_err(|error| ToolExecutionError::Platform { program, error })?;

        let stderr = stderr.map_err(|error| ToolExecutionError::StreamIo {
            stream: ToolStream::StandardError,
            error: error.kind(),
        })?;

        let stderr = tool_text(stderr, ToolStream::StandardError)?;

        Ok(ToolOutput::from_process(status.success(), status.code(), String::new(), stderr))
    }
}

fn native_command(request: &ToolRequest) -> Result<(NativeProcessCommand, PathBuf), ToolExecutionError> {
    let program = resolved_tool_path(request.tool, &request.working_directory).map_err(|error| match error {
        ToolIdentityError::CurrentExecutable(error) => ToolExecutionError::CurrentExecutable(error.kind()),
        ToolIdentityError::Path { path, error } => ToolExecutionError::Platform {
            program: path,
            error: PlatformError::new(PlatformOperation::ProcessSpawn, PlatformErrorKind::Io(error.kind())),
        },
    })?;

    let mut command = NativeProcessCommand::new(&program)
        .map_err(|error| ToolExecutionError::Platform { program: program.clone(), error })?;

    command.current_dir(&request.working_directory);

    for argument in &request.arguments {
        command.arg(argument);
    }

    Ok((command, program))
}

/// Copies the server's output to `output` as it arrives. A protocol message does not end with a line break, so each
/// chunk is flushed at once. Otherwise a line-buffered output would hold back the message until the next one.
fn forward_protocol_output(input: &mut impl Read, output: &mut dyn Write) -> Result<(), ToolExecutionError> {
    let mut buffer = [0_u8; 8 * 1024];

    loop {
        let read = match input.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(ToolExecutionError::StreamIo {
                    stream: ToolStream::StandardOutput,
                    error: error.kind(),
                });
            }
        };

        output
            .write_all(&buffer[..read])
            .and_then(|()| output.flush())
            .map_err(|error| ToolExecutionError::ProtocolOutput(error.kind()))?;
    }
}

fn cleanup_child(child: &mut NativeChildProcess) {
    let _ = child.terminate();
    let _ = child.wait();
}

fn tool_path(tool: Tool) -> Result<OsString, ToolIdentityError> {
    if let Some(path) = std::env::var_os(tool.environment_variable()) {
        return Ok(path);
    }

    let executable = std::env::current_exe().map_err(ToolIdentityError::CurrentExecutable)?;

    let sibling = executable
        .parent()
        .map(|directory| directory.join(executable_file_name(tool.executable_name())));

    match sibling {
        Some(path) if path.is_file() => Ok(path.into_os_string()),
        _ => Ok(OsString::from(tool.executable_name())),
    }
}

fn resolved_tool_path(tool: Tool, working_directory: &Path) -> Result<PathBuf, ToolIdentityError> {
    let selected = PathBuf::from(tool_path(tool)?);
    let search = std::env::var_os("PATH").unwrap_or_default();

    resolved_tool_path_from_selection(selected, &search, working_directory)
}

fn resolved_tool_path_from_selection(
    selected: PathBuf,
    search: &std::ffi::OsStr,
    working_directory: &Path,
) -> Result<PathBuf, ToolIdentityError> {
    let executable = if cfg!(windows) && selected.extension().is_none() {
        selected.with_extension("exe")
    } else {
        selected.clone()
    };

    if executable.is_absolute() || selected.components().count() > 1 {
        let selected_path = if executable.is_absolute() {
            executable
        } else {
            working_directory.join(executable)
        };

        if !selected_path.is_file() {
            return Err(ToolIdentityError::Path {
                path: selected,
                error: std::io::ErrorKind::NotFound.into(),
            });
        }

        return std::fs::canonicalize(&selected_path)
            .map_err(|error| ToolIdentityError::Path { path: selected, error });
    }

    let file_name = executable;

    let current_directory = cfg!(windows).then(|| working_directory.join(&file_name));

    let candidates = current_directory
        .into_iter()
        .chain(std::env::split_paths(search).map(|directory| {
            let directory = if directory.is_absolute() {
                directory
            } else {
                working_directory.join(directory)
            };

            directory.join(&file_name)
        }));

    // Like execvp, a candidate that cannot be inspected does not stop the search. Its failure explains a tool that
    // no later candidate provides.
    let mut resolved = None;
    let mut first_failure = None;

    for candidate in candidates {
        match is_executable_file(&candidate) {
            Ok(true) => {
                resolved = Some(candidate);

                break;
            }
            Ok(false) => {}
            Err(failure) => {
                first_failure.get_or_insert(failure);
            }
        }
    }

    let Some(resolved) = resolved else {
        return Err(first_failure.unwrap_or_else(|| ToolIdentityError::Path {
            path: file_name,
            error: std::io::ErrorKind::NotFound.into(),
        }));
    };

    std::fs::canonicalize(&resolved).map_err(|error| ToolIdentityError::Path { path: resolved, error })
}

/// Returns whether `path` names an executable file, and reports a candidate that exists but cannot be inspected.
fn is_executable_file(path: &Path) -> Result<bool, ToolIdentityError> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(ToolIdentityError::Path { path: path.to_path_buf(), error }),
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        Ok(metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }

    #[cfg(not(unix))]
    {
        Ok(metadata.is_file())
    }
}

fn executable_file_name(name: &str) -> OsString {
    if cfg!(windows) {
        OsString::from(format!("{name}.exe"))
    } else {
        OsString::from(name)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use super::{ToolIdentityError, executable_file_name, forward_protocol_output, resolved_tool_path_from_selection};

    /// Delivers only the bytes it has been asked to flush, like a line-buffered standard output.
    struct BufferedOutput {
        pending: Vec<u8>,
        delivered: Rc<RefCell<Vec<u8>>>,
    }

    impl std::io::Write for BufferedOutput {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.pending.extend_from_slice(bytes);

            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.delivered.borrow_mut().append(&mut self.pending);

            Ok(())
        }
    }

    /// A server that sends one message and then waits. Its next read records what the editor has received by then.
    struct ServerOutput {
        message: Option<&'static [u8]>,
        delivered: Rc<RefCell<Vec<u8>>>,
        delivered_while_waiting: Option<Vec<u8>>,
    }

    impl std::io::Read for ServerOutput {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if let Some(message) = self.message.take() {
                buffer[..message.len()].copy_from_slice(message);

                return Ok(message.len());
            }

            self.delivered_while_waiting = Some(self.delivered.borrow().clone());

            Ok(0)
        }
    }

    #[test]
    fn protocol_messages_reach_the_editor_while_the_server_runs() {
        let message: &'static [u8] = b"Content-Length: 2\r\n\r\n{}";
        let delivered = Rc::new(RefCell::new(Vec::new()));

        let mut server = ServerOutput {
            message: Some(message),
            delivered: Rc::clone(&delivered),
            delivered_while_waiting: None,
        };

        let mut output = BufferedOutput { pending: Vec::new(), delivered };

        forward_protocol_output(&mut server, &mut output)
            .unwrap_or_else(|_| panic!("forwarding to an in-memory output must succeed"));

        assert_eq!(server.delivered_while_waiting.as_deref(), Some(message));
    }

    #[test]
    fn explicit_missing_tool_path_is_preserved_in_identity_failure() {
        let selected = PathBuf::from("missing").join("custom-brayc");

        let ToolIdentityError::Path { path, error } =
            resolved_tool_path_from_selection(selected.clone(), OsStr::new(""), Path::new("workspace"))
                .expect_err("missing explicit compiler path must fail")
        else {
            panic!("a missing explicit compiler path fails at its path");
        };

        assert_eq!(path, selected);
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn relative_tool_path_is_resolved_from_the_request_working_directory() {
        let workspace = bray_testing::temporary_directory();

        let selected = PathBuf::from("tools").join(executable_file_name("brayc"));
        let compiler = workspace.path().join(&selected);

        std::fs::create_dir_all(
            compiler
                .parent()
                .unwrap_or_else(|| panic!("compiler fixture should have a parent")),
        )
        .unwrap_or_else(|error| panic!("compiler fixture directory should exist: {error}"));

        std::fs::write(&compiler, b"compiler").unwrap_or_else(|error| panic!("compiler fixture should exist: {error}"));

        let resolved = resolved_tool_path_from_selection(selected, OsStr::new(""), workspace.path())
            .unwrap_or_else(|error| panic!("workspace-relative compiler should resolve: {error:?}"));

        let expected = std::fs::canonicalize(compiler)
            .unwrap_or_else(|error| panic!("compiler fixture should canonicalize: {error}"));

        assert_eq!(resolved, expected);
    }

    #[test]
    fn bare_tool_name_uses_the_host_search_order() {
        let workspace = bray_testing::temporary_directory();

        let search = bray_testing::temporary_directory();

        let file_name = executable_file_name("brayc");
        let workspace_compiler = workspace.path().join(&file_name);
        let search_compiler = search.path().join(&file_name);

        std::fs::write(&workspace_compiler, b"workspace compiler")
            .unwrap_or_else(|error| panic!("workspace compiler fixture should exist: {error}"));

        std::fs::write(&search_compiler, b"search compiler")
            .unwrap_or_else(|error| panic!("search compiler fixture should exist: {error}"));

        make_executable(&workspace_compiler);
        make_executable(&search_compiler);

        let resolved =
            resolved_tool_path_from_selection(PathBuf::from("brayc"), search.path().as_os_str(), workspace.path())
                .unwrap_or_else(|error| panic!("bare compiler name should resolve: {error:?}"));

        let selected = if cfg!(windows) {
            workspace_compiler
        } else {
            search_compiler
        };

        let expected = std::fs::canonicalize(selected)
            .unwrap_or_else(|error| panic!("compiler fixture should canonicalize: {error}"));

        assert_eq!(resolved, expected);
    }

    #[cfg(unix)]
    #[test]
    fn bare_tool_name_skips_nonexecutable_search_candidates() {
        let first = bray_testing::temporary_directory();

        let second = bray_testing::temporary_directory();

        let first_compiler = first.path().join("brayc");
        let second_compiler = second.path().join("brayc");

        std::fs::write(&first_compiler, b"nonexecutable compiler")
            .unwrap_or_else(|error| panic!("first compiler fixture should exist: {error}"));

        std::fs::write(&second_compiler, b"executable compiler")
            .unwrap_or_else(|error| panic!("second compiler fixture should exist: {error}"));

        make_executable(&second_compiler);

        let search = std::env::join_paths([first.path(), second.path()])
            .unwrap_or_else(|error| panic!("search path should join: {error}"));

        let resolved = resolved_tool_path_from_selection(PathBuf::from("brayc"), &search, Path::new("workspace"))
            .unwrap_or_else(|error| panic!("executable compiler should resolve: {error:?}"));

        let expected = std::fs::canonicalize(second_compiler)
            .unwrap_or_else(|error| panic!("compiler fixture should canonicalize: {error}"));

        assert_eq!(resolved, expected);
    }

    /// A regular file used as a search directory makes its candidate fail with NotADirectory on Unix. Windows reports
    /// such a candidate as absent, so these tests only run on Unix.
    #[cfg(unix)]
    #[test]
    fn bare_tool_name_searches_past_an_uninspectable_candidate() {
        let blocked = bray_testing::temporary_directory();
        let search_directory = bray_testing::temporary_directory();

        let not_a_directory = blocked.path().join("not-a-directory");
        let compiler = search_directory.path().join("brayc");

        std::fs::write(&not_a_directory, b"regular file")
            .unwrap_or_else(|error| panic!("blocking file fixture should exist: {error}"));

        std::fs::write(&compiler, b"executable compiler")
            .unwrap_or_else(|error| panic!("compiler fixture should exist: {error}"));

        make_executable(&compiler);

        let resolving = std::env::join_paths([not_a_directory.as_path(), search_directory.path()])
            .unwrap_or_else(|error| panic!("search path should join: {error}"));

        let resolved = resolved_tool_path_from_selection(PathBuf::from("brayc"), &resolving, Path::new("workspace"))
            .unwrap_or_else(|error| panic!("a later candidate should resolve: {error:?}"));

        let expected = std::fs::canonicalize(&compiler)
            .unwrap_or_else(|error| panic!("compiler fixture should canonicalize: {error}"));

        assert_eq!(resolved, expected);

        let failing = std::env::join_paths([not_a_directory.as_path()])
            .unwrap_or_else(|error| panic!("search path should join: {error}"));

        let ToolIdentityError::Path { path, error } =
            resolved_tool_path_from_selection(PathBuf::from("brayc"), &failing, Path::new("workspace"))
                .expect_err("no candidate provides the compiler")
        else {
            panic!("an uninspectable candidate fails at its path");
        };

        assert_eq!(path, not_a_directory.join("brayc"));
        assert_eq!(error.kind(), std::io::ErrorKind::NotADirectory);
    }

    fn make_executable(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let permissions = std::fs::Permissions::from_mode(0o755);

            std::fs::set_permissions(path, permissions)
                .unwrap_or_else(|error| panic!("compiler fixture should be executable: {error}"));
        }

        #[cfg(not(unix))]
        let _ = path;
    }
}
