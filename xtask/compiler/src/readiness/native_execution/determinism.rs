use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use bray_target::NativeTarget;

use super::core::native_output;

/// Compiler worker budgets and test runner jobs, each built twice from a clean output directory.
const WORKER_COUNTS: [&str; 3] = ["1", "2", "4"];
const REPEATS: usize = 2;
const STORAGE_INDEX: &str = ".bray/storage-index.json";

/// Observable results of one clean build and run of the determinism test product.
#[derive(Debug)]
struct ProductRun {
    /// The JSON build report with its structured diagnostics, without measured durations.
    diagnostics: serde_json::Value,
    /// The JSON test report, without measured durations.
    report: serde_json::Value,
    /// Every file below the build output root, by its relative path.
    artifacts: BTreeMap<String, Vec<u8>>,
}

/// Builds a multi-unit test product with warnings at several worker counts and repeatedly, and requires that its
/// diagnostics, emitted artifacts, and test output stay byte-identical.
pub(super) fn audit_deterministic_test_product(
    root: &Path,
    target: NativeTarget,
    runtime: &Path,
) -> Result<(), String> {
    let directory = native_output("bray-native-determinism-")?;
    let toolchain = directory.path().join("toolchain");
    let workspace = directory.path().join("workspace");

    crate::native_toolchain::assemble_from_bundles(
        target,
        runtime,
        &crate::runtime_artifact::standard_library_directory(root, target),
        &toolchain,
    )?;

    let mut runs = Vec::new();

    for workers in WORKER_COUNTS {
        for _ in 0..REPEATS {
            // A fresh copy at the same path keeps source locations equal and prevents retained-product reuse.
            if workspace.exists() {
                fs::remove_dir_all(&workspace)
                    .map_err(|error| xtask::workspace::io_error("remove", &workspace, error))?;
            }

            crate::native_toolchain::copy_directory(
                &root.join("xtask/fixtures/native-determinism"),
                &workspace,
            )?;

            runs.push((workers, run_product(&workspace, &toolchain, target, workers)?));
        }
    }

    let (baseline_workers, baseline) = &runs[0];

    require_complete_baseline(baseline)?;

    for (workers, run) in &runs[1..] {
        require_same_run(baseline, run).map_err(|difference| {
            format!(
                "determinism test product with {workers} workers differs from the run with {baseline_workers}: {difference}"
            )
        })?;
    }

    Ok(())
}

fn run_product(
    workspace: &Path,
    toolchain: &Path,
    target: NativeTarget,
    workers: &str,
) -> Result<ProductRun, String> {
    // A successful test report omits compiler warnings, so a build reports the diagnostics first.
    let diagnostics = run_json(
        workspace,
        toolchain,
        workers,
        &["build", "--target", target.as_str()],
    )?;

    let report = run_json(
        workspace,
        toolchain,
        workers,
        &["test", "--target", target.as_str(), "--product", "tests", "--jobs", workers],
    )?;

    let mut artifacts = BTreeMap::new();

    collect_files(&workspace.join("build"), "", &mut artifacts)?;

    // Storage bookkeeping records wall-clock use times for cache eviction, not emitted content.
    artifacts.remove(STORAGE_INDEX);

    Ok(ProductRun {
        diagnostics,
        report,
        artifacts,
    })
}

fn run_json(
    workspace: &Path,
    toolchain: &Path,
    workers: &str,
    arguments: &[&str],
) -> Result<serde_json::Value, String> {
    let operation = format!("running bray {} for the determinism fixture", arguments[0]);
    let mut command = Command::new(crate::native_toolchain::compiler_executable("bray"));

    command
        .current_dir(workspace)
        .arg("--workspace")
        .arg(workspace)
        .arg("--toolchain-root")
        .arg(toolchain)
        .args(["--cpu-count", workers, "--format", "json"])
        .args(arguments);

    let output = command
        .output()
        .map_err(|error| format!("{operation}: could not launch: {error}"))?;

    if !output.status.success() {
        return Err(xtask::command::failure(&operation, &output));
    }

    let mut report: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("{operation}: could not decode the report: {error}"))?;

    remove_durations(&mut report);

    Ok(report)
}

// Durations are measurements of the run rather than output of the tested program.
fn remove_durations(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(fields) => {
            fields.retain(|name, _| !name.starts_with("duration_"));
            fields.values_mut().for_each(remove_durations);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(remove_durations),
        _ => {}
    }
}

