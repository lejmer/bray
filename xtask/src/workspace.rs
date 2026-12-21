use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub use bray_llvm_toolchain::workspace_root as root;

/// Creates a private directory beneath the repository's `target/test-tmp` for test outputs.
///
/// Test outputs, including built fixture executables, must stay inside the repository.
pub fn test_directory(prefix: &str) -> std::io::Result<tempfile::TempDir> {
    private_directory(&repository().join("target/test-tmp"), prefix)
}

/// Creates a private build directory beneath the Cargo target directory.
///
/// Repository tooling keeps intermediate files in its build tree, never in system temporary storage.
pub fn scratch_directory(prefix: &str) -> std::io::Result<tempfile::TempDir> {
    private_directory(&cargo_target(repository()).join("xtask-tmp"), prefix)
}

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask must live directly beneath the repository root")
}

fn private_directory(parent: &Path, prefix: &str) -> std::io::Result<tempfile::TempDir> {
    std::fs::create_dir_all(parent)?;

    tempfile::Builder::new().prefix(prefix).tempdir_in(parent)
}

/// Creates a private test directory beneath the repository's `target/test-tmp`.
pub fn temporary_directory() -> tempfile::TempDir {
    test_directory(".tmp").expect("test temporary directory must be created")
}

/// Names the Cargo profile that built the running task executable.
///
/// Tasks build the compiler tools in this profile, so they reuse the compiler libraries that the task build already
/// compiled.
pub fn task_profile() -> String {
    let directory = task_directory();

    let name = directory.file_name().and_then(|name| name.to_str()).unwrap_or_else(|| {
        panic!(
            "task executable directory {} must be a Cargo profile directory",
            directory.display()
        )
    });

    // Cargo places the `dev` profile's executables in `debug`.
    if name == "debug" {
        "dev"
    } else {
        name
    }
    .to_owned()
}

/// Returns the Cargo profile directory that holds the running task executable.
pub fn task_directory() -> PathBuf {
    let executable = std::env::current_exe().expect("the running task executable must have a known path");

    executable
        .parent()
        .expect("the task executable must live in a Cargo profile directory")
        .to_path_buf()
}

/// Returns the Cargo target directory for the workspace at `root`.
pub fn cargo_target(root: &Path) -> PathBuf {
    cargo_target_from(root, std::env::var_os("CARGO_TARGET_DIR"))
}

fn cargo_target_from(root: &Path, configured: Option<OsString>) -> PathBuf {
    let Some(configured) = configured.filter(|value| !value.is_empty()) else {
        return root.join("target");
    };

    let configured = PathBuf::from(configured);

    if configured.is_absolute() {
        return configured;
    }

    root.join(configured)
}

/// Describes a failed filesystem action on `path`.
pub fn io_error(action: &str, path: &Path, error: std::io::Error) -> String {
    format!("failed to {action} {}: {error}", path.display())
}

/// Returns the manifest of the workspace at `root`, the manifests of its members, and the separate `fuzz` manifest.
pub fn cargo_manifests(root: &Path) -> Result<Vec<PathBuf>, String> {
    let workspace = root.join("Cargo.toml");

    let source = std::fs::read_to_string(&workspace).map_err(|error| io_error("read", &workspace, error))?;

    let members = source
        .split_once("members = [")
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(members, _)| members)
        .ok_or_else(|| format!("{} lists no workspace members", workspace.display()))?;

    let members = members.split('"').skip(1).step_by(2).chain(["fuzz"]);

    Ok(std::iter::once(workspace.clone())
        .chain(members.map(|member| root.join(member).join("Cargo.toml")))
        .collect())
}

/// Returns the paths, relative to `root`, of the files that Git tracks and of the new files that it does not ignore.
pub fn files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let output = std::process::Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(root)
        .output()
        .map_err(|error| format!("could not start git: {error}"))?;

    if !output.status.success() {
        return Err(format!("git ls-files failed: {}", String::from_utf8_lossy(&output.stderr)));
    }

    let paths = String::from_utf8(output.stdout).map_err(|error| format!("a path is not valid UTF-8: {error}"))?;

    // Git also lists a tracked file that the working tree has deleted.
    Ok(paths
        .split_terminator('\0')
        .map(PathBuf::from)
        .filter(|path| root.join(path).is_file())
        .collect())
}

/// Appends every Rust source file beneath `directory` to `files`.
pub fn collect_rust_files(directory: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        std::fs::read_dir(directory).map_err(|error| format!("could not read {}: {error}", directory.display()))?;

    for entry in entries {
        let entry = entry.map_err(|error| format!("could not read directory entry: {error}"))?;
        let path = entry.path();

        if path.is_dir() {
            collect_rust_files(&path, files)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    use super::cargo_target_from;

    #[test]
    fn cargo_target_uses_the_workspace_default_without_an_override() {
        assert_eq!(
            cargo_target_from(Path::new("workspace"), None),
            Path::new("workspace").join("target")
        );
    }

    #[test]
    fn cargo_target_resolves_relative_overrides_from_the_workspace() {
        assert_eq!(
            cargo_target_from(Path::new("workspace"), Some(OsString::from("artifacts/cargo")),),
            Path::new("workspace").join("artifacts/cargo")
        );
    }

    #[test]
    fn cargo_target_preserves_absolute_overrides() {
        let absolute = Path::new(env!("CARGO_MANIFEST_DIR")).join("bray-cargo-target");

        assert_eq!(
            cargo_target_from(Path::new("workspace"), Some(absolute.clone().into_os_string())),
            absolute
        );
    }
}
