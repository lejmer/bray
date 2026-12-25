use std::path::Path;
use std::process::Command;

use bray_target::NativeTarget;

use super::command::{CommandError, Package};

/// Runs the tests that the bootstrap package declares, which are written in Bray and reach its internals.
/// They run on a toolchain assembled from the bundles under test.
pub(super) fn run(package: &Package, target: NativeTarget, directory: &Path) -> Result<(), CommandError> {
    let root = xtask::workspace::root().map_err(CommandError::Workspace)?;

    crate::native_toolchain::build_compiler(&root).map_err(CommandError::PackageTests)?;

    let workspace = root.join("runtime");

    let graph = bray_project::load_project_graph(&workspace)
        .map_err(|error| CommandError::PackageTests(format!("could not load the runtime project: {error:?}")))?;

    let target_name = super::bootstrap::workspace_target_name(&graph, target).map_err(CommandError::PackageTests)?;
    let toolchain = directory.join("package-tests-toolchain");

    crate::native_toolchain::assemble_from_bundles(
        target,
        &package.metadata,
        &super::standard_library_directory(&root, target),
        &toolchain,
    )
    .map_err(CommandError::PackageTests)?;

    let mut command = Command::new(crate::native_toolchain::compiler_executable("bray"));

    command
        .current_dir(&root)
        .arg("--workspace")
        .arg(&workspace)
        .arg("--toolchain-root")
        .arg(&toolchain)
        .args([
            "test",
            "--package",
            super::bootstrap::BrayRuntimeComponent::Bootstrap.package(),
            "--product",
            "tests",
            "--target",
            target_name,
        ]);

    xtask::command::require_success(command, "running the tests of the runtime package")
        .map(|_| ())
        .map_err(CommandError::PackageTests)
}