fn collect_files(
    directory: &Path,
    prefix: &str,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    let entries = fs::read_dir(directory)
        .map_err(|error| xtask::workspace::io_error("read", directory, error))?;

    for entry in entries {
        let entry = entry.map_err(|error| xtask::workspace::io_error("read", directory, error))?;
        let path = entry.path();
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());

        if path.is_dir() {
            collect_files(&path, &format!("{name}/"), files)?;
        } else {
            let bytes = fs::read(&path).map_err(|error| xtask::workspace::io_error("read", &path, error))?;

            files.insert(name, bytes);
        }
    }

    Ok(())
}

// Guards against a fixture that stops exercising diagnostics, artifacts, or several tests.
fn require_complete_baseline(run: &ProductRun) -> Result<(), String> {
    let passed = run.report["summary"]["passed"].as_u64();

    if passed != Some(8) || run.report["summary"]["failed"].as_u64() != Some(0) {
        return Err(format!(
            "determinism test product must pass its eight tests: {}",
            run.report["summary"]
        ));
    }

    let unused_imports = run.diagnostics["diagnostics"]
        .as_array()
        .map_or(0, |diagnostics| {
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic["kind"] == "binding_unused_using")
                .count()
        });

    if unused_imports < 2 {
        return Err(format!(
            "determinism test product must report unused imports in several units: {}",
            run.diagnostics
        ));
    }

    if run.artifacts.is_empty() {
        return Err("determinism test product must emit artifacts".to_owned());
    }

    Ok(())
}

fn require_same_run(expected: &ProductRun, actual: &ProductRun) -> Result<(), String> {
    if expected.diagnostics != actual.diagnostics {
        return Err(format!(
            "diagnostics differ:\n{}\n---\n{}",
            expected.diagnostics, actual.diagnostics
        ));
    }

    if expected.report != actual.report {
        return Err(format!(
            "test output differs:\n{}\n---\n{}",
            expected.report, actual.report
        ));
    }

    if !expected.artifacts.keys().eq(actual.artifacts.keys()) {
        return Err(format!(
            "artifact paths differ: {:?} and {:?}",
            expected.artifacts.keys().collect::<Vec<_>>(),
            actual.artifacts.keys().collect::<Vec<_>>()
        ));
    }

    for (path, bytes) in &expected.artifacts {
        if actual.artifacts.get(path) != Some(bytes) {
            return Err(format!(
                "artifact {path} differs{}",
                first_text_difference(bytes, &actual.artifacts[path])
            ));
        }
    }

    Ok(())
}

// Names the first differing line of a text artifact, which is enough to locate a scheduling-dependent order.
fn first_text_difference(expected: &[u8], actual: &[u8]) -> String {
    let (Ok(expected), Ok(actual)) = (std::str::from_utf8(expected), std::str::from_utf8(actual)) else {
        return String::new();
    };

    expected
        .lines()
        .zip(actual.lines())
        .find(|(expected, actual)| expected != actual)
        .map_or_else(String::new, |(expected, actual)| {
            format!(": {expected:?} became {actual:?}")
        })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{ProductRun, remove_durations, require_same_run};

    fn run(diagnostics: &[&str], tests: &[&str], artifact: &[u8]) -> ProductRun {
        let mut report = serde_json::json!({
            "products": [{
                "tests": tests
                    .iter()
                    .map(|identity| serde_json::json!({ "identity": identity, "duration_nanoseconds": 7 }))
                    .collect::<Vec<_>>(),
            }],
            "duration_milliseconds": 11,
        });

        remove_durations(&mut report);

        ProductRun {
            diagnostics: serde_json::json!({ "diagnostics": diagnostics }),
            report,
            artifacts: BTreeMap::from([("native/tests".to_owned(), artifact.to_vec())]),
        }
    }

    #[test]
    fn identical_runs_ignore_only_measured_durations() {
        let mut later = run(&["unused"], &["first", "second"], b"object");

        later.report["products"][0]["tests"][0] = serde_json::json!({ "identity": "first" });

        assert_eq!(
            require_same_run(&run(&["unused"], &["first", "second"], b"object"), &later),
            Ok(())
        );
    }

    #[test]
    fn scheduling_dependent_order_fails() {
        let expected = run(&["first", "second"], &["first", "second"], b"object");

        for (actual, difference) in [
            (run(&["second", "first"], &["first", "second"], b"object"), "diagnostics differ"),
            (run(&["first", "second"], &["second", "first"], b"object"), "test output differs"),
            (
                run(&["first", "second"], &["first", "second"], b"tcejbo"),
                "artifact native/tests differs: \"object\" became \"tcejbo\"",
            ),
        ] {
            let error = require_same_run(&expected, &actual).expect_err("scheduling order must be detected");

            assert!(error.starts_with(difference), "{error}");
        }
    }
}
