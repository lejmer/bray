use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use bray_target::NativeTarget;

use super::core::native_output;

/// Compiler worker budgets and test runner jobs, each built twice from a clean output directory.
const WORKER_COUNTS: [&str; 3] = ["1", "2", "4"];
const REPEATS: usize = 2;

/// Observable results of one clean build and run of the determinism test product.
#[derive(Debug)]
struct ProductRun {
    /// Command output written to standard error.
    diagnostics: Vec<u8>,
    /// The JSON test report and its structured diagnostics, without measured durations.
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
    let mut command = Command::new(crate::native_toolchain::compiler_executable("bray"));

    command
        .current_dir(workspace)
        .arg("--workspace")
        .arg(workspace)
        .arg("--toolchain-root")
        .arg(toolchain)
        .args(["--cpu-count", workers, "--format", "json", "test"])
        .args(["--target", target.as_str(), "--product", "tests", "run"])
        .args(["--jobs", workers, "--timeout-ms", "10000"]);

    let output = command
        .output()
        .map_err(|error| format!("could not launch the determinism test product: {error}"))?;

    if !output.status.success() {
        return Err(xtask::command::failure(
            "running the determinism test product",
            &output,
        ));
    }

    let mut report: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("could not decode the determinism test report: {error}"))?;

    remove_durations(&mut report);

    let mut artifacts = BTreeMap::new();

    collect_files(&workspace.join("build"), "", &mut artifacts)?;

    Ok(ProductRun {
        diagnostics: output.stderr,
        report,
        artifacts,
    })
}

// Durations are measurements of the run rather than output of the tested program.
fn remove_durations(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(fields) => {
            fields.remove("duration_nanoseconds");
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

    let unused_imports = run.report["diagnostics"]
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
            run.report["diagnostics"]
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
            String::from_utf8_lossy(&expected.diagnostics),
            String::from_utf8_lossy(&actual.diagnostics)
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

    match expected
        .artifacts
        .iter()
        .find(|(path, bytes)| actual.artifacts.get(*path) != Some(*bytes))
    {
        Some((path, _)) => Err(format!("artifact {path} differs")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{ProductRun, remove_durations, require_same_run};

    fn run(diagnostics: &str, tests: &[&str], artifact: &[u8]) -> ProductRun {
        let mut report = serde_json::json!({
            "products": [{
                "tests": tests
                    .iter()
                    .map(|identity| serde_json::json!({ "identity": identity, "duration_nanoseconds": 7 }))
                    .collect::<Vec<_>>(),
            }],
            "duration_nanoseconds": 11,
        });

        remove_durations(&mut report);

        ProductRun {
            diagnostics: diagnostics.as_bytes().to_vec(),
            report,
            artifacts: BTreeMap::from([("native/tests".to_owned(), artifact.to_vec())]),
        }
    }

    #[test]
    fn identical_runs_ignore_only_measured_durations() {
        let mut later = run("warning: unused", &["first", "second"], b"object");

        later.report["products"][0]["tests"][0] = serde_json::json!({ "identity": "first" });

        assert_eq!(
            require_same_run(&run("warning: unused", &["first", "second"], b"object"), &later),
            Ok(())
        );
    }

    #[test]
    fn scheduling_dependent_order_fails() {
        let expected = run("a\nb\n", &["first", "second"], b"object");

        for (actual, difference) in [
            (run("b\na\n", &["first", "second"], b"object"), "diagnostics differ"),
            (run("a\nb\n", &["second", "first"], b"object"), "test output differs"),
            (run("a\nb\n", &["first", "second"], b"tcejbo"), "artifact native/tests differs"),
        ] {
            let error = require_same_run(&expected, &actual).expect_err("scheduling order must be detected");

            assert!(error.starts_with(difference), "{error}");
        }
    }
}
