use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use bray_target::NativeTarget;
use bray_test_protocol::{TestBatchPlan, TestBatchRequest};
use serde::Deserialize;

use super::workspace::target_name;
use crate::native_test_report::{NativeTestBuildProvenance, NativeTestReport};
use crate::standard_library::command::BuildError;

const CHILD_EXECUTABLE_ENVIRONMENT_VARIABLE: &str = "BRAY_STANDARD_LIBRARY_TEST_EXECUTABLE";

pub(super) fn test_batch_plan(
    identity: &str,
    filters: impl IntoIterator<Item = impl AsRef<str>>,
    maximum_concurrency: usize,
    timeout_milliseconds: Option<u64>,
) -> Result<TestBatchPlan, BuildError> {
    TestBatchPlan::try_new(
        identity,
        filters.into_iter().map(|filter| filter.as_ref().to_owned()),
        maximum_concurrency,
        timeout_milliseconds,
    )
    .map_err(|error| BuildError::conformance("native test batch", format!("{error:?}")))
}

pub(super) fn test_batch_request(
    plans: impl IntoIterator<Item = TestBatchPlan>,
) -> Result<TestBatchRequest, BuildError> {
    TestBatchRequest::try_new(plans).map_err(|error| BuildError::conformance("native test batch", format!("{error:?}")))
}

#[expect(
    clippy::too_many_arguments,
    reason = "its three callers vary the request, profiling and build reuse independently, so the inputs form no recurring value"
)]
pub(super) fn run_test_batch(
    root: &Path,
    workspace: &Path,
    toolchain: &Path,
    target: NativeTarget,
    product: &str,
    request: &TestBatchRequest,
    profile_output: Option<&Path>,
    profile_identity: &str,
    no_build: bool,
) -> Result<Output, BuildError> {
    let request_path = workspace.join(format!(".{product}-test-batch.json"));

    let request_bytes = serde_json::to_vec(request)
        .map_err(|error| BuildError::conformance("native test batch", format!("could not encode request: {error}")))?;

    fs::write(&request_path, request_bytes).map_err(|error| BuildError::write(&request_path, error))?;

    let executable = crate::native_toolchain::compiler_executable("bray");

    let mut command = Command::new(&executable);

    command
        .current_dir(root)
        .env(CHILD_EXECUTABLE_ENVIRONMENT_VARIABLE, executable)
        .arg("--workspace")
        .arg(workspace)
        .arg("--toolchain-root")
        .arg(toolchain)
        .arg("--standard-library-source");

    if let Some(profile_output) = profile_output {
        command
            .args(["--profile", "trace", "--profile-output"])
            .arg(profile_output.join(profile_identity));
    }

    command.args(["--format", "json", "test"]);

    if no_build {
        command.arg("--no-build");
    }

    let target_identity = target.identity();

    let native_links = super::super::os_bindings::native_links(&target_identity)
        .map_err(|error| BuildError::conformance("native link inputs", error))?;

    for input in native_links {
        command
            .arg("--native-link-input")
            .arg(format!("{}={}", input.name(), input.kind().as_str()));
    }

    command
        .args(["--release", "--product", product, "--target"])
        .arg(target_name(target))
        .arg("--batch-request")
        .arg(&request_path);

    xtask::command::output_with_streamed_stderr(&mut command)
        .map_err(|error| BuildError::conformance("native command", error.to_string()))
}

pub(super) fn require_success(operation: &'static str, output: &Output) -> Result<(), BuildError> {
    if output.status.success() {
        return Ok(());
    }

    Err(BuildError::conformance(operation, xtask::command::failure(operation, output)))
}

pub(super) fn parse_batch_report(
    operation: &'static str,
    output: &Output,
    request: &TestBatchRequest,
) -> Result<NativeTestBatchReport, BuildError> {
    let report = serde_json::from_slice::<NativeTestBatchReport>(&output.stdout).map_err(|error| {
        BuildError::conformance(
            operation,
            format!(
                "could not decode JSON report: {error}. {}",
                xtask::command::failure(operation, output)
            ),
        )
    })?;

    report.validate(request)?;

    Ok(report)
}

#[derive(Deserialize)]
pub(super) struct NativeTestBatchReport {
    format: u32,
    pub(super) build: NativeTestBuildProvenance,
    plans: Vec<NativeTestBatchPlanReport>,
}

