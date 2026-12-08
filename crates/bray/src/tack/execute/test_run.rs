use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use bray_diagnostics::{
    DiagnosticBag, DiagnosticDocumentParseKind, DiagnosticIoErrorKind, DiagnosticProjectCommandFailure,
    DiagnosticProjectOperation, DiagnosticProjectSelectionProblem, DiagnosticTestBatchProblem,
};
use bray_test_protocol::{
    MAXIMUM_TEST_BATCH_REQUEST_BYTES, TestBatchPlanError, TestBatchRequest, TestBatchRequestError,
};
use bray_tooling::CommandLineText;

use crate::tack::compiler::ProjectCompiler;
use crate::tack::error::{operation_diagnostics, selection_diagnostics};
use crate::tack::model::TackSelection;
use crate::tack::output::{failure, test_build_result};
use crate::tack::progress::WorkflowProgress;
use crate::tack::project::{PlannedProduct, ProductSelectionKind, select_products};
use crate::tack::result::TackRunResult;
use crate::tack::testing::{BuiltTestHost, TestBuildProvenance};
use crate::tack::tool::ToolOutput;

/// Converts command-line test filters into selection filters.
pub(super) fn test_filters(filters: &[CommandLineText]) -> Result<Vec<bray_test_protocol::TestFilter>, DiagnosticBag> {
    filters
        .iter()
        .map(|filter| {
            bray_test_protocol::TestFilter::name_contains(filter.as_str()).ok_or_else(|| {
                selection_diagnostics(DiagnosticProjectSelectionProblem::InvalidTestFilter(
                    bray_diagnostics::DiagnosticSnippet::of(filter),
                ))
            })
        })
        .collect()
}

