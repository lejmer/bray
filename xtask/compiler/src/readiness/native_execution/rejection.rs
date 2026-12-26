use std::path::Path;
use std::process::Command;

use bray_diagnostics::DiagnosticKind;
use bray_target::NativeTarget;

use super::core::{NativeAuditTarget, fixture_build_command, native_output, output_contains};

const INVALID_MEMORY_FIXTURE: &str = "xtask/fixtures/native-execution/memory-invalid-obligation.bray";
const MISSING_SYMBOL_VERSION_FIXTURE: &str = "xtask/fixtures/native-execution/missing-symbol-version.bray";
const THREAD_BORROW_CONFLICT_FIXTURE: &str = "xtask/fixtures/native-execution/native-thread-borrow-conflict.bray";
const THREAD_BORROW_ESCAPE_FIXTURE: &str = "xtask/fixtures/native-execution/native-thread-borrow-escape.bray";

pub(super) fn audit_rejections(root: &Path, target: NativeTarget, standard_library: &Path) -> Result<(), String> {
    expect_rejection(
        root,
        target,
        None,
        INVALID_MEMORY_FIXTURE,
        DiagnosticKind::CheckingTrustedObligationNotProven,
        "_ = trusted core.memory.read<Token>(pointer)",
        "invalid memory obligations",
    )?;

    expect_rejection(
        root,
        target,
        Some(standard_library),
        THREAD_BORROW_CONFLICT_FIXTURE,
        DiagnosticKind::CheckingConflictingBorrow,
        "value = 2",
        "a write conflicting with native-thread state",
    )?;

    expect_rejection(
        root,
        target,
        Some(standard_library),
        THREAD_BORROW_ESCAPE_FIXTURE,
        DiagnosticKind::CheckingEscapingStorageDependency,
        "return pending",
        "native-thread state escaping its source scope",
    )
}

/// Requires the linker to look for exactly the symbol version that an import names.
pub(super) fn audit_missing_symbol_version(native: NativeAuditTarget<'_>) -> Result<(), String> {
    if !native.target.profile().properties().native_symbols().versions() {
        return Ok(());
    }

    let output = native_output("bray-native-symbol-version-")?;
    let mut command = fixture_build_command(native, output.path());

    command
        .args(["--native-link-input", "c=dynamic"])
        .arg(native.root.join(MISSING_SYMBOL_VERSION_FIXTURE));

    let result = command
        .output()
        .map_err(|error| format!("could not build the missing symbol version fixture: {error}"))?;

    if result.status.success() || !output_contains(&result, "abs@BRAY_MISSING") {
        return Err(xtask::command::failure("linking a missing symbol version", &result));
    }

    Ok(())
}

fn expect_rejection(
    root: &Path,
    target: NativeTarget,
    standard_library: Option<&Path>,
    fixture: &str,
    diagnostic: DiagnosticKind,
    site: &str,
    description: &str,
) -> Result<(), String> {
    let compiler = crate::native_toolchain::compiler_executable("brayc");
    let fixture = root.join(fixture);

    let source = std::fs::read_to_string(&fixture)
        .map_err(|error| format!("could not read fixture for {description}: {error}"))?;

    let mut sites = source.match_indices(site);

    let Some((start, _)) = sites.next().filter(|_| sites.next().is_none()) else {
        return Err(format!("fixture for {description} must contain one diagnostic site"));
    };

    let mut command = Command::new(compiler);

    command.current_dir(root).args([
        "check",
        "--format",
        "json",
        "--product-kind",
        "executable",
        "--target",
        target.as_str(),
    ]);

    if let Some(standard_library) = standard_library {
        command.arg("--standard-library-root").arg(standard_library);
    }

    let output = command
        .arg(&fixture)
        .output()
        .map_err(|error| format!("could not check {description}: {error}"))?;

    if output.status.success() {
        return Err(format!("{description} unexpectedly passed checking"));
    }

    let report: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|error| {
        xtask::command::failure(&format!("reading diagnostics for {description}: {error}"), &output)
    })?;

    let mut errors = report["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|reported| reported["severity"] == "error")
        .peekable();

    if errors.peek().is_some()
        && errors.all(|reported| {
            let span = &reported["primary_span"];

            reported["code"].as_u64() == Some(u64::from(diagnostic.code().raw()))
                && span["source_origin"]["file_path"]
                    .as_str()
                    .is_some_and(|path| Path::new(path).file_name() == fixture.file_name())
                && span["start"].as_u64().is_some_and(|byte| byte < (start + site.len()) as u64)
                && span["end"].as_u64().is_some_and(|byte| byte > start as u64)
        })
    {
        Ok(())
    } else {
        Err(xtask::command::failure(&format!("checking {description}"), &output))
    }
}
