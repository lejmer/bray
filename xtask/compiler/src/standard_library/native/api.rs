use std::path::Path;

use bray_project::ProjectGraph;
use bray_target::NativeTarget;

use super::batch::{parse_batch_report, require_success, run_test_batch, test_batch_plan, test_batch_request};
use super::driver::source_inventory;
use super::workspace::{product_catalog, read_artifact};
use crate::native_test_report::{
    NativeOutcome, NativeStream, NativeTestBuildProvenance, NativeTestProductGeneration, NativeTestReport,
};
use crate::standard_library::command::BuildError;
use crate::standard_library::test_catalog::VerifiedTestCatalog;

const API_PRODUCT: &str = "api";

pub(super) fn audit_api(
    root: &Path,
    workspace: &Path,
    toolchain: &Path,
    target: NativeTarget,
    profile_output: Option<&Path>,
    graph: &ProjectGraph,
) -> Result<(), BuildError> {
    let source = source_inventory(root, graph, API_PRODUCT, target)?;

    let request = test_batch_request([
        test_batch_plan("startup-byte-buffer", ["byte_buffer_mutation"], 1, Some(1000))?,
        test_batch_plan(
            "startup-output-lock",
            ["repeated_standard_output_locks_are_released"],
            1,
            Some(1000),
        )?,
        test_batch_plan("api-sequential", std::iter::empty::<&str>(), 1, Some(5000))?,
        test_batch_plan("api-parallel", std::iter::empty::<&str>(), 2, Some(5000))?,
        test_batch_plan("api-filtered", ["standard_output"], 2, Some(1000))?,
        test_batch_plan("concurrency-model", ["concurrency_model_"], 2, Some(5000))?,
    ])?;

    let output = run_test_batch(
        root,
        workspace,
        toolchain,
        target,
        API_PRODUCT,
        &request,
        profile_output,
        "api",
        false,
    )?;

    require_success("native API batch", &output)?;

    let batch = parse_batch_report("native API batch", &output, &request)?;
    let catalog_path = product_catalog(workspace, target, API_PRODUCT)?;
    let catalog = source.verify(&read_artifact(&catalog_path)?)?;

    for plan in request.plans() {
        let report = batch.report(plan.identity())?;
        let selected = api_selection(&catalog, plan.identity())?;

        catalog.require_report(plan.identity(), report, &selected)?;
        validate_api_report(plan.identity(), report)?;
    }

    audit_no_build_rerun(root, workspace, toolchain, target, &catalog, &batch.build.products)
}

pub(in crate::standard_library) fn api_selection<'catalog>(
    catalog: &'catalog VerifiedTestCatalog,
    plan: &str,
) -> Result<Vec<&'catalog str>, BuildError> {
    let declarations: &[&str] = match plan {
        "api-sequential" | "api-parallel" => {
            return Ok(catalog.identities().iter().map(String::as_str).collect());
        }
        "startup-byte-buffer" | "no-build" => &["bray.standard_library_tests.bytes.byte_buffer_mutation"],
        "startup-output-lock" => &["bray.standard_library_tests.lifecycle.repeated_standard_output_locks_are_released"],
        "api-filtered" => &[
            "bray.standard_library_tests.io_async.asynchronous_standard_output_is_captured",
            "bray.standard_library_tests.io_print.standard_output_is_captured",
            "bray.standard_library_tests.lifecycle.repeated_standard_output_locks_are_released",
        ],
        "concurrency-model" => &[
            "bray.standard_library_tests.atomic.concurrency_model_atomic_operations_preserve_observed_values",
            "bray.standard_library_tests.atomic.concurrency_model_atomic_wait_observes_notification",
            "bray.standard_library_tests.channel.concurrency_model_receiver_close_resolves_buffered_messages",
            "bray.standard_library_tests.channel.concurrency_model_channel_capacity_overflow_is_recoverable",
            "bray.standard_library_tests.sync.concurrency_model_failed_once_initialization_can_be_retried",
            "bray.standard_library_tests.sync.concurrency_model_reader_writer_lock_admits_a_pending_writer_before_later_readers",
            "bray.standard_library_tests.thread.concurrency_model_native_thread_identity_and_exact_thread_cleanup_are_observable",
        ],
        _ => panic!("validated API request must name a known plan: {plan}"),
    };

    catalog.focused(declarations)
}

fn audit_no_build_rerun(
    root: &Path,
    workspace: &Path,
    toolchain: &Path,
    target: NativeTarget,
    catalog: &VerifiedTestCatalog,
    original: &[NativeTestProductGeneration],
) -> Result<(), BuildError> {
    let request = test_batch_request([test_batch_plan(
        "no-build",
        ["byte_buffer_mutation"],
        1,
        Some(1000),
    )?])?;

    let output = run_test_batch(
        root,
        workspace,
        toolchain,
        target,
        API_PRODUCT,
        &request,
        None,
        "no-build",
        true,
    )?;

    require_success("native no-build rerun", &output)?;

    let batch = parse_batch_report("native no-build rerun", &output, &request)?;

    require_no_build_provenance(&batch.build, original)?;

    let report = batch.report("no-build")?;

    catalog.require_report("no-build", report, &api_selection(catalog, "no-build")?)?;

    validate_api_report("no-build", report)
}

