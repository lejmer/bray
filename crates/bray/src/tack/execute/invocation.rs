use std::ffi::OsString;
use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;

use bray_diagnostics::{
    DiagnosticBag, DiagnosticIoErrorKind, DiagnosticProjectCommandFailure, DiagnosticProjectOperation,
};
use bray_messages::DiagnosticRenderer;
use bray_tooling::{OutputFormat, load_workspace_graph, write_diagnostic_groups, write_diagnostics};

use super::product::{run_build, run_check, run_inspect, run_one};
use super::standalone::{run_format, run_language_server};
use super::test_run::{run_tests, test_filters};
use crate::tack::compiler::ProjectCompiler;
use crate::tack::error::{operation_diagnostics, tool_execution_failure};
use crate::tack::init::initialize_project;
use crate::tack::install::install_git_repository;
use crate::tack::model::{TackCommand, TackInvocation};
use crate::tack::output::{failure, result_from_operation};
use crate::tack::profile::run_profile_command;
use crate::tack::progress::WorkflowProgress;
use crate::tack::result::TackRunResult;
use crate::tack::tool::{NativeToolExecutor, ToolExecutor, ToolStream, tool_text};
use crate::tack::toolchain::Toolchain;

/// Runs Bray Tack using independently installed toolchain executables.
pub fn run_tack(arguments: impl IntoIterator<Item = OsString>) -> ExitCode {
    let interactive = io::stderr().is_terminal();

    // The language server's protocol output goes straight to standard output, so the editor receives each message
    // while the server runs.
    let result = run_tack_result_with_input_and_output(
        arguments,
        &NativeToolExecutor,
        Box::new(io::stdin()),
        &mut io::stdout(),
        interactive,
    );

    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();

    if let Err(error) = stderr.write_all(result.stderr().as_bytes()) {
        write_tack_output_failure(
            DiagnosticProjectOperation::StandardError,
            error.kind(),
            result.renderer(),
            FailedTackStream::StandardError,
            &mut stdout,
            &mut stderr,
        );

        return ExitCode::FAILURE;
    }

    if let Err(error) = stdout.write_all(result.stdout().as_bytes()) {
        write_tack_output_failure(
            DiagnosticProjectOperation::StandardOutput,
            error.kind(),
            result.renderer(),
            FailedTackStream::StandardOutput,
            &mut stdout,
            &mut stderr,
        );

        return ExitCode::FAILURE;
    }

    if !result.diagnostics().is_empty()
        && let Err(error) = write_diagnostic_groups(
            result.diagnostic_groups(),
            result.renderer(),
            result.output_format(),
            &mut stdout,
            &mut stderr,
        )
    {
        let failed_stream = match result.output_format() {
            OutputFormat::Text => FailedTackStream::StandardError,
            OutputFormat::Json => FailedTackStream::StandardOutput,
        };

        write_tack_output_failure(
            DiagnosticProjectOperation::DiagnosticOutput,
            error.kind(),
            result.renderer(),
            failed_stream,
            &mut stdout,
            &mut stderr,
        );

        return ExitCode::FAILURE;
    }

    result.exit_code()
}

#[derive(Clone, Copy)]
enum FailedTackStream {
    StandardOutput,
    StandardError,
}

fn write_tack_output_failure(
    operation: DiagnosticProjectOperation,
    error: io::ErrorKind,
    renderer: DiagnosticRenderer,
    failed_stream: FailedTackStream,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) {
    let diagnostic = DiagnosticProjectCommandFailure::HostIo {
        operation,
        error: DiagnosticIoErrorKind::from(error),
    }
    .diagnostic();

    let diagnostics = DiagnosticBag::single(diagnostic);

    let _ = match failed_stream {
        FailedTackStream::StandardOutput => {
            write_diagnostics(&diagnostics, None, renderer, OutputFormat::Text, &mut io::sink(), stderr)
        }
        FailedTackStream::StandardError => {
            write_diagnostics(&diagnostics, None, renderer, OutputFormat::Text, &mut io::sink(), stdout)
        }
    };
}

/// Runs Bray Tack and returns its structured outcome.
pub fn run_tack_result(arguments: impl IntoIterator<Item = OsString>) -> TackRunResult {
    run_tack_result_with_input(arguments, &NativeToolExecutor, io::empty())
}

pub(in crate::tack) fn run_tack_result_with_input(
    arguments: impl IntoIterator<Item = OsString>,
    executor: &dyn ToolExecutor,
    stdin: impl Read + Send + 'static,
) -> TackRunResult {
    let mut protocol_output = Vec::new();

    let mut result =
        run_tack_result_with_input_and_output(arguments, executor, Box::new(stdin), &mut protocol_output, false);

    let protocol_output = match tool_text(protocol_output, ToolStream::StandardOutput) {
        Ok(output) => output,
        Err(error) => {
            return failure(
                operation_diagnostics(tool_execution_failure(DiagnosticProjectOperation::LanguageServerProcess, error)),
                result.output_format(),
            );
        }
    };

    result.prepend_stdout(protocol_output);

    result
}

fn run_tack_result_with_input_and_output(
    arguments: impl IntoIterator<Item = OsString>,
    executor: &dyn ToolExecutor,
    stdin: Box<dyn Read + Send>,
    protocol_output: &mut dyn Write,
    interactive: bool,
) -> TackRunResult {
    let invocation = match TackInvocation::try_from_arguments(arguments) {
        Ok(invocation) => invocation,
        Err(error) => {
            let exit_code = error.exit_code();
            let output_format = error.output_format();
            let renderer = error.renderer();

            let (diagnostics, stdout, stderr) = error.into_output();

            return TackRunResult::with_output(exit_code, diagnostics, output_format, stdout, stderr)
                .with_renderer(renderer);
        }
    };

    execute_invocation(invocation, executor, stdin, protocol_output, interactive)
}

