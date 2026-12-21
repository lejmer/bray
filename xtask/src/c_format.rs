//! Formats C and C++ sources with the clang-format release of the pinned LLVM version.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::workspace;

const EXTENSIONS: &[&str] = &["c", "cc", "cpp", "cxx", "h", "hh", "hpp", "hxx"];

/// Formats the sources, or reports the ones that need formatting when `check_only` is set. `.clang-format` holds the
/// style, and `.clang-format-ignore` lists vendored and generated sources.
pub(crate) fn run(root: &Path, check_only: bool) -> Result<(), String> {
    let program = pinned_program(root)?;

    let sources = workspace::files(root)?.into_iter().filter(|path| is_source(path));

    let mode: &[&str] = if check_only {
        &["--dry-run", "--Werror"]
    } else {
        &["-i"]
    };

    let status = Command::new(&program)
        .current_dir(root)
        .args(mode)
        .arg("--style=file")
        .args(sources)
        .status()
        .map_err(|error| start_error(&program, &error))?;

    if status.success() {
        Ok(())
    } else if check_only {
        Err("clang-format rejected C sources. Run `cargo xtask style` to format them".to_owned())
    } else {
        Err(format!("clang-format failed with status {status}"))
    }
}

fn is_source(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| EXTENSIONS.contains(&extension))
}

/// Returns the clang-format of the LLVM installation, or the one on `PATH`. Another version can format differently, so
/// it must be the pinned one.
fn pinned_program(root: &Path) -> Result<PathBuf, String> {
    let installed = bray_llvm_toolchain::tool_path(root, "clang-format");

    let program = if installed.is_file() {
        installed
    } else {
        PathBuf::from("clang-format")
    };

    let pinned = bray_llvm_toolchain::pinned_version();

    let output = Command::new(&program)
        .arg("--version")
        .output()
        .map_err(|error| format!("{}\n{}", start_error(&program, &error), installation_help(&pinned)))?;

    let version = String::from_utf8_lossy(&output.stdout);

    if version.split_whitespace().any(|word| word == pinned) {
        Ok(program)
    } else {
        Err(format!(
            "{} is `{}`, but this repository uses version {pinned}\n{}",
            program.display(),
            version.trim(),
            installation_help(&pinned)
        ))
    }
}

fn start_error(program: &Path, error: &std::io::Error) -> String {
    format!("could not start {}: {error}", program.display())
}

fn installation_help(version: &str) -> String {
    format!("Install LLVM with `cargo llvm fetch`, or only clang-format with `pipx install clang-format=={version}`")
}