fn require_no_build_provenance(
    build: &NativeTestBuildProvenance,
    original: &[NativeTestProductGeneration],
) -> Result<(), BuildError> {
    if !build.reused
        || build.compilation
        || build.emission
        || build.linking
        || build.products.len() != 1
        || original.len() != 1
        || build.products[0].product != original[0].product
        || build.products[0].generation != original[0].generation
    {
        return Err(BuildError::conformance(
            "native no-build rerun",
            format!("expected one fully reused retained generation {original:?}, actual {build:?}"),
        ));
    }

    Ok(())
}

fn validate_api_report(plan: &str, report: &NativeTestReport) -> Result<(), BuildError> {
    let tests = &report.products[0].tests;

    if let Some(test) = tests.iter().find(|test| !matches!(test.outcome, NativeOutcome::Passed)) {
        return Err(BuildError::conformance(
            "native execution",
            format!("{} did not pass: {:?}", test.identity, test.outcome),
        ));
    }

    for test in tests {
        let (expected_output, expected_error) = if test.identity
            == "std/api::bray.standard_library_tests.io_async.asynchronous_standard_output_is_captured"
        {
            (b"captured-async-output".as_slice(), &[][..])
        } else if test.identity
            == "std/api::bray.standard_library_tests.lifecycle.repeated_standard_output_locks_are_released"
        {
            (b"first-lock|second-lock".as_slice(), &[][..])
        } else if test.identity == "std/api::bray.standard_library_tests.io_print.standard_output_is_captured" {
            (b"captured-standard-output".as_slice(), &[][..])
        } else if test.identity == "std/api::bray.standard_library_tests.io_print.standard_error_is_captured" {
            (&[][..], b"captured-standard-error".as_slice())
        } else {
            (&[][..], &[][..])
        };

        require_stream(plan, &test.identity, "stdout", &test.stdout, expected_output)?;

        match cleanup_reports(&test.identity) {
            0 => require_stream(plan, &test.identity, "stderr", &test.stderr, expected_error)?,
            reports => require_cleanup_reports(plan, &test.identity, &test.stderr, reports)?,
        }
    }

    Ok(())
}

/// Returns how many finalizers of a test return an error that no code receives. The runtime reports each one on the
/// test's standard error.
fn cleanup_reports(identity: &str) -> usize {
    match identity {
        // The file's finalizer can't close the protected handle either.
        "std/api::bray.standard_library_tests.filesystem.failed_file_close_returns_the_error_and_consumes_the_file"
        | "std/api::bray.standard_library_tests.sync.cancelled_changes_interrupt_a_mutex"
        | "std/api::bray.standard_library_tests.sync.unfinished_changes_interrupt_a_reader_writer_lock_until_its_repair" => {
            1
        }
        "std/api::bray.standard_library_tests.sync.unfinished_changes_interrupt_a_mutex_until_its_repair" => 2,
        _ => 0,
    }
}

fn require_cleanup_reports(
    plan: &str,
    identity: &str,
    stream: &NativeStream,
    reports: usize,
) -> Result<(), BuildError> {
    let written = std::str::from_utf8(&stream.bytes).unwrap_or_default();

    if written.lines().count() == reports && written.lines().all(|line| line.starts_with("cleanup_error type=")) {
        return require_stream(plan, identity, "stderr", stream, &stream.bytes);
    }

    Err(BuildError::conformance(
        "native capture",
        format!(
            "the {plan} plan test {identity} must write {reports} cleanup report lines to stderr, actual bytes {}",
            bytes_preview(&stream.bytes),
        ),
    ))
}

pub(super) fn require_stream(
    plan: &str,
    identity: &str,
    name: &str,
    stream: &NativeStream,
    expected: &[u8],
) -> Result<(), BuildError> {
    if !stream.captured_exactly(expected) {
        return Err(BuildError::conformance(
            "native capture",
            format!(
                "the {plan} plan test {identity} produced an invalid {name} stream, expected bytes {}, actual policy {:?}, bytes {}, truncated {}, discarded byte count {}, failure {:?}",
                bytes_preview(expected),
                stream.policy,
                bytes_preview(&stream.bytes),
                stream.truncated,
                stream.discarded_byte_count,
                stream.failure,
            ),
        ));
    }

    Ok(())
}

fn bytes_preview(bytes: &[u8]) -> String {
    const MAXIMUM_PREVIEW_LENGTH: usize = 64;

    if bytes.len() <= MAXIMUM_PREVIEW_LENGTH {
        return format!("{bytes:?}");
    }

    format!(
        "{:?} followed by {} more bytes",
        &bytes[..MAXIMUM_PREVIEW_LENGTH],
        bytes.len() - MAXIMUM_PREVIEW_LENGTH,
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn no_build_must_reuse_the_original_product_generation() {
        let generation = |identity: &str| super::NativeTestProductGeneration {
            product: "std/api".to_owned(),
            generation: identity.to_owned(),
        };

        let original = [generation("original")];

        let mut build = super::NativeTestBuildProvenance {
            reused: true,
            compilation: false,
            emission: false,
            linking: false,
            products: vec![generation("original")],
        };

        assert!(super::require_no_build_provenance(&build, &original).is_ok());
        build.products[0].generation = "substituted".to_owned();
        assert!(super::require_no_build_provenance(&build, &original).is_err());
        build.products[0].generation = "original".to_owned();
        build.compilation = true;
        assert!(super::require_no_build_provenance(&build, &original).is_err());
    }
}
