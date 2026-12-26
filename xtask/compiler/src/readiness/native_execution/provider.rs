use std::path::{Path, PathBuf};

use bray_target::TargetOutputKind;

use super::core::NativeAuditTarget;
use super::static_storage::{build_library, compile_fixture, shared_library_path};

const LIFETIME: &str = "xtask/fixtures/native-execution/provider-lifetime.bray";
const IMPORTED: &str = "xtask/fixtures/native-execution/provider-imported.bray";
const START: &str = "xtask/fixtures/native-execution/provider-start.bray";

pub(super) fn audit(native: NativeAuditTarget<'_>) -> Result<(), String> {
    let library = super::core::native_output("bray-native-provider-library-")?;
    let host = super::core::native_output("bray-native-provider-host-")?;

    build_library(native, library.path(), "shared-library", None, &[LIFETIME])?;

    let (first, second) = copy_twice(native, library.path(), host.path())?;

    let lifetime = compile_fixture(
        native,
        host.path(),
        "xtask/fixtures/native-execution/provider-lifetime-host.c",
        TargetOutputKind::Executable,
    )?;

    let formation = compile_fixture(
        native,
        host.path(),
        "xtask/fixtures/native-execution/provider-formation-host.c",
        TargetOutputKind::Executable,
    )?;

    let domain = compile_fixture(
        native,
        host.path(),
        "xtask/fixtures/native-execution/provider-domain-image.c",
        TargetOutputKind::SharedLibrary,
    )?;

    execute(
        subprocess::Exec::cmd(&lifetime).arg(&first).arg(&second),
        "provider lifetime and denied terminal allocation",
    )?;

    execute(
        subprocess::Exec::cmd(&formation).arg(&first).arg(&second).arg(&domain),
        "provider formation and retirement races",
    )?;

    audit_start(native)?;

    let archive = super::core::native_output("bray-native-provider-archive-")?;
    let imported = super::core::native_output("bray-native-provider-imported-")?;

    build_library(native, archive.path(), "static-library", None, &[LIFETIME])?;

    build_library(native, imported.path(), "shared-library", Some(archive.path()), &[IMPORTED])?;

    let image = shared_library_path(imported.path(), native.target)?;

    execute(
        subprocess::Exec::cmd(&lifetime).arg(image.path()).args([
            "bray_imported_provider_report",
            "bray_imported_provider_abnormal_report",
            "bray_imported_provider_state",
        ]),
        "imported MIR provider ownership",
    )?;

    execute(
        subprocess::Exec::cmd(&lifetime).arg(image.path()).args([
            "bray_archive_provider_report",
            "bray_archive_provider_abnormal_report",
            "bray_imported_provider_state",
        ]),
        "native archive provider ownership",
    )
}

/// Checks that each loaded image records the process state at its first entry.
fn audit_start(native: NativeAuditTarget<'_>) -> Result<(), String> {
    let library = super::core::native_output("bray-native-provider-start-library-")?;
    let host = super::core::native_output("bray-native-provider-start-host-")?;

    build_library(native, library.path(), "shared-library", None, &[START])?;

    let (first, second) = copy_twice(native, library.path(), host.path())?;

    let executable = compile_fixture(
        native,
        host.path(),
        "xtask/fixtures/native-execution/provider-start-host.c",
        TargetOutputKind::Executable,
    )?;

    execute(
        subprocess::Exec::cmd(&executable).cwd(host.path()).arg(&first).arg(&second),
        "process state of loaded images",
    )
}

/// Copies the shared image of the library so that the host can load it as two independent images.
fn copy_twice(native: NativeAuditTarget<'_>, library: &Path, host: &Path) -> Result<(PathBuf, PathBuf), String> {
    let image = shared_library_path(library, native.target)?;
    let name = image.path().file_name().expect("shared image has a file name");
    let first = host.join(name);
    let second = host.join(format!("second-{}", name.to_string_lossy()));

    for copy in [&first, &second] {
        std::fs::copy(image.path(), copy).map_err(|error| format!("could not copy provider image: {error}"))?;
    }

    Ok((first, second))
}

fn execute(command: subprocess::Exec, name: &str) -> Result<(), String> {
    xtask::validation_process::success(command, xtask::validation_process::TIMEOUT)
        .map(|_| ())
        .map_err(|error| format!("executing {name}: {error}"))
}
