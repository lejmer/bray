use std::path::PathBuf;
use std::process::Command;

use bray_llvm_toolchain::workspace_root;

pub(crate) fn root() -> PathBuf {
    workspace_root().expect("documentation tests must run in a Bray workspace")
}

/// Returns the repository-relative paths of the files that Git tracks and that match `pathspec`, with `/` separators.
pub(crate) fn tracked_files(pathspec: &str) -> Vec<String> {
    let output = Command::new("git")
        .args(["ls-files", "-z", "--", pathspec])
        .current_dir(root())
        .output()
        .unwrap_or_else(|error| panic!("documentation tests must be able to run git: {error}"));

    assert!(
        output.status.success(),
        "git ls-files failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    String::from_utf8(output.stdout)
        .expect("tracked paths must be UTF-8")
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect()
}
