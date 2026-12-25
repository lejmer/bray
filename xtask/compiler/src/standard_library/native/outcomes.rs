use std::fs;
use std::path::Path;

use bray_base::lowercase_hex;
use bray_project::ProjectGraph;
use bray_symbols::PackageIdentity;
use bray_target::{NativeTarget, TargetOutputKind};
use bray_test_protocol::TestBatchRequest;

use super::api::require_stream;
use super::batch::{parse_batch_report, run_test_batch, test_batch_plan, test_batch_request};
use super::driver::source_inventory;
use super::messages::audit_messages;
use super::outcome_cases::{OUTCOME_CASES, OutcomeCase, OutcomeExpectation};
use super::workspace::{PACKAGE_IDENTITY, product_catalog, product_output, read_artifact};
use crate::native_test_report::{NativeOutcome, NativeTestReport};
use crate::standard_library::command::BuildError;
use crate::standard_library::test_catalog::VerifiedTestCatalog;

const LIBRARY_PRODUCT: &str = "library";
const OUTCOME_PRODUCT: &str = "outcomes";

pub(super) fn audit_outcomes(
    root: &Path,
    workspace: &Path,
    toolchain: &Path,
    target: NativeTarget,
    profile_output: Option<&Path>,
    graph: &ProjectGraph,
) -> Result<(), BuildError> {
    let source = source_inventory(root, graph, OUTCOME_PRODUCT, target)?;

    let request = outcome_batch_request()?;

    let output = run_test_batch(
        root,
        workspace,
        toolchain,
        target,
        OUTCOME_PRODUCT,
        &request,
        profile_output,
        "outcomes",
        false,
    )?;

    if output.status.success() {
        return Err(BuildError::conformance(
            "native outcomes",
            "the failing outcome batch unexpectedly succeeded",
        ));
    }

    let batch = parse_batch_report("native outcomes", &output, &request)?;

    let bytes = read_artifact(&product_catalog(workspace, target, OUTCOME_PRODUCT)?)?;

    require_catalog_separation(&bytes)?;

    let catalog = source.verify(&bytes)?;
    let covered = outcome_plan_identities(&catalog)?;

    for (&case, identity) in OUTCOME_CASES.iter().zip(&covered) {
        let report = batch.report(case.plan_identity)?;

        catalog.require_report(case.plan_identity, report, std::slice::from_ref(identity))?;
        audit_outcome(report, case, workspace, graph)?;
    }

    // The position in the catalog selects the test.
    let entry = catalog
        .identities()
        .iter()
        .position(|identity| identity.ends_with("timeout_observes_cancellation"))
        .ok_or_else(|| BuildError::conformance("native outcomes", "no test waits for its cancellation"))?;

    let executable = product_output(workspace, target, OUTCOME_PRODUCT, TargetOutputKind::Executable)?;

    audit_messages(&executable, workspace, entry)
}

pub(in crate::standard_library) fn outcome_plan_identities(
    catalog: &VerifiedTestCatalog,
) -> Result<Vec<&str>, BuildError> {
    let mut identities = Vec::new();

    for case in OUTCOME_CASES {
        identities.extend(catalog.focused(&[&format!(
            "bray.standard_library_tests.outcomes.{}",
            case.test_identity
        )])?);
    }

    catalog.require_plan_coverage(&identities)?;

    Ok(identities)
}

fn outcome_batch_request() -> Result<TestBatchRequest, BuildError> {
    let plans = OUTCOME_CASES
        .iter()
        .map(|case| test_batch_plan(case.plan_identity, [case.test_identity], 1, case.timed.then_some(100)))
        .collect::<Result<Vec<_>, _>>()?;

    test_batch_request(plans)
}

fn audit_outcome(
    report: &NativeTestReport,
    case: OutcomeCase,
    workspace: &Path,
    graph: &ProjectGraph,
) -> Result<(), BuildError> {
    if report.summary.passed != 0 || report.summary.failed != 1 {
        return Err(BuildError::conformance(
            "native outcomes",
            format!("{} did not report one failed test", case.test_identity),
        ));
    }

    let results = &report.products[0].tests;

    let [test] = results.as_slice() else {
        return Err(BuildError::conformance(
            "native outcomes",
            format!("{} did not produce one result", case.test_identity),
        ));
    };

    case.expectation.validate(case.test_identity, &test.outcome)?;

    if let (OutcomeExpectation::Explicit { message }, NativeOutcome::ExplicitFailure { source: Some(source), .. }) =
        (case.expectation, &test.outcome)
    {
        audit_explicit_source(workspace, graph, case.test_identity, message, source)?;
    }

    require_stream(case.plan_identity, &test.identity, "stdout", &test.stdout, case.stdout)?;

    require_stream(case.plan_identity, &test.identity, "stderr", &test.stderr, case.stderr)
}

