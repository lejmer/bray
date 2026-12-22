use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use bray_diagnostics::{
    DiagnosticIoErrorKind, DiagnosticProjectCommandFailure, DiagnosticProjectOperation,
    DiagnosticProjectSelectionProblem,
};
use bray_project::ProjectGraph;
use bray_standard_library::{PackageSourceAuthority, StandardLibraryRoot};
use bray_tooling::{CommandLineText, MessageCatalogSelection, OutputFormat, load_workspace_graph};

use crate::tack::error::{operation_diagnostics, selection_diagnostics, tool_execution_failure};
use crate::tack::output::{failure, result_from_output};
use crate::tack::project::{root_source_files, select_target};
use crate::tack::result::TackRunResult;
use crate::tack::tool::{Tool, ToolExecutor, ToolRequest};

#[expect(
    clippy::too_many_arguments,
    reason = "the language server needs the loaded graph, the standard library bundle, message language and tool settings, plus its protocol input and output streams"
)]
pub(super) fn run_language_server(
    workspace_root: PathBuf,
    graph: &ProjectGraph,
    standard_library: &StandardLibraryRoot,
    worker_count: usize,
    messages: &MessageCatalogSelection,
    target: Option<&CommandLineText>,
    output_format: OutputFormat,
    executor: &dyn ToolExecutor,
    input: Box<dyn Read + Send>,
    protocol_output: &mut dyn Write,
) -> TackRunResult {
    let target = match select_target(graph, target) {
        Ok(Some(target)) => target,
        Ok(None) => match graph.targets().first() {
            Some(target) => target,
            None => {
                return failure(
                    selection_diagnostics(DiagnosticProjectSelectionProblem::TargetRequired),
                    output_format,
                );
            }
        },
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let mut request = ToolRequest::new(Tool::LanguageServer, &workspace_root);

    request
        .arg("--workspace")
        .arg(workspace_root.into_os_string())
        .arg("--target")
        .arg(target.name())
        .arg("--cpu-count")
        .arg(worker_count.to_string())
        .arg("--standard-library-root")
        .arg(standard_library.path())
        .args(messages.arguments());

    if graph.source_authority().is_standard_library() {
        request.arg("--standard-library-source");
    }

    match executor.serve(request, input, protocol_output) {
        Ok(output) => result_from_output(output, output_format),
        Err(error) => failure(
            operation_diagnostics(tool_execution_failure(DiagnosticProjectOperation::LanguageServerProcess, error)),
            output_format,
        ),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "format execution retains independent source selection, configuration, execution controls, output mode, message language, and input stream"
)]
pub(super) fn run_format(
    workspace_root: &Path,
    worker_count: usize,
    messages: &MessageCatalogSelection,
    check: bool,
    configuration: Option<PathBuf>,
    files: Vec<PathBuf>,
    output_format: OutputFormat,
    executor: &dyn ToolExecutor,
    stdin: &mut dyn Read,
) -> TackRunResult {
    let explicit_files = !files.is_empty();

    let graph = if configuration.is_none() || files.is_empty() {
        match load_workspace_graph(workspace_root, PackageSourceAuthority::Ordinary) {
            Ok(graph) => Some(graph),
            Err(diagnostics) => return failure(diagnostics, output_format),
        }
    } else {
        None
    };

    let mut files = if let Some(graph) = graph.as_ref().filter(|_| files.is_empty()) {
        root_source_files(graph, workspace_root)
    } else {
        files
    };

    let needs_invocation_directory = explicit_files && files.as_slice() != [PathBuf::from("-")]
        || configuration.as_ref().is_some_and(|path| path.is_relative());

    let invocation_directory = if needs_invocation_directory {
        match std::env::current_dir() {
            Ok(directory) => Some(directory),
            Err(error) => {
                return failure(
                    operation_diagnostics(DiagnosticProjectCommandFailure::HostIo {
                        operation: DiagnosticProjectOperation::FormatterWorkingDirectory,
                        error: DiagnosticIoErrorKind::from(error.kind()),
                    }),
                    output_format,
                );
            }
        }
    } else {
        None
    };

    if explicit_files && files.as_slice() != [PathBuf::from("-")] {
        let invocation_directory = invocation_directory
            .as_deref()
            .unwrap_or_else(|| unreachable!("explicit files require an invocation directory"));

        for path in &mut files {
            if path.is_relative() {
                *path = invocation_directory.join(&*path);
            }
        }

        files.sort_unstable();
    }

    let configuration = configuration.map(|path| {
        if path.is_relative() {
            invocation_directory
                .as_deref()
                .unwrap_or_else(|| unreachable!("relative configuration requires a directory"))
                .join(path)
        } else {
            path
        }
    });

    let configuration = configuration.or_else(|| {
        graph
            .as_ref()
            .and_then(ProjectGraph::formatter_configuration)
            .map(|path| path.beneath(workspace_root))
    });

    let mut request = ToolRequest::new(Tool::Formatter, workspace_root);

    request
        .arg("--format")
        .arg(output_format.as_str())
        .arg("--cpu-count")
        .arg(worker_count.to_string())
        .args(messages.arguments());

    if let Some(configuration) = configuration {
        request.arg("--config").arg(configuration.into_os_string());
    }

    if check {
        request.arg("--check");
    }

    if files.as_slice() == [PathBuf::from("-")] {
        let mut bytes = Vec::new();

        if let Err(error) = stdin.read_to_end(&mut bytes) {
            return failure(
                operation_diagnostics(DiagnosticProjectCommandFailure::HostIo {
                    operation: DiagnosticProjectOperation::FormatterInput,
                    error: DiagnosticIoErrorKind::from(error.kind()),
                }),
                output_format,
            );
        }

        request.input(bytes);
    }

    request.args(files.into_iter().map(PathBuf::into_os_string));

    match executor.capture(request) {
        Ok(output) => result_from_output(output, output_format),
        Err(error) => failure(
            operation_diagnostics(tool_execution_failure(DiagnosticProjectOperation::FormatterProcess, error)),
            output_format,
        ),
    }
}
