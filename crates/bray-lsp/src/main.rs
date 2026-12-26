#![forbid(unsafe_code)]

use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use bray_compilation::WorkerBudget;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticIoErrorKind, DiagnosticKind, DiagnosticProjectCommandFailure,
    DiagnosticProjectOperation, DiagnosticProjectSelectionProblem, SeverityKind,
};
use bray_lsp::LanguageServer;
use bray_messages::DiagnosticRenderer;
use bray_standard_library::PackageSourceAuthority;
use bray_tooling::{
    CommandLineText, MessageCatalogArguments, OutputFormat, clap_styles, load_workspace_graph,
    standard_library_root_argument, write_diagnostics,
};
use clap::Parser;

// Every worker allocates, and an allocator that keeps memory for each thread would hold more after each edit.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    let cli = Cli::parse();

    let messages = match cli.messages.into_selection() {
        Ok(messages) => messages,
        Err(diagnostics) => return write_failure(diagnostics, DiagnosticRenderer::english()),
    };

    // The server reports a broken bundle to its client, so startup failures only fall back to English here.
    let renderer = messages.renderer().unwrap_or_default();

    let worker_budget = match cli.cpu_count {
        Some(cpu_count) => match WorkerBudget::new(cpu_count) {
            Ok(worker_budget) => worker_budget,
            Err(error) => return write_failure(error.into_diagnostic_bag(), renderer),
        },
        None => WorkerBudget::default(),
    };

    let workspace_root = match workspace_root(&cli.workspace) {
        Ok(workspace_root) => workspace_root,
        Err(diagnostics) => return write_failure(diagnostics, renderer),
    };

    let source_authority = if cli.standard_library_source {
        PackageSourceAuthority::StandardLibrary
    } else {
        PackageSourceAuthority::Ordinary
    };

    let graph = match load_workspace_graph(&workspace_root, source_authority) {
        Ok(graph) => graph,
        Err(diagnostics) => return write_failure(diagnostics, renderer),
    };

    let target = graph
        .targets()
        .iter()
        .find(|target| {
            target.name() == cli.target.as_str() || target.selection().native().as_str() == cli.target.as_str()
        })
        .map(|target| target.selection());

    let Some(target) = target else {
        return write_failure(
            DiagnosticBag::single(
                Diagnostic::new(DiagnosticKind::ProjectCommandSelectionInvalid, SeverityKind::Error).with_arg(
                    DiagnosticArg::project_selection_problem(DiagnosticProjectSelectionProblem::UnknownTarget(
                        bray_diagnostics::DiagnosticSnippet::of(&cli.target),
                    )),
                ),
            ),
            renderer,
        );
    };

    let standard_library = match cli
        .standard_library_root
        .as_deref()
        .map(standard_library_root_argument)
        .transpose()
    {
        Ok(standard_library) => standard_library,
        Err(diagnostics) => return write_failure(diagnostics, renderer),
    };

    let server = LanguageServer::new(
        workspace_root,
        Arc::new(graph),
        target,
        standard_library,
        worker_budget,
        messages,
    );

    match server.run(Box::new(io::stdin()), &mut io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => write_failure(
            DiagnosticBag::single(
                DiagnosticProjectCommandFailure::HostIo {
                    operation: DiagnosticProjectOperation::LanguageServerProcess,
                    error: DiagnosticIoErrorKind::from(error.kind()),
                }
                .diagnostic(),
            ),
            renderer,
        ),
    }
}

/// Resolves the selected workspace directory once, so that every source path and document URI formed from it is
/// absolute. `..` components are removed lexically, which keeps the logical path that shells and editors show.
fn workspace_root(workspace: &Path) -> Result<PathBuf, DiagnosticBag> {
    let absolute = std::path::absolute(workspace).map_err(|error| {
        DiagnosticBag::single(
            DiagnosticProjectCommandFailure::Io {
                operation: DiagnosticProjectOperation::WorkspacePath,
                path: workspace.to_path_buf(),
                error: DiagnosticIoErrorKind::from(error.kind()),
            }
            .diagnostic(),
        )
    })?;

    let mut root = PathBuf::new();

    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                root.pop();
            }
            Component::CurDir => {}
            component => root.push(component),
        }
    }

    Ok(root)
}

fn write_failure(diagnostics: DiagnosticBag, renderer: DiagnosticRenderer) -> ExitCode {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();

    let _ = write_diagnostics(&diagnostics, None, renderer, OutputFormat::Text, &mut stdout, &mut stderr);

    ExitCode::FAILURE
}

#[derive(Debug, Parser)]
#[command(
    name = "bray-lsp",
    version = env!("CARGO_PKG_VERSION"),
    about = "The Bray language server",
    styles = clap_styles()
)]
struct Cli {
    #[arg(long, value_name = "DIRECTORY", default_value = ".")]
    workspace: PathBuf,
    #[arg(long, value_name = "NAME")]
    target: CommandLineText,
    #[arg(long = "cpu-count", value_name = "N")]
    cpu_count: Option<usize>,
    #[arg(long = "standard-library-root", value_name = "DIRECTORY")]
    standard_library_root: Option<PathBuf>,
    #[arg(long = "standard-library-source", hide = true)]
    standard_library_source: bool,
    #[command(flatten)]
    messages: MessageCatalogArguments,
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use bray_diagnostics::{
        DiagnosticBag, DiagnosticIoErrorKind, DiagnosticProjectCommandFailure, DiagnosticProjectOperation,
    };

    use super::workspace_root;

    #[test]
    fn an_unresolvable_workspace_root_fails_with_a_workspace_path_diagnostic() {
        let error = std::path::absolute(Path::new("")).expect_err("an empty path has no absolute form");

        assert_eq!(
            workspace_root(Path::new("")),
            Err(DiagnosticBag::single(
                DiagnosticProjectCommandFailure::Io {
                    operation: DiagnosticProjectOperation::WorkspacePath,
                    path: Path::new("").to_path_buf(),
                    error: DiagnosticIoErrorKind::from(error.kind()),
                }
                .diagnostic()
            ))
        );
    }

    #[test]
    fn a_relative_workspace_root_resolves_to_an_absolute_path_without_parent_components() {
        let current = std::env::current_dir().expect("the test process has a current directory");

        let root = workspace_root(Path::new("nested/../.")).expect("a relative directory resolves");

        assert_eq!(root, current);
    }
}