impl NativeTestBatchReport {
    fn validate(&self, request: &TestBatchRequest) -> Result<(), BuildError> {
        if self.format != 1 || self.plans.len() != request.plans().len() {
            return Err(BuildError::conformance(
                "native test batch",
                "the report header does not match the request",
            ));
        }

        for (actual, expected) in self.plans.iter().zip(request.plans()) {
            let report_succeeded = actual.report.summary.failed == 0;

            if actual.identity != expected.identity()
                || actual.report.format != 1
                || actual.succeeded != report_succeeded
            {
                return Err(BuildError::conformance(
                    "native test batch",
                    format!("the {} plan report is inconsistent", expected.identity()),
                ));
            }
        }

        Ok(())
    }

    pub(super) fn report(&self, identity: &str) -> Result<&NativeTestReport, BuildError> {
        self.plans
            .iter()
            .find(|plan| plan.identity == identity)
            .map(|plan| &plan.report)
            .ok_or_else(|| {
                BuildError::conformance("native test batch", format!("the {identity} plan report is absent"))
            })
    }
}

#[derive(Deserialize)]
struct NativeTestBatchPlanReport {
    identity: String,
    succeeded: bool,
    report: NativeTestReport,
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_batch_request_retains_ordered_one_build_execution_plans() {
        let request = super::test_batch_request([
            super::test_batch_plan("sequential", std::iter::empty::<&str>(), 1, Some(1000))
                .unwrap_or_else(|error| panic!("sequential plan must build: {error:?}")),
            super::test_batch_plan("filtered", ["output"], 2, None)
                .unwrap_or_else(|error| panic!("filtered plan must build: {error:?}")),
        ])
        .unwrap_or_else(|error| panic!("batch request must build: {error:?}"));

        let encoded =
            serde_json::to_vec(&request).unwrap_or_else(|error| panic!("batch request must encode: {error:?}"));

        let decoded = serde_json::from_slice::<bray_test_protocol::TestBatchRequest>(&encoded)
            .unwrap_or_else(|error| panic!("batch request must decode: {error:?}"));

        let identities = decoded
            .plans()
            .iter()
            .map(bray_test_protocol::TestBatchPlan::identity)
            .collect::<Vec<_>>();

        assert_eq!(identities, ["sequential", "filtered"]);
        assert_eq!(decoded.plans()[0].maximum_concurrency(), 1);
        assert_eq!(decoded.plans()[1].filters(), ["output"]);
    }

    #[test]
    fn batch_report_rejects_a_child_report_with_an_unknown_format() {
        let request = super::test_batch_request([
            super::test_batch_plan("plan", std::iter::empty::<&str>(), 1, None)
                .unwrap_or_else(|error| panic!("plan must build: {error:?}")),
        ])
        .unwrap_or_else(|error| panic!("batch request must build: {error:?}"));

        let report = serde_json::from_value::<super::NativeTestBatchReport>(serde_json::json!({
            "format": 1,
            "build": {
                "reused": false,
                "compilation": true,
                "emission": true,
                "linking": true,
                "products": []
            },
            "plans": [{
                "identity": "plan",
                "succeeded": true,
                "report": {
                    "format": 3,
                    "build": {
                        "reused": false,
                        "compilation": true,
                        "emission": true,
                        "linking": true,
                        "products": []
                    },
                    "selection": { "discovered": 0, "selected": 0, "filtered_out": 0 },
                    "products": [],
                    "summary": { "passed": 0, "failed": 0 }
                }
            }]
        }))
        .unwrap_or_else(|error| panic!("test report must decode: {error:?}"));

        assert!(report.validate(&request).is_err());
    }

    #[test]
    fn batch_report_requires_every_requested_plan_in_request_order() {
        let request = super::test_batch_request([
            super::test_batch_plan("first", std::iter::empty::<&str>(), 1, None).expect("first plan"),
            super::test_batch_plan("second", std::iter::empty::<&str>(), 1, None).expect("second plan"),
        ])
        .expect("batch request");

        let report = serde_json::json!({
            "format":1,
            "build":{"reused":false,"compilation":true,"emission":true,"linking":true,"products":[]},
            "selection":{"discovered":0,"selected":0,"filtered_out":0},
            "products":[], "summary":{"passed":0,"failed":0}
        });

        for identities in [
            vec!["first"],
            vec!["second", "first"],
            vec!["first", "first"],
        ] {
            let batch: super::NativeTestBatchReport = serde_json::from_value(serde_json::json!({
                "format":1,
                "build":{"reused":false,"compilation":true,"emission":true,"linking":true,"products":[]},
                "plans":identities.iter().map(|identity| serde_json::json!({"identity":identity,"succeeded":true,"report":report})).collect::<Vec<_>>()
            })).expect("batch report");

            assert!(batch.validate(&request).is_err(), "{identities:?}");
        }
    }
}