fn execute_invocation(
    invocation: TackInvocation,
    executor: &dyn ToolExecutor,
    stdin: Box<dyn Read + Send>,
    protocol_output: &mut dyn Write,
    interactive: bool,
) -> TackRunResult {
    let output_format = invocation.output_format();

    let renderer = invocation.renderer();

    let progress = WorkflowProgress::new(interactive && output_format == OutputFormat::Text, invocation.verbose());

    let mut result = execute_invocation_with_progress(invocation, executor, stdin, protocol_output, &progress);

    if let Err(report_failure) = progress.write_to_result(&mut result) {
        result = failure(operation_diagnostics(report_failure), output_format);
    }

    result.with_renderer(renderer)
}

fn execute_invocation_with_progress(
    invocation: TackInvocation,
    executor: &dyn ToolExecutor,
    mut stdin: Box<dyn Read + Send>,
    protocol_output: &mut dyn Write,
    progress: &WorkflowProgress,
) -> TackRunResult {
    // The parts below do not include the message languages, which child tools need after the invocation is taken apart.
    let messages = invocation.messages().clone();

    let (workspace_root, toolchain_root, source_authority, worker_count, output_format, profile, command) =
        invocation.into_parts();

    let workspace_root = match std::path::absolute(&workspace_root) {
        Ok(workspace_root) => workspace_root,
        Err(error) => {
            return failure(
                operation_diagnostics(DiagnosticProjectCommandFailure::Io {
                    operation: DiagnosticProjectOperation::WorkspacePath,
                    path: workspace_root,
                    error: DiagnosticIoErrorKind::from(error.kind()),
                }),
                output_format,
            );
        }
    };

    match command {
        TackCommand::Storage { options, action } => {
            let graph = match load_workspace_graph(&workspace_root, source_authority) {
                Ok(graph) => graph,
                Err(diagnostics) => return failure(diagnostics, output_format),
            };

            return crate::tack::storage::run_storage_command(&workspace_root, &graph, options, action, output_format);
        }
        TackCommand::Init { directory, package } => {
            let directory = directory.unwrap_or(workspace_root);

            let directory = match std::path::absolute(&directory) {
                Ok(directory) => directory,
                Err(error) => {
                    return failure(
                        operation_diagnostics(DiagnosticProjectCommandFailure::Io {
                            operation: DiagnosticProjectOperation::WorkspacePath,
                            path: directory,
                            error: DiagnosticIoErrorKind::from(error.kind()),
                        }),
                        output_format,
                    );
                }
            };

            return result_from_operation(initialize_project(&directory, package.as_ref()), output_format);
        }
        TackCommand::VendorInstall { name, repository } => {
            return result_from_operation(install_git_repository(&workspace_root, &name, &repository), output_format);
        }
        TackCommand::Format { check, configuration, files } => {
            return run_format(
                &workspace_root,
                worker_count,
                &messages,
                check,
                configuration,
                files,
                output_format,
                executor,
                stdin.as_mut(),
            );
        }
        TackCommand::ProfileShow { report } => {
            return run_profile_command(report, None, output_format);
        }
        TackCommand::ProfileCompare { before, after } => {
            return run_profile_command(before, Some(after), output_format);
        }
        _ => {}
    }

    let toolchain = match Toolchain::select(toolchain_root) {
        Ok(toolchain) => toolchain,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let graph = match load_workspace_graph(&workspace_root, source_authority) {
        Ok(graph) => graph,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    if let TackCommand::LanguageServer { target } = command {
        return run_language_server(
            workspace_root,
            &graph,
            &toolchain.standard_library_root(),
            worker_count,
            &messages,
            target.as_ref(),
            output_format,
            executor,
            stdin,
            protocol_output,
        );
    }

    let compiler = ProjectCompiler::new(
        &workspace_root,
        &graph,
        &toolchain,
        worker_count,
        output_format,
        profile.as_ref(),
        executor,
    )
    .with_messages(messages);

    match command {
        TackCommand::Check(selection) => run_check(compiler, &selection),
        TackCommand::Build { selection, configuration, linker_map, inspections } => run_build(
            compiler.with_linker_map(linker_map).with_inspections(inspections),
            &selection,
            configuration,
            progress,
        ),
        TackCommand::Run { selection, configuration, arguments } => {
            run_one(compiler, &selection, configuration, arguments, progress)
        }
        TackCommand::Test {
            selection,
            configuration,
            no_build,
            batch_request,
            native_link_inputs,
            filters,
            maximum_concurrency,
            timeout_milliseconds,
            capture,
            show_output,
        } => {
            let filters = match test_filters(&filters) {
                Ok(filters) => filters,
                Err(diagnostics) => return failure(diagnostics, output_format),
            };

            let options = crate::tack::model::TackTestOptions::new(
                filters,
                maximum_concurrency,
                timeout_milliseconds,
                capture,
                show_output,
            );

            run_tests(
                compiler.with_native_link_inputs(native_link_inputs),
                &selection,
                configuration,
                no_build,
                batch_request.as_deref(),
                options,
                progress,
            )
        }
        TackCommand::Inspect { selection, inspection, source_id, position, source } => {
            run_inspect(compiler, &selection, inspection, source_id, position, source)
        }
        TackCommand::LanguageServer { .. }
        | TackCommand::Storage { .. }
        | TackCommand::Init { .. }
        | TackCommand::Format { .. }
        | TackCommand::ProfileShow { .. }
        | TackCommand::ProfileCompare { .. }
        | TackCommand::VendorInstall { .. } => {
            panic!(
                "validated project Invariant contract failed: {:?}",
                DiagnosticProjectOperation::CommandRouting
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::ffi::{OsStr, OsString};
    use std::io::{Cursor, Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind};
    use bray_testing::assert_goal_state_diagnostic_kind;

    use super::run_tack_result_with_input;
    use crate::tack::tool::{Tool, ToolExecutionError, ToolExecutor, ToolOutput, ToolRequest, ToolStream, tool_text};
    use crate::test_support::ProjectWorkspace;

    #[derive(Debug)]
    struct RecordedRequest {
        tool: Tool,
        arguments: Vec<OsString>,
        working_directory: PathBuf,
        input: Option<Vec<u8>>,
    }

    impl RecordedRequest {
        fn from_request(request: &ToolRequest) -> Self {
            Self {
                tool: request.tool(),
                arguments: request.arguments().to_vec(),
                working_directory: request.working_directory().to_path_buf(),
                input: request.input_bytes().map(<[u8]>::to_vec),
            }
        }
    }

    fn take_requests(requests: &Mutex<Vec<RecordedRequest>>) -> Vec<RecordedRequest> {
        let mut requests = requests.lock().unwrap_or_else(|error| error.into_inner());

        std::mem::take(&mut *requests)
    }

    fn record_request(requests: &Mutex<Vec<RecordedRequest>>, request: &ToolRequest) {
        requests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(RecordedRequest::from_request(request));
    }

    #[derive(Default)]
    struct RecordingExecutor {
        requests: Mutex<Vec<RecordedRequest>>,
    }

    struct InvalidProtocolExecutor;

    struct MutatingDependencyExecutor {
        requests: Mutex<Vec<RecordedRequest>>,
        source: PathBuf,
        mutated: AtomicBool,
    }

    impl ToolExecutor for InvalidProtocolExecutor {
        fn capture(&self, _request: ToolRequest) -> Result<ToolOutput, ToolExecutionError> {
            Err(ToolExecutionError::InvalidUtf8 { stream: ToolStream::StandardOutput, byte_offset: 0 })
        }

        fn serve(
            &self,
            _request: ToolRequest,
            _input: Box<dyn Read + Send>,
            output: &mut dyn Write,
        ) -> Result<ToolOutput, ToolExecutionError> {
            output.write_all(&[0xff]).map_err(|error| ToolExecutionError::StreamIo {
                stream: ToolStream::StandardOutput,
                error: error.kind(),
            })?;

            Ok(ToolOutput::new(true, String::new(), String::new()))
        }
    }

    impl RecordingExecutor {
        fn requests(&self) -> Vec<RecordedRequest> {
            take_requests(&self.requests)
        }

        fn record(&self, request: &ToolRequest) {
            record_request(&self.requests, request);
        }

        fn publish_compiler_outputs(&self, request: &ToolRequest) -> Result<(), ()> {
            if request.tool() != Tool::Compiler || !has_argument_pair(request.arguments(), "--artifact", "executable") {
                return Ok(());
            }

            let output_root = argument_value(request.arguments(), "--output").ok_or(())?;

            let output_directory = argument_value(request.arguments(), "--managed-output-directory").ok_or(())?;

            let product = argument_value(request.arguments(), "--product").ok_or(())?;
            let output = Path::new(output_root).join(output_directory);

            std::fs::create_dir_all(&output).map_err(|_| ())?;
            std::fs::write(output.join(product), b"test executable").map_err(|_| ())?;

            Ok(())
        }
    }

    impl MutatingDependencyExecutor {
        fn new(source: PathBuf) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                source,
                mutated: AtomicBool::new(false),
            }
        }

        fn requests(&self) -> Vec<RecordedRequest> {
            take_requests(&self.requests)
        }

        fn record(&self, request: &ToolRequest) {
            record_request(&self.requests, request);
        }
    }

    impl ToolExecutor for RecordingExecutor {
        fn capture(&self, request: ToolRequest) -> Result<ToolOutput, ToolExecutionError> {
            self.publish_compiler_outputs(&request)
                .unwrap_or_else(|()| panic!("test compiler outputs must be publishable"));

            self.record(&request);

            let json = request.arguments().windows(2).any(|pair| pair == ["--format", "json"]);

            Ok(ToolOutput::new(
                true,
                if json {
                    "{\"has_errors\":false,\"diagnostics\":[]}\n".to_owned()
                } else {
                    String::new()
                },
                String::new(),
            ))
        }

        fn serve(
            &self,
            request: ToolRequest,
            mut input: Box<dyn Read + Send>,
            output: &mut dyn Write,
        ) -> Result<ToolOutput, ToolExecutionError> {
            self.record(&request);

            std::io::copy(&mut input, output).map_err(|error| ToolExecutionError::StreamIo {
                stream: ToolStream::StandardOutput,
                error: error.kind(),
            })?;

            Ok(ToolOutput::new(true, String::new(), String::new()))
        }
    }

    impl ToolExecutor for MutatingDependencyExecutor {
        fn capture(&self, request: ToolRequest) -> Result<ToolOutput, ToolExecutionError> {
            let is_test_product =
                request.tool() == Tool::Compiler && has_argument_pair(request.arguments(), "--artifact", "executable");

            self.record(&request);

            if is_test_product && !self.mutated.swap(true, Ordering::SeqCst) {
                std::fs::write(&self.source, b"module math;\n\nfunc changed() {}\n").map_err(|error| {
                    ToolExecutionError::StreamIo {
                        stream: ToolStream::StandardOutput,
                        error: error.kind(),
                    }
                })?;
            }

            Ok(ToolOutput::new(!is_test_product, String::new(), String::new()))
        }

        fn serve(
            &self,
            _: ToolRequest,
            _: Box<dyn Read + Send>,
            _: &mut dyn Write,
        ) -> Result<ToolOutput, ToolExecutionError> {
            panic!("mutating dependency executor does not serve streaming tools")
        }
    }

    struct DriverExecutor;

    impl ToolExecutor for DriverExecutor {
        fn capture(&self, request: ToolRequest) -> Result<ToolOutput, ToolExecutionError> {
            assert_eq!(
                request.tool(),
                Tool::Compiler,
                "driver test executor only accepts compiler requests"
            );

            let result = bray_driver::run_result(
                std::iter::once(OsString::from("brayc")).chain(request.arguments().iter().cloned()),
            );

            let mut stdout = Vec::new();
            let mut stderr = Vec::new();

            bray_tooling::write_diagnostics(
                result.diagnostics(),
                None,
                result.renderer(),
                result.output_format(),
                &mut stdout,
                &mut stderr,
            )
            .map_err(|error| ToolExecutionError::StreamIo {
                stream: ToolStream::StandardOutput,
                error: error.kind(),
            })?;

            Ok(ToolOutput::new(
                result.exit_code() == ExitCode::SUCCESS,
                tool_text(stdout, ToolStream::StandardOutput)?,
                tool_text(stderr, ToolStream::StandardError)?,
            ))
        }

        fn serve(
            &self,
            _: ToolRequest,
            _: Box<dyn Read + Send>,
            _: &mut dyn Write,
        ) -> Result<ToolOutput, ToolExecutionError> {
            panic!("driver test executor does not serve streaming tools")
        }
    }

    fn argument_value<'arguments>(arguments: &'arguments [OsString], name: &str) -> Option<&'arguments OsStr> {
        arguments
            .windows(2)
            .find(|pair| pair[0] == name)
            .map(|pair| pair[1].as_os_str())
    }

    #[test]
    fn initialized_project_routes_check_to_its_package() {
        let parent = bray_testing::temporary_directory();
        let workspace = parent.path().join("sample-project");
        let executor = RecordingExecutor::default();

        let initialization = run_tack_result_with_input(
            [
                "bray".into(),
                "init".into(),
                workspace.as_os_str().to_os_string(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(initialization.exit_code(), ExitCode::SUCCESS);
        assert!(executor.requests().is_empty());

        let check = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.as_os_str().to_os_string(),
                "check".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(check.exit_code(), ExitCode::SUCCESS, "{check:#?}");

        let requests = executor.requests();

        let [request] = requests.as_slice() else {
            panic!("check should invoke exactly one compiler: {requests:#?}");
        };

        assert!(has_argument_pair(&request.arguments, "--package", "sample-project"));

        let _ = std::fs::remove_dir_all(parent);
    }

    #[test]
    fn no_build_test_rejects_missing_retained_state_without_invoking_the_compiler() {
        let workspace = ProjectWorkspace::basic();
        let executor = RecordingExecutor::default();

        std::fs::create_dir(workspace.path().join("build"))
            .expect("fixture has a build directory without a retained product");

        workspace.write(
            "app/bray-package.json",
            r#"{
                "format": 1,
                "identity": "example.application",
                "version": {"workspace": true},
                "features": [],
                "source_roots": [{"name": "main", "path": "src"}],
                "products": [{
                    "name": "tests",
                    "kind": "test",
                    "source_roots": ["main"],
                    "targets": ["native"],
                    "dependencies": [],
                    "outputs": ["executable"]
                }]
            }"#,
        );

        let result = run_tack_result_with_input(
            [
                OsString::from("bray"),
                OsString::from("--workspace"),
                workspace.path().as_os_str().to_os_string(),
                OsString::from("test"),
                OsString::from("--no-build"),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        let diagnostic = result
            .diagnostics()
            .by_kind(DiagnosticKind::RetainedBuildStateUnavailable)
            .next()
            .unwrap_or_else(|| {
                panic!(
                    "the request must diagnose the missing retained build: {:?}",
                    result.diagnostics()
                )
            });

        assert!(
            diagnostic
                .notes()
                .iter()
                .any(|note| note.kind() == DiagnosticNoteKind::RebuildRetainedProduct)
        );

        assert!(executor.requests().is_empty());
    }

    #[test]
    fn storage_and_clean_use_managed_state_without_invoking_a_toolchain() {
        let workspace = ProjectWorkspace::basic();
        let executor = RecordingExecutor::default();
        let root = workspace.path().join("build");

        let target = bray_target::TargetIdentity::try_new("x86_64-unknown-linux-gnu")
            .expect("fixture target identity must be valid");

        let cache = bray_emitter::ManagedCache::thin_lto(&root, &target, "test-llvm", &|| false)
            .expect("fixture `bray_emitter::ManagedCache::thin_lto` call must succeed");

        let file = cache.directory().join("content");

        std::fs::write(&file, b"optional cache").expect("fixture contents must be written");
        drop(cache);

        for (command, dry_run, remains) in [
            ("storage", false, true),
            ("clean", true, true),
            ("clean", false, false),
        ] {
            let mut arguments = vec![
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_owned(),
                "--format".into(),
                "json".into(),
                "--toolchain-root".into(),
                workspace.path().join("absent-toolchain").into_os_string(),
                command.into(),
                "--kind".into(),
                "caches".into(),
                "--target".into(),
                "native".into(),
                "--toolchain-revision".into(),
                "test-llvm".into(),
            ];

            if dry_run {
                arguments.push("--dry-run".into());
            }

            let result = run_tack_result_with_input(arguments, &executor, Cursor::new(Vec::new()));

            assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");

            let report: serde_json::Value = serde_json::from_str(result.stdout()).expect("fixture data must parse");

            assert_eq!(report["kind"], "storage_report");
            assert_eq!(report["clean"], command == "clean");
            assert_eq!(report["dry_run"], dry_run);

            let row = &report["entries"][0];

            assert_eq!(row["bytes"], 14);
            assert_eq!(row["shared_bytes"], 0);
            assert_eq!(row["target"], target.as_str());
            assert_eq!(row["removed"], !remains);
            assert_eq!(file.exists(), remains);
        }

        assert!(executor.requests().is_empty());
    }

    #[test]
    fn a_product_is_built_apart_for_every_cpu_that_its_targets_name() {
        let workspace = ProjectWorkspace::with_two_cpus();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "build".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");

        let requests = executor.requests();

        let builds = requests
            .iter()
            .map(|request| {
                (
                    argument_value(&request.arguments, "--cpu"),
                    argument_value(&request.arguments, "--managed-output-directory"),
                )
            })
            .collect::<BTreeSet<_>>();

        let expected = [
            ("x86-64", "native/debug/example.application"),
            ("x86-64-v3", "modern/debug/example.application"),
        ]
        .map(|(cpu, directory)| (Some(OsStr::new(cpu)), Some(OsStr::new(directory))));

        assert_eq!(builds, expected.into());
    }

    #[test]
    fn a_test_run_takes_one_target_of_each_test_product() {
        let workspace = ProjectWorkspace::with_two_cpus();
        let executor = RecordingExecutor::default();

        workspace.replace("app/bray-package.json", r#""kind": "executable""#, r#""kind": "test""#);

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "test".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::FAILURE);
        assert!(executor.requests().is_empty());

        let rendered = super::DiagnosticRenderer::english().render_bag(result.diagnostics());

        assert!(
            format!("{rendered:?}").contains("Select one of them with `--target`"),
            "{rendered:#?}"
        );
    }

    #[test]
    fn check_invokes_the_compiler_for_the_selected_project_product() {
        let workspace = ProjectWorkspace::basic();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "check".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");

        let requests = executor.requests();

        let [request] = requests.as_slice() else {
            panic!("check should invoke exactly one compiler: {requests:#?}");
        };

        assert_eq!(request.tool, Tool::Compiler);
        assert_eq!(request.working_directory, workspace.path());

        assert!(has_argument_pair(&request.arguments, "--package", "example.application"));

        assert!(has_argument_pair(&request.arguments, "--package-version", "0.1.0"));

        assert!(has_argument_pair(&request.arguments, "--product", "application"));

        assert!(request.arguments.iter().any(|argument| argument == "check"));

        assert!(
            request
                .arguments
                .iter()
                .map(PathBuf::from)
                .any(|argument| argument.ends_with("src/main.bray"))
        );
    }

    #[test]
    fn check_forwards_profiling_and_assigns_a_distinct_machine_report() {
        let workspace = ProjectWorkspace::basic();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "--profile=trace".into(),
                "--profile-output".into(),
                "profiles".into(),
                "check".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");

        let requests = executor.requests();

        let [request] = requests.as_slice() else {
            panic!("check should invoke exactly one compiler: {requests:#?}");
        };

        assert!(has_argument_pair(&request.arguments, "--profile", "trace"));

        let profile_output = request
            .arguments
            .windows(2)
            .find(|pair| pair[0] == "--profile-output")
            .map(|pair| PathBuf::from(&pair[1]))
            .unwrap_or_else(|| panic!("compiler request must retain a profile output"));

        assert_eq!(profile_output.parent(), Some(workspace.path().join("profiles").as_path()));

        assert!(
            profile_output
                .file_name()
                .is_some_and(|name| name.to_string_lossy().contains("application"))
        );
    }

    #[test]
    fn dependency_interfaces_are_produced_before_the_importing_product() {
        let workspace = ProjectWorkspace::with_vendor();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "check".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS);

        let requests = executor.requests();

        let [dependency, product] = requests.as_slice() else {
            panic!("dependency and root compiler requests should be recorded: {requests:#?}");
        };

        assert!(dependency.arguments.iter().any(|argument| argument == "--emit-interface"));

        assert!(has_argument_pair(
            &product.arguments,
            "--dependency-product",
            "example.math/math"
        ));

        assert!(product.arguments.iter().any(|argument| argument == "--dependency-interface"));
    }

    #[test]
    fn test_products_recheck_shared_dependencies_when_source_evidence_changes() {
        let workspace = ProjectWorkspace::with_vendor();
        let dependency_source = workspace.path().join("vendor/math/src/math.bray");
        let executor = MutatingDependencyExecutor::new(dependency_source);

        workspace.write(
            "app/bray-package.json",
            r#"{
                "format": 1,
                "identity": "example.application",
                "version": {"workspace": true},
                "features": [],
                "source_roots": [{"name": "tests", "path": "src"}],
                "products": [
                    {
                        "name": "first-tests",
                        "kind": "test",
                        "source_roots": ["tests"],
                        "targets": ["native"],
                        "dependencies": [{"package": "example.math", "product": "math"}],
                        "outputs": ["executable"]
                    },
                    {
                        "name": "second-tests",
                        "kind": "test",
                        "source_roots": ["tests"],
                        "targets": ["native"],
                        "dependencies": [{"package": "example.math", "product": "math"}],
                        "outputs": ["executable"]
                    }
                ]
            }"#,
        );

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "test".into(),
                "--target".into(),
                "native".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        let requests = executor.requests();

        let dependencies: Vec<_> = requests
            .iter()
            .filter(|request| has_argument_pair(&request.arguments, "--product", "math"))
            .collect();

        let [first, second] = dependencies.as_slice() else {
            panic!("shared dependency should be checked against both snapshots: {requests:#?}");
        };

        let first_digest = argument_value(&first.arguments, "--expected-source-digest")
            .unwrap_or_else(|| panic!("first dependency check should carry source evidence"));

        let second_digest = argument_value(&second.arguments, "--expected-source-digest")
            .unwrap_or_else(|| panic!("second dependency check should carry source evidence"));

        assert_ne!(first_digest, second_digest);
    }

    #[test]
    fn standard_library_source_check_materializes_its_tested_library() {
        let workspace = ProjectWorkspace::standard_library();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "--standard-library-source".into(),
                "check".into(),
                "--package".into(),
                "std".into(),
                "--product".into(),
                "api".into(),
                "--target".into(),
                "native".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");

        let requests = executor.requests();

        let [library, api] = requests.as_slice() else {
            panic!("standard library source check must compile its library before API: {requests:#?}");
        };

        assert!(has_argument_pair(&library.arguments, "--product", "library"));

        assert!(library.arguments.iter().any(|argument| argument == "--emit-interface"));

        assert!(library.arguments.iter().any(|argument| argument == "--standard-library-source"));

        assert!(has_argument_pair(
            &library.arguments,
            "--platform-service",
            "platform.context.identity=std.platform.context_identity"
        ));

        assert!(has_argument_pair(&api.arguments, "--product", "api"));

        assert!(has_argument_pair(&api.arguments, "--dependency-product", "std/library"));

        assert!(api.arguments.iter().any(|argument| argument == "--dependency-interface"));

        assert!(api.arguments.iter().any(|argument| argument == "--standard-library-source"));

        assert!(!api.arguments.iter().any(|argument| argument == "--standard-library-root"));
    }

    #[test]
    fn standard_library_source_build_discovers_native_packages() {
        let workspace = ProjectWorkspace::standard_library();
        let toolchain_directory = bray_testing::temporary_directory();
        let toolchain = toolchain_directory.path().join("toolchain");
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "--toolchain-root".into(),
                toolchain.as_os_str().to_os_string(),
                "--standard-library-source".into(),
                "build".into(),
                "--package".into(),
                "std".into(),
                "--product".into(),
                "api".into(),
                "--target".into(),
                "native".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");

        let requests = executor.requests();

        let [library, api] = requests.as_slice() else {
            panic!("standard library source build must compile its library before API: {requests:#?}");
        };

        assert!(!library.arguments.iter().any(|argument| argument == "--standard-library-root"));

        let standard_library = std::path::absolute(&toolchain)
            .unwrap_or_else(|error| panic!("test toolchain path should resolve: {error:?}"))
            .join("lib")
            .join("bray")
            .join("standard-library");

        assert!(
            api.arguments
                .windows(2)
                .any(|pair| { pair[0] == "--standard-library-root" && pair[1] == standard_library.as_os_str() }),
            "native API request must discover packages at {standard_library:?}: {:#?}",
            api.arguments
        );

        assert!(has_argument_pair(&api.arguments, "--dependency-product", "std/library"));

        assert!(api.arguments.iter().any(|argument| argument == "--standard-library-source"));
    }

    #[test]
    fn build_forwards_the_manifest_artifact_set_to_the_compiler() {
        for (kind, artifact) in [
            ("executable", "executable"),
            ("library", "shared-library"),
            ("library", "static-library"),
        ] {
            let workspace = ProjectWorkspace::basic();
            let manifest_path = workspace.path().join("app/bray-package.json");

            let mut manifest: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&manifest_path).expect("fixture contents must be readable"))
                    .expect("fixture data must deserialize");

            manifest["products"][0]["kind"] = kind.into();
            manifest["products"][0]["outputs"] = serde_json::json!([artifact.replace('-', "_")]);

            workspace.write(
                "app/bray-package.json",
                &serde_json::to_string(&manifest).expect("fixture data must serialize"),
            );

            let toolchain_directory = bray_testing::temporary_directory();
            let toolchain = toolchain_directory.path().join("toolchain");
            let executor = RecordingExecutor::default();

            let result = run_tack_result_with_input(
                [
                    "bray".into(),
                    "--workspace".into(),
                    workspace.path().as_os_str().to_os_string(),
                    "--toolchain-root".into(),
                    toolchain.as_os_str().to_os_string(),
                    "build".into(),
                ],
                &executor,
                Cursor::new(Vec::new()),
            );

            assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{artifact}: {}", result.stderr());

            assert!(result.stderr().contains("Building example.application/application [debug]"));

            assert!(result.stderr().contains("✓ Compiled example.application"));
            assert!(result.stderr().contains("✓ Finished application"));

            let requests = executor.requests();

            let [request] = requests.as_slice() else {
                panic!("build should invoke exactly one compiler: {requests:#?}");
            };

            assert!(has_argument_pair(&request.arguments, "--artifact", artifact));

            let standard_library = std::path::absolute(&toolchain)
                .unwrap_or_else(|error| panic!("test toolchain path should resolve: {error:?}"))
                .join("lib")
                .join("bray")
                .join("standard-library");

            assert!(
                request
                    .arguments
                    .windows(2)
                    .any(|pair| { pair[0] == "--standard-library-root" && pair[1] == standard_library.as_os_str() }),
                "compiler request should contain standard-library root {standard_library:?}: {:#?}",
                request.arguments
            );

            let output_root = request
                .arguments
                .windows(2)
                .find(|pair| pair[0] == "--output")
                .map(|pair| PathBuf::from(&pair[1]))
                .unwrap_or_else(|| panic!("debug build must select an output directory"));

            assert!(output_root.ends_with("build"));

            assert!(has_argument_pair(
                &request.arguments,
                "--managed-output-directory",
                "native/debug/example.application"
            ));

            let runtime = std::path::absolute(&toolchain)
                .unwrap_or_else(|error| panic!("test toolchain path should resolve: {error:?}"))
                .join("lib")
                .join("bray")
                .join("runtime")
                .join("x86_64-unknown-linux-gnu")
                .join("bray-runtime.brayrt");

            assert_eq!(
                request
                    .arguments
                    .windows(2)
                    .any(|pair| { pair[0] == "--runtime-artifact" && pair[1] == runtime.as_os_str() }),
                artifact != "static-library",
                "compiler request should contain runtime metadata {runtime:?}: {:#?}",
                request.arguments
            );
        }
    }

    #[test]
    fn installed_toolchain_without_runtime_reports_exact_path_for_native_commands() {
        let workspace = ProjectWorkspace::basic();

        workspace.write(
            "app/bray-package.json",
            r#"{
                "format": 1,
                "identity": "example.application",
                "version": {"workspace": true},
                "features": [],
                "source_roots": [{"name": "main", "path": "src"}],
                "products": [
                    {
                        "name": "application",
                        "kind": "executable",
                        "source_roots": ["main"],
                        "targets": ["native"],
                        "dependencies": [],
                        "outputs": ["executable"]
                    },
                    {
                        "name": "tests",
                        "kind": "test",
                        "source_roots": ["main"],
                        "targets": ["native"],
                        "dependencies": [],
                        "outputs": ["executable"]
                    }
                ]
            }"#,
        );

        let toolchain_directory = bray_testing::temporary_directory();
        let toolchain = toolchain_directory.path().join("toolchain");
        let standard_library = toolchain.join("lib/bray/standard-library");

        std::fs::create_dir_all(&standard_library)
            .unwrap_or_else(|error| panic!("synthetic standard library directory must be created: {error}"));

        let runtime = std::path::absolute(&toolchain)
            .unwrap_or_else(|error| panic!("test toolchain path must resolve: {error}"))
            .join("lib")
            .join("bray")
            .join("runtime")
            .join("x86_64-unknown-linux-gnu")
            .join("bray-runtime.brayrt");

        for command in ["build", "run", "test"] {
            let result = run_tack_result_with_input(
                [
                    OsString::from("bray"),
                    OsString::from("--workspace"),
                    workspace.path().as_os_str().to_os_string(),
                    OsString::from("--toolchain-root"),
                    toolchain.as_os_str().to_os_string(),
                    OsString::from(command),
                ],
                &DriverExecutor,
                Cursor::new(Vec::new()),
            );

            assert_eq!(result.exit_code(), ExitCode::FAILURE, "{command}");

            assert!(result.stderr().contains("E1116"), "{command}: {}", result.stderr());

            assert!(
                result.stderr().contains(&runtime.display().to_string()),
                "{command}: {}",
                result.stderr()
            );

            assert!(!result.stderr().contains("E1106"), "{command}");
        }
    }

    #[test]
    fn release_build_selects_release_compiler_policy_and_output_directory() {
        let workspace = ProjectWorkspace::basic();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "build".into(),
                "--release".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS);

        let requests = executor.requests();

        let [request] = requests.as_slice() else {
            panic!("build should invoke exactly one compiler: {requests:#?}");
        };

        assert!(request.arguments.iter().any(|argument| argument == "--release"));

        let output_root = request
            .arguments
            .windows(2)
            .find(|pair| pair[0] == "--output")
            .map(|pair| PathBuf::from(&pair[1]))
            .unwrap_or_else(|| panic!("release build must select an output directory"));

        assert!(output_root.ends_with("build"));

        assert!(has_argument_pair(
            &request.arguments,
            "--managed-output-directory",
            "native/release/example.application"
        ));
    }

    #[test]
    fn linker_maps_are_opt_in_and_follow_linked_product_output_directories() {
        for (artifact, enabled, release, expected) in [
            ("executable", false, false, false),
            ("executable", true, false, true),
            ("shared_library", true, true, true),
            ("relocatable_object", true, false, false),
        ] {
            let workspace = ProjectWorkspace::basic();

            workspace.set_product_outputs(&[artifact]);

            let executor = RecordingExecutor::default();

            let mut arguments = vec![
                OsString::from("bray"),
                OsString::from("--workspace"),
                workspace.path().as_os_str().to_os_string(),
                OsString::from("build"),
            ];

            if enabled {
                arguments.push("--linker-map".into());
            }

            if release {
                arguments.push("--release".into());
            }

            let result = run_tack_result_with_input(arguments, &executor, Cursor::new(Vec::new()));

            assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{artifact}: {}", result.stderr());

            let requests = executor.requests();

            let [request] = requests.as_slice() else {
                panic!("build should invoke exactly one compiler: {requests:#?}");
            };

            let map = request
                .arguments
                .windows(2)
                .find(|pair| pair[0] == "--linker-map-output")
                .map(|pair| PathBuf::from(&pair[1]));

            assert_eq!(map.is_some(), expected, "{artifact}/{enabled}/{release}");

            if let Some(map) = map {
                let configuration = if release {
                    "release"
                } else {
                    "debug"
                };

                assert_eq!(
                    map,
                    workspace
                        .path()
                        .join("build")
                        .join("native")
                        .join(configuration)
                        .join("example.application/application.map")
                );
            }
        }
    }

    #[test]
    fn build_forwards_requested_inspections_to_the_product_compiler() {
        let workspace = ProjectWorkspace::basic();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "build".into(),
                "--release".into(),
                "--inspect".into(),
                "unoptimized-backend-ir".into(),
                "--inspect".into(),
                "backend-ir".into(),
                "--inspect".into(),
                "unoptimized-backend-ir".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{}", result.stderr());

        let requests = executor.requests();

        let [request] = requests.as_slice() else {
            panic!("build should invoke exactly one compiler: {requests:#?}");
        };

        let inspections = request
            .arguments
            .windows(2)
            .filter(|pair| pair[0] == "--inspect")
            .map(|pair| pair[1].clone())
            .collect::<Vec<_>>();

        // Repeated kinds are requested once, in canonical order.
        assert_eq!(inspections, ["backend-ir", "unoptimized-backend-ir"]);
    }

    #[test]
    fn build_does_not_substitute_a_default_product_artifact() {
        let workspace = ProjectWorkspace::basic();

        workspace.set_product_outputs(&["backend_ir"]);

        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "build".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS);

        let requests = executor.requests();

        let [request] = requests.as_slice() else {
            panic!("build should invoke exactly one compiler: {requests:#?}");
        };

        assert!(has_argument_pair(&request.arguments, "--artifact", "backend-ir"));

        assert!(!has_argument_pair(&request.arguments, "--artifact", "executable"));
    }

    #[test]
    fn formatter_standard_input_crosses_the_process_boundary() {
        let workspace = ProjectWorkspace::basic();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "--cpu-count".into(),
                "3".into(),
                "fmt".into(),
                "-".into(),
            ],
            &executor,
            Cursor::new(b"module app;".to_vec()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS);

        let requests = executor.requests();

        let [request] = requests.as_slice() else {
            panic!("format should invoke exactly one formatter: {requests:#?}");
        };

        assert_eq!(request.tool, Tool::Formatter);
        assert_eq!(request.input.as_deref(), Some(b"module app;".as_slice()));
        assert!(has_argument_pair(&request.arguments, "--cpu-count", "3"));
    }

    #[test]
    fn explicit_formatter_paths_remain_relative_to_the_invocation_directory() {
        let workspace = ProjectWorkspace::basic();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "fmt".into(),
                "relative.bray".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS);

        let requests = executor.requests();

        let [request] = requests.as_slice() else {
            panic!("format should invoke exactly one formatter: {requests:#?}");
        };

        let expected = std::env::current_dir()
            .unwrap_or_else(|error| panic!("test invocation directory must exist: {error:?}"))
            .join("relative.bray");

        assert!(request.arguments.iter().any(|argument| argument == expected.as_os_str()));
    }

    #[test]
    fn formatter_default_input_is_the_root_package_source_graph() {
        let workspace = ProjectWorkspace::with_vendor();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "fmt".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS);

        let requests = executor.requests();

        let [request] = requests.as_slice() else {
            panic!("format should invoke exactly one formatter: {requests:#?}");
        };

        let files = request
            .arguments
            .iter()
            .map(PathBuf::from)
            .filter(|path| path.extension() == Some(OsStr::new("bray")))
            .collect::<Vec<_>>();

        assert_eq!(files, [workspace.path().join("app/src/main.bray")]);
    }

    #[test]
    fn formatter_configuration_paths_follow_workspace_and_invocation_ownership() {
        let workspace = ProjectWorkspace::basic();

        workspace.set_formatter_configuration("configuration/workspace.json");

        let workspace_executor = RecordingExecutor::default();

        let workspace_result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "fmt".into(),
            ],
            &workspace_executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(workspace_result.exit_code(), ExitCode::SUCCESS);

        let workspace_requests = workspace_executor.requests();

        let [workspace_request] = workspace_requests.as_slice() else {
            panic!("workspace format should invoke exactly one formatter");
        };

        assert!(workspace_request.arguments.windows(2).any(|pair| {
            pair[0] == "--config" && PathBuf::from(&pair[1]).ends_with("configuration/workspace.json")
        }));

        let override_executor = RecordingExecutor::default();

        let override_result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "fmt".into(),
                "--config".into(),
                "override.json".into(),
                "-".into(),
            ],
            &override_executor,
            Cursor::new(b"module app;".to_vec()),
        );

        assert_eq!(override_result.exit_code(), ExitCode::SUCCESS);

        let override_requests = override_executor.requests();

        let [override_request] = override_requests.as_slice() else {
            panic!("overridden format should invoke exactly one formatter");
        };

        let expected_override = std::env::current_dir()
            .unwrap_or_else(|error| panic!("test invocation directory must exist: {error:?}"))
            .join("override.json");

        assert!(has_argument_pair(&override_request.arguments, "--config", expected_override));
    }

    #[test]
    fn project_inspection_remains_owned_by_tack() {
        let workspace = ProjectWorkspace::basic();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "inspect".into(),
                "project".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS);
        assert!(result.stdout().contains("example.application"));
        assert!(executor.requests().is_empty());
    }

    #[test]
    fn source_inspections_do_not_receive_unit_only_arguments() {
        for inspection in ["source", "tokens", "syntax", "declarations", "symbols"] {
            let workspace = ProjectWorkspace::basic();
            let executor = RecordingExecutor::default();

            let result = run_tack_result_with_input(
                [
                    "bray".into(),
                    "--workspace".into(),
                    workspace.path().as_os_str().to_os_string(),
                    "inspect".into(),
                    inspection.into(),
                ],
                &executor,
                Cursor::new(Vec::new()),
            );

            assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");

            let requests = executor.requests();

            let [request] = requests.as_slice() else {
                panic!("source inspection should invoke exactly one compiler");
            };

            assert!(!request.arguments.iter().any(|argument| argument == "--source-id"));

            assert!(!request.arguments.iter().any(|argument| argument == "--offset"));
        }
    }

    #[test]
    fn project_load_failures_do_not_invoke_toolchain_processes() {
        let workspace_directory = bray_testing::temporary_directory();
        let workspace = workspace_directory.path().join("workspace");
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.into_os_string(),
                "check".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::FAILURE);
        assert!(!result.diagnostics().is_empty());
        assert!(executor.requests().is_empty());
    }

    #[test]
    fn language_server_protocol_streams_through_the_lsp_process() {
        let workspace = ProjectWorkspace::basic();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "lsp".into(),
                "--target".into(),
                "native".into(),
            ],
            &executor,
            Cursor::new(b"protocol".to_vec()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS);
        assert_eq!(result.stdout(), "protocol");

        let requests = executor.requests();

        let [request] = requests.as_slice() else {
            panic!("language server should be invoked once: {requests:#?}");
        };

        assert_eq!(request.tool, Tool::LanguageServer);
        assert!(has_argument_pair(&request.arguments, "--target", "native"));

        assert!(!request.arguments.iter().any(|argument| argument == "--standard-library-source"));

        assert!(
            request.arguments.windows(2).any(|pair| pair[0] == "--standard-library-root"
                && Path::new(&pair[1]).ends_with(Path::new("lib").join("bray").join("standard-library"))),
            "the language server should get the toolchain's standard library: {:?}",
            request.arguments
        );
    }

    #[test]
    fn language_server_serves_the_standard_library_workspace_from_source() {
        let workspace = ProjectWorkspace::standard_library();
        let executor = RecordingExecutor::default();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "--standard-library-source".into(),
                "lsp".into(),
            ],
            &executor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");

        let requests = executor.requests();

        let [request] = requests.as_slice() else {
            panic!("language server should be invoked once: {requests:#?}");
        };

        assert!(request.arguments.iter().any(|argument| argument == "--standard-library-source"));
    }

    #[test]
    fn invalid_language_server_protocol_bytes_fail_with_a_structured_diagnostic() {
        let workspace = ProjectWorkspace::basic();

        let result = run_tack_result_with_input(
            [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_os_string(),
                "lsp".into(),
            ],
            &InvalidProtocolExecutor,
            Cursor::new(Vec::new()),
        );

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        assert_goal_state_diagnostic_kind(result.diagnostics(), DiagnosticKind::ProjectCommandFailed);
    }

    fn has_argument_pair(arguments: &[OsString], name: &str, value: impl AsRef<OsStr>) -> bool {
        let value = value.as_ref();

        arguments.windows(2).any(|pair| pair[0] == name && pair[1] == value)
    }
}
