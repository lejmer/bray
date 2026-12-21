//! Rejects files of build systems other than Cargo.

use std::path::Path;

use crate::workspace;

const FILE_NAMES: &[&str] = &[
    "build",
    "build.bazel",
    "gnumakefile",
    "justfile",
    ".justfile",
    "makefile",
    "makefile.toml",
    "module.bazel",
    "workspace",
    "workspace.bazel",
];

pub(crate) fn check(root: &Path) -> Result<(), String> {
    let rejected = workspace::files(root)?
        .iter()
        .filter(|path| belongs_to_another_build_system(path))
        .map(|path| format!("{}: Cargo is the only build system. Add the task to `xtask`", path.display()))
        .collect::<Vec<_>>();

    if rejected.is_empty() {
        Ok(())
    } else {
        Err(rejected.join("\n"))
    }
}

/// Vendored projects keep the build files of their authors, but nothing here runs them.
fn belongs_to_another_build_system(path: &Path) -> bool {
    let is_vendored = path.components().any(|component| component.as_os_str() == "third-party");

    !is_vendored
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| FILE_NAMES.contains(&name.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::belongs_to_another_build_system;

    #[test]
    fn only_build_files_outside_vendored_sources_are_rejected() {
        for (path, rejected) in [
            ("Makefile", true),
            ("tools/probe/justfile", true),
            ("Makefile.toml", true),
            ("crates/bray/BUILD.bazel", true),
            ("WORKSPACE", true),
            ("crates/bray/build.rs", false),
            ("xtask/src/workspace.rs", false),
            ("crates/bray/third-party/ryu/BUILD.bazel", false),
        ] {
            assert_eq!(belongs_to_another_build_system(Path::new(path)), rejected, "{path}");
        }
    }
}