pub(super) fn run_tests(
    mut compiler: ProjectCompiler<'_>,
    selection: &TackSelection,
    configuration: crate::tack::model::TackBuildConfiguration,
    no_build: bool,
    batch_request: Option<&Path>,
    options: crate::tack::model::TackTestOptions,
    progress: &WorkflowProgress,
) -> TackRunResult {
    let output_format = compiler.output_format();
    let workspace_root = compiler.workspace_root();
    let worker_count = compiler.worker_count();

    let batch_request = match batch_request.map(load_test_batch_request).transpose() {
        Ok(request) => request,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let products = match select_products(compiler.graph(), selection, ProductSelectionKind::Test, false) {
        Ok(products) => products,
        Err(diagnostics) => return failure(diagnostics, output_format),
    };

    let mut outputs = Vec::new();
    let mut hosts = Vec::new();
    let mut retained_generations = Vec::new();
    let mut build_provenance = TestBuildProvenance::new(no_build);

    for product in products {
        if no_build {
            let expected = match compiler.test_product_identity(&product, configuration) {
                Ok(identity) => identity,
                Err(diagnostics) => return failure(diagnostics, output_format),
            };

            let retained = match retain_matching_test_product(&compiler, &product, configuration, &expected) {
                Ok(retained) => retained,
                Err(diagnostics) => return failure(diagnostics, output_format),
            };

            let host = match test_host_from_generation(&compiler, &product, &retained) {
                Ok(host) => host,
                Err(diagnostics) => return failure(diagnostics, output_format),
            };

            hosts.push(host);

            build_provenance.push(product.product_identity().to_string(), retained.identity().to_hex());

            retained_generations.push(retained);

            continue;
        }

        let (plan, evidence) = match compiler.test_build_progress_plan(&product, configuration) {
            Ok(plan) => plan,
            Err(diagnostics) => return failure(diagnostics, output_format),
        };

        let session = progress.begin(plan);

        let (build, expected) = match compiler.build_test(&product, configuration, Some(&session), &evidence) {
            Ok(result) => result,
            Err(diagnostics) => {
                session.finish(false);

                return failure(diagnostics, output_format);
            }
        };

        let (product_outputs, _) = build.into_parts();

        let compilation_succeeded = product_outputs.iter().all(ToolOutput::success);

        session.finish(compilation_succeeded);

        outputs.extend(product_outputs);

        if !compilation_succeeded {
            continue;
        }

        let retained = match retain_matching_test_product(&compiler, &product, configuration, &expected) {
            Ok(retained) => retained,
            Err(diagnostics) => return failure(diagnostics, output_format),
        };

        let host = match test_host_from_generation(&compiler, &product, &retained) {
            Ok(host) => host,
            Err(diagnostics) => return failure(diagnostics, output_format),
        };

        hosts.push(host);

        build_provenance.push(product.product_identity().to_string(), retained.identity().to_hex());

        retained_generations.push(retained);
    }

    let _retained_generations = retained_generations;

    // The test report replaces the build report, so it carries the build's diagnostics.
    // Text output keeps them on stderr.
    let (mut result, diagnostics) = test_build_result(outputs, output_format);

    if result.exit_code() != ExitCode::SUCCESS {
        return result;
    }

    build_provenance.set_diagnostics(diagnostics);

    if let Some(batch_request) = batch_request {
        let (reports, rendered) = match crate::tack::testing::execute_batch(
            workspace_root,
            hosts,
            &batch_request,
            worker_count,
            progress.interactive(),
            &build_provenance,
        ) {
            Ok(report) => report,
            Err(diagnostics) => return failure(diagnostics, output_format),
        };

        result.replace_stdout(rendered);

        if reports.iter().any(|(_, report)| !report.succeeded()) {
            result.set_exit_code(ExitCode::FAILURE);
        }
    } else {
        let (report, rendered) = match crate::tack::testing::execute(
            workspace_root,
            hosts,
            &options,
            worker_count,
            output_format,
            progress.interactive(),
            &build_provenance,
        ) {
            Ok(report) => report,
            Err(diagnostics) => return failure(diagnostics, output_format),
        };

        result.replace_stdout(rendered);

        if !report.succeeded() {
            result.set_exit_code(ExitCode::FAILURE);
        }
    }

    result
}

fn retain_matching_test_product(
    compiler: &ProjectCompiler<'_>,
    product: &PlannedProduct,
    configuration: crate::tack::model::TackBuildConfiguration,
    expected: &bray_emitter::ProductBuildIdentity,
) -> Result<bray_emitter::RetainedProductGeneration, DiagnosticBag> {
    let retained = compiler.retain_test_product(product, configuration)?;
    let identity = product.product_identity();

    let Some(actual) = retained.build_identity() else {
        return Err(selection_diagnostics(
            DiagnosticProjectSelectionProblem::MissingReusableBuildIdentity(bray_diagnostics::DiagnosticName::of(
                identity,
            )),
        ));
    };

    if let Some(part) = actual.mismatch(expected) {
        return Err(bray_tooling::reusable_build_identity_mismatch_diagnostics(identity, part));
    }

    Ok(retained)
}

fn test_host_from_generation(
    compiler: &ProjectCompiler<'_>,
    product: &PlannedProduct,
    retained: &bray_emitter::RetainedProductGeneration,
) -> Result<BuiltTestHost, DiagnosticBag> {
    let executable = retained
        .artifact_path(bray_emitter::ArtifactKind::Executable, 0)
        .ok_or_else(|| selection_diagnostics(DiagnosticProjectSelectionProblem::MissingTestExecutableOutput))?;

    let test_catalog = retained
        .artifact_path(bray_emitter::ArtifactKind::TestCatalog, 0)
        .ok_or_else(|| selection_diagnostics(DiagnosticProjectSelectionProblem::MissingTestCatalogOutput))?;

    let scratch = compiler.test_host_scratch(product)?;

    BuiltTestHost::try_new(executable.to_path_buf(), test_catalog.to_path_buf(), scratch).map_err(operation_diagnostics)
}

fn load_test_batch_request(path: &Path) -> Result<TestBatchRequest, DiagnosticBag> {
    let bytes = read_test_batch_request(path)?;

    let request = serde_json::from_slice::<TestBatchRequest>(&bytes).map_err(|error| {
        let problem = DiagnosticDocumentParseKind::from(error.classify());

        test_batch_document_diagnostics(path, problem)
    })?;

    request.validate().map_err(|error| {
        operation_diagnostics(DiagnosticProjectCommandFailure::TestBatchRequest {
            path: path.to_path_buf(),
            problem: test_batch_problem(error),
        })
    })?;

    Ok(request)
}

fn read_test_batch_request(path: &Path) -> Result<Vec<u8>, DiagnosticBag> {
    let file = std::fs::File::open(path).map_err(|error| {
        operation_diagnostics(DiagnosticProjectCommandFailure::Io {
            operation: DiagnosticProjectOperation::TestBatchRequest,
            path: path.to_path_buf(),
            error: DiagnosticIoErrorKind::from(error.kind()),
        })
    })?;

    let limit = u64::try_from(MAXIMUM_TEST_BATCH_REQUEST_BYTES)
        .map_err(|_| test_batch_document_diagnostics(path, DiagnosticDocumentParseKind::Schema))?
        .saturating_add(1);

    let mut bytes = Vec::with_capacity(MAXIMUM_TEST_BATCH_REQUEST_BYTES.saturating_add(1));

    file.take(limit).read_to_end(&mut bytes).map_err(|error| {
        operation_diagnostics(DiagnosticProjectCommandFailure::Io {
            operation: DiagnosticProjectOperation::TestBatchRequest,
            path: path.to_path_buf(),
            error: DiagnosticIoErrorKind::from(error.kind()),
        })
    })?;

    if bytes.len() > MAXIMUM_TEST_BATCH_REQUEST_BYTES {
        return Err(test_batch_document_diagnostics(path, DiagnosticDocumentParseKind::Schema));
    }

    Ok(bytes)
}

fn test_batch_problem(error: TestBatchRequestError) -> DiagnosticTestBatchProblem {
    use DiagnosticTestBatchProblem as Problem;

    let count = |value: usize| value as u64;

    match error {
        TestBatchRequestError::NoPlans => Problem::NoPlans,
        TestBatchRequestError::TooManyPlans { count: plans, maximum } => {
            Problem::TooManyPlans { count: count(plans), maximum: count(maximum) }
        }
        TestBatchRequestError::Plan { index, error } => {
            let plan = count(index);

            match error {
                TestBatchPlanError::EmptyIdentity => Problem::EmptyIdentity { plan },
                TestBatchPlanError::IdentityTooLong { length, maximum } => Problem::IdentityTooLong {
                    plan,
                    length: count(length),
                    maximum: count(maximum),
                },
                TestBatchPlanError::IdentityCharacter { offset } => {
                    Problem::IdentityCharacter { plan, offset: count(offset) }
                }
                TestBatchPlanError::NoWorkers => Problem::NoWorkers { plan },
                TestBatchPlanError::TooManyFilters { count: filters, maximum } => Problem::TooManyFilters {
                    plan,
                    count: count(filters),
                    maximum: count(maximum),
                },
                TestBatchPlanError::EmptyFilter { filter } => Problem::EmptyFilter { plan, filter: count(filter) },
                TestBatchPlanError::FilterTooLong { filter, length, maximum } => Problem::FilterTooLong {
                    plan,
                    filter: count(filter),
                    length: count(length),
                    maximum: count(maximum),
                },
            }
        }
        TestBatchRequestError::DuplicateIdentity { index, first } => {
            Problem::DuplicateIdentity { plan: count(index), first: count(first) }
        }
        TestBatchRequestError::TextTooLong { length, maximum } => {
            Problem::TextTooLong { length: count(length), maximum: count(maximum) }
        }
    }
}

fn test_batch_document_diagnostics(path: &Path, problem: DiagnosticDocumentParseKind) -> DiagnosticBag {
    operation_diagnostics(DiagnosticProjectCommandFailure::Document {
        operation: DiagnosticProjectOperation::TestBatchRequest,
        path: Some(path.to_path_buf()),
        problem,
        detail: None,
    })
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticArg, DiagnosticKind, DiagnosticProjectCommandFailure, DiagnosticTestBatchProblem,
    };
    use bray_testing::assert_goal_state_diagnostic_kind;

    use super::load_test_batch_request;

    #[test]
    fn test_batch_request_files_are_bounded_before_deserialization() {
        let directory = bray_testing::temporary_directory();
        let path = directory.path().join("batch.json");

        let file = std::fs::File::create(&path)
            .unwrap_or_else(|error| panic!("test batch request must be created: {error:?}"));

        file.set_len(
            u64::try_from(bray_test_protocol::MAXIMUM_TEST_BATCH_REQUEST_BYTES + 1)
                .unwrap_or_else(|error| panic!("test request size must fit u64: {error:?}")),
        )
        .unwrap_or_else(|error| panic!("test batch request size must be set: {error:?}"));

        let diagnostics = load_test_batch_request(&path).expect_err("oversized test batch request must be rejected");

        assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::ProjectCommandFailed);
    }

    #[test]
    fn decoded_test_batch_requests_retain_protocol_limits() {
        let directory = bray_testing::temporary_directory();
        let path = directory.path().join("batch.json");

        let identity = "a".repeat(bray_test_protocol::MAXIMUM_TEST_BATCH_PLAN_IDENTITY_BYTES + 1);

        let document = format!(
            "{{\"plans\":[{{\"identity\":\"{identity}\",\"filters\":[],\"maximum_concurrency\":1,\"timeout_milliseconds\":null}}]}}"
        );

        std::fs::write(&path, document).unwrap_or_else(|error| panic!("test batch request must be written: {error:?}"));

        let diagnostics = load_test_batch_request(&path).expect_err("decoded oversized plan identity must be rejected");

        assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::ProjectCommandFailed);

        let maximum = bray_test_protocol::MAXIMUM_TEST_BATCH_PLAN_IDENTITY_BYTES as u64;

        assert!(
            bray_testing::single_diagnostic(&diagnostics)
                .args()
                .contains(&DiagnosticArg::project_command_failure(
                    DiagnosticProjectCommandFailure::TestBatchRequest {
                        path,
                        problem: DiagnosticTestBatchProblem::IdentityTooLong { plan: 0, length: maximum + 1, maximum },
                    }
                )),
            "{diagnostics:?}"
        );
    }
}