fn audit_explicit_source(
    workspace: &Path,
    graph: &ProjectGraph,
    identity: &str,
    message: &str,
    source: &crate::native_test_report::NativeSourceAnchor,
) -> Result<(), BuildError> {
    let package = PackageIdentity::try_new(PACKAGE_IDENTITY).expect("standard library package identity is valid");

    let product_name = if identity == "explicit_failure" {
        OUTCOME_PRODUCT
    } else {
        LIBRARY_PRODUCT
    };

    let source_path = if identity == "explicit_failure" {
        "std/tests/outcomes/outcomes.bray"
    } else {
        "std/src/testing.bray"
    };

    let product = graph
        .package(&package)
        .and_then(|package| {
            package
                .products()
                .iter()
                .find(|product| product.identity().name() == product_name)
        })
        .expect("standard library outcome sources must have known products");

    let expected_source = product
        .sources()
        .iter()
        .position(|path| path.as_str() == source_path)
        .expect("standard library outcome source must belong to its product");

    let expected_source = u32::try_from(expected_source).expect("source index must fit u32");
    let source_file = workspace.join(source_path);

    let contents = fs::read_to_string(&source_file).map_err(|error| BuildError::read(&source_file, error))?;

    let source_is_in_call = anchors_fail_call(&contents, source.start as usize, source.end as usize, message);

    let expected_package = lowercase_hex(&product.identity().source_namespace());

    if source.package != expected_package || source.source != expected_source || !source_is_in_call {
        return Err(BuildError::conformance(
            "native outcomes",
            format!(
                "{identity} did not resolve to {source_path}'s fail call: {source:?}, expected namespace {expected_package}, source {expected_source}, span within call {source_is_in_call}"
            ),
        ));
    }

    Ok(())
}

fn require_catalog_separation(bytes: &[u8]) -> Result<(), BuildError> {
    for source_message in [
        "expected assertion failure",
        "expected explicit failure",
        "expected panic",
    ] {
        if bytes
            .windows(source_message.len())
            .any(|window| window == source_message.as_bytes())
        {
            return Err(BuildError::conformance(
                "catalog metadata",
                format!("catalog contains source body text {source_message:?}"),
            ));
        }
    }

    Ok(())
}

/// Returns whether `start..end` covers exactly one `fail(&"message")` call on its line, including
/// a qualified callee path such as `std.testing.`.
fn anchors_fail_call(contents: &str, start: usize, end: usize, message: &str) -> bool {
    let expected_call = format!("fail(&\"{message}\")");

    let Some(anchor) = contents.get(start..end) else {
        return false;
    };

    let Some(callee_path) = anchor.strip_suffix(&expected_call) else {
        return false;
    };

    callee_path.is_empty()
        || callee_path.ends_with('.')
            && callee_path
                .chars()
                .all(|character| character == '.' || character == '_' || character.is_alphanumeric())
}

#[cfg(test)]
mod tests {
    #[test]
    fn fail_call_anchors_cover_the_call_and_its_qualified_callee_only() {
        let contents = "{\n    let _ = std.testing.fail(&\"stop\");\n}\n";

        let call = contents.find("fail(").expect("the fixture contains the call");
        let qualified = contents.find("std.").expect("the fixture contains the callee path");
        let statement = contents.find("let").expect("the fixture contains the statement");
        let end = call + "fail(&\"stop\")".len();

        assert!(super::anchors_fail_call(contents, call, end, "stop"));
        assert!(super::anchors_fail_call(contents, qualified, end, "stop"));
        assert!(!super::anchors_fail_call(contents, statement, end, "stop"));
        assert!(!super::anchors_fail_call(contents, call + 1, end, "stop"));
        assert!(!super::anchors_fail_call(contents, call, end - 1, "stop"));
        assert!(!super::anchors_fail_call(contents, call, end, "other"));
    }

    #[test]
    fn outcome_batch_uses_portable_plan_identities_and_exact_source_filters() {
        let request =
            super::outcome_batch_request().unwrap_or_else(|error| panic!("outcome batch must build: {error:?}"));

        assert_eq!(request.plans().len(), super::OUTCOME_CASES.len());

        for (plan, case) in request.plans().iter().zip(super::OUTCOME_CASES) {
            assert_eq!(plan.identity(), case.plan_identity);
            assert_eq!(plan.filters(), [case.test_identity]);
        }
    }
}
