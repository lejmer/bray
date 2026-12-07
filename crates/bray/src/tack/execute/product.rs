use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use bray_diagnostics::{DiagnosticBag, DiagnosticProjectOperation, DiagnosticProjectSelectionProblem};
use bray_project::ProjectGraph;
use bray_tooling::OutputFormat;

use crate::tack::compiler::ProjectCompiler;
use crate::tack::error::selection_diagnostics;
use crate::tack::inspection::render_project_inspection;
use crate::tack::install::run_project_process;
use crate::tack::model::{TackInspection, TackProfileConfiguration, TackSelection};
use crate::tack::output::{failure, result_from_output, result_from_outputs};
use crate::tack::progress::WorkflowProgress;
use crate::tack::project::{ProductSelectionKind, select_products};
use crate::tack::result::TackRunResult;
use crate::tack::tool::{ToolExecutor, ToolOutput};
use crate::tack::toolchain::Toolchain;

#[expect(
    clippy::too_many_arguments,
    reason = "checking joins selected products, workspace and toolchain, execution controls, profiling, and output mode"
)]
pub(super) fn run_check(
    workspace_root: &Path,
    graph: &ProjectGraph,
    toolchain: &Toolchain,
    worker_count: usize,
    selection: &TackSelection,
    profile: Option<&TackProfileConfiguration>,
    output_format: OutputFormat,
    executor: &dyn ToolExecutor,
) -> TackRunResult {
    let products = match select_products(graph, selection, ProductSelectionKind::Any, false) {
        Ok(products) => products,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let mut compiler =
        ProjectCompiler::new(workspace_root, graph, toolchain, worker_count, output_format, profile, executor);

    match compiler.check(&products) {
        Ok(outputs) => result_from_outputs(outputs, output_format),
        Err(diagnostics) => failure(diagnostics, output_format),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "build routing keeps the selected project, process, and command inputs explicit"
)]
pub(super) fn run_build(
    linker_map: bool,
    inspections: Vec<bray_target::TargetOutputKind>,
    workspace_root: &Path,
    graph: &ProjectGraph,
    toolchain: &Toolchain,
    worker_count: usize,
    selection: &TackSelection,
    configuration: crate::tack::model::TackBuildConfiguration,
    profile: Option<&TackProfileConfiguration>,
    output_format: OutputFormat,
    executor: &dyn ToolExecutor,
    progress: &WorkflowProgress,
) -> TackRunResult {
    let products = match select_products(graph, selection, ProductSelectionKind::Any, false) {
        Ok(products) => products,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let mut compiler =
        ProjectCompiler::new(workspace_root, graph, toolchain, worker_count, output_format, profile, executor)
            .with_linker_map(linker_map)
            .with_inspections(inspections);

    let mut outputs = Vec::new();

    for product in products {
        let plan = match compiler.build_progress_plan(&product, configuration) {
            Ok(plan) => plan,
            Err(diagnostics) => return failure(diagnostics, output_format),
        };

        let session = progress.begin(plan);

        match compiler.build(&product, configuration, Some(&session)) {
            Ok(build) => {
                let (product_outputs, _) = build.into_parts();

                let success = product_outputs.iter().all(ToolOutput::success);

                session.finish(success);
                outputs.extend(product_outputs);
            }
            Err(diagnostics) => {
                session.finish(false);

                return failure(diagnostics, output_format);
            }
        }
    }

    result_from_outputs(outputs, output_format)
}

#[expect(
    clippy::too_many_arguments,
    reason = "run routing keeps the selected project, process, and command inputs explicit"
)]
pub(super) fn run_one(
    workspace_root: &Path,
    graph: &ProjectGraph,
    toolchain: &Toolchain,
    worker_count: usize,
    selection: &TackSelection,
    configuration: crate::tack::model::TackBuildConfiguration,
    arguments: Vec<OsString>,
    profile: Option<&TackProfileConfiguration>,
    output_format: OutputFormat,
    executor: &dyn ToolExecutor,
    progress: &WorkflowProgress,
) -> TackRunResult {
    let products = match select_products(graph, selection, ProductSelectionKind::Executable, true) {
        Ok(products) => products,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let Some(product) = products.first() else {
        return failure(
            selection_diagnostics(DiagnosticProjectSelectionProblem::MissingExecutable),
            output_format,
        );
    };

    let mut compiler =
        ProjectCompiler::new(workspace_root, graph, toolchain, worker_count, output_format, profile, executor);

    let plan = match compiler.build_progress_plan(product, configuration) {
        Ok(plan) => plan,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let session = progress.begin(plan);

    let (outputs, executable) = match compiler.build(product, configuration, Some(&session)) {
        Ok(result) => result.into_parts(),
        Err(diagnostics) => {
            session.finish(false);

            return failure(diagnostics, output_format);
        }
    };

    let compilation_succeeded = outputs.iter().all(ToolOutput::success);

    session.finish(compilation_succeeded);

    if !compilation_succeeded {
        return result_from_outputs(outputs, output_format);
    }

    let Some(executable) = executable else {
        return failure(
            selection_diagnostics(DiagnosticProjectSelectionProblem::MissingExecutableOutput),
            output_format,
        );
    };

    let _publication_guard = match compiler.lock_published_product(product, configuration) {
        Ok(guard) => guard,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let exit_code = match run_project_process(&executable, &arguments, workspace_root) {
        Ok(exit_code) => exit_code,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let mut result = result_from_outputs(outputs, output_format);

    result.set_exit_code(exit_code);

    result
}
#[expect(
    clippy::too_many_arguments,
    reason = "inspection routing keeps each independently selected CLI value explicit"
)]
pub(super) fn run_inspect(
    workspace_root: &Path,
    graph: &ProjectGraph,
    toolchain: &Toolchain,
    worker_count: usize,
    selection: &TackSelection,
    inspection: TackInspection,
    source_id: u32,
    position: Option<u32>,
    source: bool,
    profile: Option<&TackProfileConfiguration>,
    output_format: OutputFormat,
    executor: &dyn ToolExecutor,
) -> TackRunResult {
    if inspection == TackInspection::Project {
        return match render_project_inspection(graph, output_format) {
            Ok(stdout) => TackRunResult::with_output(
                ExitCode::SUCCESS,
                DiagnosticBag::new(),
                output_format,
                stdout,
                String::new(),
            ),
            Err(diagnostics) => failure(diagnostics, output_format),
        };
    }

    let products = match select_products(graph, selection, ProductSelectionKind::Any, true) {
        Ok(products) => products,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let product = products.first().expect("inspection selection requires exactly one product");

    let mut compiler =
        ProjectCompiler::new(workspace_root, graph, toolchain, worker_count, output_format, profile, executor);

    let outputs = match compiler.inspect(product, inspection, source_id, position, source) {
        Ok(outputs) => outputs,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let all_succeeded = outputs.iter().all(ToolOutput::success);

    if all_succeeded {
        return outputs
            .into_iter()
            .next_back()
            .map(|output| result_from_output(output, output_format))
            .unwrap_or_else(|| {
                panic!(
                    "validated project MissingResult contract failed: {:?}",
                    DiagnosticProjectOperation::Inspection
                )
            });
    }

    result_from_outputs(outputs, output_format)
}
