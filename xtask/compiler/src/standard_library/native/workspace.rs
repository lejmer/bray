use std::fs;
use std::path::{Path, PathBuf};

use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};

use crate::standard_library::command::BuildError;

pub(super) const PACKAGE_IDENTITY: &str = "std";

pub(super) fn product_catalog(workspace: &Path, target: NativeTarget, product: &str) -> Result<PathBuf, BuildError> {
    product_output(workspace, target, product, TargetOutputKind::TestCatalog)
}

pub(super) fn product_output(
    workspace: &Path,
    target: NativeTarget,
    product: &str,
    kind: TargetOutputKind,
) -> Result<PathBuf, BuildError> {
    let destination = native_product_destination(workspace, target)?;

    let name = TargetOutputName::for_native(target.object_format(), kind)
        .file_name(product)
        .ok_or_else(|| BuildError::conformance("native test product", "invalid product name"))?;

    Ok(destination.directory().join(name))
}

fn native_product_destination(
    workspace: &Path,
    target: NativeTarget,
) -> Result<bray_emitter::ManagedFilesystemDestination, BuildError> {
    let directory =
        bray_emitter::ManagedOutputDirectory::try_new(format!("{}/release/{PACKAGE_IDENTITY}", target_name(target)))
            .ok_or_else(|| BuildError::conformance("native artifacts", "invalid output directory"))?;

    Ok(bray_emitter::ManagedFilesystemDestination::new(
        workspace.join("build"),
        directory,
    ))
}

pub(super) fn read_artifact(path: &Path) -> Result<Vec<u8>, BuildError> {
    fs::read(path).map_err(|error| BuildError::read(path, error))
}

fn copy_fixture(source: &Path, destination: &Path) -> Result<(), BuildError> {
    fs::create_dir_all(destination).map_err(|error| BuildError::write(destination, error))?;

    let mut entries = fs::read_dir(source)
        .map_err(|error| BuildError::read(source, error))?
        .map(|entry| entry.map_err(|error| BuildError::read(source, error)))
        .collect::<Result<Vec<_>, _>>()?;

    entries.sort_by_key(fs::DirEntry::file_name);

    for entry in entries {
        if entry.file_name() == "build" {
            continue;
        }

        let source = entry.path();
        let destination = destination.join(entry.file_name());

        if entry.file_type().map_err(|error| BuildError::read(&source, error))?.is_dir() {
            copy_fixture(&source, &destination)?;
        } else {
            fs::copy(&source, &destination).map_err(|error| BuildError::write(&destination, error))?;
        }
    }

    Ok(())
}

pub(super) fn copy_standard_library_workspace(root: &Path, destination: &Path) -> Result<(), BuildError> {
    fs::create_dir_all(destination).map_err(|error| BuildError::write(destination, error))?;

    let source = root.join("standard-library");
    let manifest = source.join("bray-workspace.json");
    let destination_manifest = destination.join("bray-workspace.json");

    fs::copy(&manifest, &destination_manifest).map_err(|error| BuildError::write(&destination_manifest, error))?;

    copy_fixture(&source.join("std"), &destination.join("std"))
}

pub(super) const fn target_name(target: NativeTarget) -> &'static str {
    match target {
        NativeTarget::X86_64LinuxGnu => "x86-64-linux",
        NativeTarget::Aarch64LinuxGnu => "aarch64-linux",
        NativeTarget::X86_64WindowsMsvc => "x86-64-windows",
        NativeTarget::Aarch64WindowsMsvc => "aarch64-windows",
        NativeTarget::X86_64MacOs => "x86-64-macos",
        NativeTarget::Aarch64MacOs => "aarch64-macos",
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use bray_target::NativeTarget;

    #[test]
    fn native_product_destination_matches_project_build_output() {
        let destination = super::native_product_destination(Path::new("workspace"), NativeTarget::X86_64WindowsMsvc)
            .unwrap_or_else(|error| panic!("native product destination must build: {error:?}"));

        assert_eq!(destination.root(), Path::new("workspace/build"));

        assert_eq!(
            destination
                .relative_directory()
                .unwrap_or_else(|| panic!("native product destination must be namespaced"))
                .as_str(),
            "x86-64-windows/release/std"
        );
    }
}
