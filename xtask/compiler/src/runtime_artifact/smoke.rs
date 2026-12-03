use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use subprocess::Exec;

use bray_diagnostics::DiagnosticLlvmToolRole;
use bray_native_artifact::NativeUnitKind;
use bray_symbols::{NativeLinkKind, NativeLinkRequirement};
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};
use bray_tooling::llvm_tool_path;

use super::command::{CommandError, Package, PackageComponent, RuntimeArchiveKind};

const PANIC_REPORT_SOURCE: &str = include_str!("../../../fixtures/runtime-panic-report.rs");
const SMOKE_SOURCE: &str = include_str!("../../../fixtures/runtime-smoke.rs");
const SYNC_SMOKE_SOURCE: &str = include_str!("../../../fixtures/runtime-sync-smoke.rs");
const ALLOCATION_PROBE_SMOKE_SOURCE: &str = concat!(
    include_str!("../../../fixtures/runtime-allocation-probe.c"),
    include_str!("../../../fixtures/runtime-allocation-probe-smoke.c"),
);
const BOOTSTRAP_SMOKE_SOURCE: &str = concat!(
    include_str!("../../../fixtures/runtime-allocation-probe.c"),
    include_str!("../../../fixtures/runtime-bootstrap-smoke.c"),
    include_str!("../../../fixtures/runtime-worker-smoke.c"),
    include_str!("../../../fixtures/runtime-product-smoke.c"),
    include_str!("../../../fixtures/runtime-event-smoke.c"),
    include_str!("../../../fixtures/runtime-deadline-smoke.c"),
    include_str!("../../../fixtures/runtime-numeric-smoke.c"),
    include_str!("../../../fixtures/runtime-root-smoke.c"),
);

pub(super) fn smoke_test(
    package: &Package,
    target: NativeTarget,
    directory: &Path,
) -> Result<(), CommandError> {
    xtask::progress::message("Compiling the allocation probe smoke executable");

    let (executable, _) = compile_c_smoke(
        ALLOCATION_PROBE_SMOKE_SOURCE,
        "allocation-probe-smoke",
        &[],
        target,
        directory,
        &[],
        &[],
    )?;

    xtask::progress::message("Running the allocation probe smoke executable");

    let output = xtask::validation_process::success(
        Exec::cmd(&executable),
        xtask::validation_process::TIMEOUT,
    )
    .map_err(|error| CommandError::SmokeExecution {
        name: "allocation probe",
        error,
    })?;

    print!("{}", String::from_utf8_lossy(&output.stdout));

    let archives = component_archives(
        package,
        &[
            RuntimeArchiveKind::Bootstrap,
            RuntimeArchiveKind::Host,
            RuntimeArchiveKind::Callback,
            RuntimeArchiveKind::Scheduler,
            RuntimeArchiveKind::Cancellation,
            RuntimeArchiveKind::Event,
        ],
    )?;

    xtask::progress::message("Compiling the asynchronous runtime smoke executable");

    let executable = compile_smoke(
        SMOKE_SOURCE,
        "runtime-smoke",
        &archives,
        target,
        directory,
        None,
        &package.native_links,
    )?;

    xtask::progress::message("Running the asynchronous runtime smoke executable");

    let output = xtask::validation_process::success(
        Exec::cmd(&executable),
        xtask::validation_process::TIMEOUT,
    )
    .map_err(|error| CommandError::SmokeExecution {
        name: "asynchronous",
        error,
    })?;

    let stderr = String::from_utf8_lossy(&output.stderr);

    if !stderr.contains("cleanup_incident ordinal=0 ") {
        return Err(CommandError::CleanupReportMissing);
    }

    let map = directory.join("runtime-sync-smoke.map");

    let synchronous_archives = component_archives(
        package,
        &[
            RuntimeArchiveKind::Bootstrap,
            RuntimeArchiveKind::Host,
            RuntimeArchiveKind::Callback,
            RuntimeArchiveKind::Cancellation,
        ],
    )?;

    xtask::progress::message("Compiling the synchronous runtime smoke executable");

    let executable = compile_smoke(
        SYNC_SMOKE_SOURCE,
        "runtime-sync-smoke",
        &synchronous_archives,
        target,
        directory,
        Some(&map),
        &package.native_links,
    )?;

    xtask::progress::message("Running the synchronous runtime smoke executable");

    xtask::validation_process::success(Exec::cmd(&executable), xtask::validation_process::TIMEOUT)
        .map_err(|error| CommandError::SmokeExecution {
            name: "synchronous",
            error,
        })?;

    audit_synchronous_link_map(&map)?;

    xtask::progress::run("Running bootstrap smoke tests", || {
        smoke_test_bootstrap(package, target, directory)
    })?;

    xtask::progress::run("Running observation smoke tests", || {
        super::observation_smoke::smoke_test(package, target, directory)
    })?;

    xtask::progress::run("Running entry smoke tests", || {
        super::entry_smoke::smoke_test(package, target, directory)
    })?;

    xtask::progress::run("Running execution smoke tests", || {
        super::execution::smoke_test(package, target, directory)
    })?;

    xtask::progress::run("Running thread schedule smoke tests", || {
        super::schedule::smoke_test(package, target, directory)
    })?;

    xtask::progress::run("Running synchronous smoke tests", || {
        super::synchronous::smoke_test(package, target, directory)
    })?;

    Ok(())
}

pub(super) fn add_package_dependencies(
    package: &mut Package,
    target: NativeTarget,
    directory: &Path,
) -> Result<(), CommandError> {
    let standard_library = standard_library(target)?;

    let output = package
        .metadata
        .parent()
        .expect("runtime package must have an artifact directory");

    let owned = super::bootstrap::BrayRuntimeComponent::ALL
        .into_iter()
        .map(|component| {
            bray_package_interface::PackageArtifactInput::file(
                component.artifact_path(output, target, TargetOutputKind::PackageImplementation),
                None,
            )
            .load_implementation()
            .map_err(|error| {
                CommandError::Bootstrap(format!(
                    "foreign host owned package could not load: {error:?}"
                ))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let (inputs, links) = crate::native_package::standard_library_inputs(
        &owned,
        target,
        standard_library.path(),
        [],
        directory,
    )
    .map_err(CommandError::Bootstrap)?;

    let bundled = package
        .components
        .iter()
        .filter_map(|component| component.kind)
        .map(RuntimeArchiveKind::archive_stem)
        .collect::<std::collections::BTreeSet<_>>();

    package.native_links = links
        .into_iter()
        .filter(|link| !bundled.contains(link.name()))
        .collect();

    // An owned fallback provider links only beside its component's archive, because it may
    // reference that component's other units.
    let (owned, inputs): (Vec<_>, Vec<_>) =
        inputs.into_iter().partition(|input| input.owner.is_some());

    package.components.extend(owned.into_iter().map(|input| {
        let owner = input
            .owner
            .expect("partitioned input belongs to an owned component");

        PackageComponent {
            kind: Some(super::bootstrap::BrayRuntimeComponent::ALL[owner].archive_kind()),
            archive: input.path,
        }
    }));

    // Plain objects always link. One archive lets each smoke executable retain
    // only the dependency members its own runtime components reach. Fallback
    // providers stay plain objects because an archive index cannot select them,
    // and the linker discards their unreferenced definitions.
    let (objects, inputs): (Vec<_>, Vec<_>) = inputs
        .into_iter()
        .partition(|input| input.kind == NativeUnitKind::Object && !input.fallback);

    if !objects.is_empty() {
        let members = objects
            .iter()
            .map(|input| {
                fs::read(&input.path).map_err(|error| CommandError::read(&input.path, error))
            })
            .collect::<Result<Vec<_>, _>>()?;

        let archiver = llvm_tool_path(DiagnosticLlvmToolRole::Archiver)
            .map_err(CommandError::NativeCompilerToolUnavailable)?;

        let bytes = crate::native_archive::archive_bytes(&archiver, &members, "o")
            .map_err(CommandError::RuntimePartitionTool)?;

        let archive = directory.join(
            TargetOutputName::for_native(target.object_format(), TargetOutputKind::StaticLibrary)
                .file_name("bray_smoke_dependencies")
                .expect("smoke dependency library name is valid"),
        );

        fs::write(&archive, bytes).map_err(|error| CommandError::write(&archive, error))?;

        package.components.push(PackageComponent {
            kind: None,
            archive,
        });
    }

    package
        .components
        .extend(inputs.into_iter().map(|input| PackageComponent {
            kind: None,
            archive: input.path,
        }));

    Ok(())
}

fn smoke_test_bootstrap(
    package: &Package,
    target: NativeTarget,
    directory: &Path,
) -> Result<(), CommandError> {
    xtask::progress::message("Preparing the bootstrap smoke executable");

    let resident = resident_host_object(target, directory)?;
    let mut archives = component_archives(package, &[RuntimeArchiveKind::Bootstrap])?;

    archives.push(&resident);

    let numeric_vectors = super::numeric::vectors(directory)?;

    let (executable, map) = compile_c_smoke(
        BOOTSTRAP_SMOKE_SOURCE,
        "runtime-bootstrap-smoke",
        &archives,
        target,
        directory,
        &package.native_links,
        if target.object_format() == bray_target::ObjectFormat::Elf {
            &["-Wl,--wrap=pthread_create", "-Wl,--wrap=pthread_join"]
        } else {
            &[]
        },
    )?;

    xtask::progress::message("Running the bootstrap smoke executable");

    let output = xtask::validation_process::success(
        Exec::cmd(&executable).env("BRAY_NUMERIC_VECTORS", numeric_vectors),
        xtask::validation_process::TIMEOUT,
    )
    .map_err(|error| CommandError::SmokeExecution {
        name: "bootstrap",
        error,
    })?;

    let mut expected = (0..16385)
        .map(|index| b'a' + (index % 26) as u8)
        .collect::<Vec<_>>();

    expected.extend_from_slice(b"\nentry returned an error\n");
    expected.extend_from_slice(b"cleanup_incident ordinal=7 task=19 frame=");
    expected.extend_from_slice("05".repeat(32).as_bytes());
    expected.extend_from_slice(b" state=23\nassertion failed\n");

    if !output
        .stderr
        .windows(expected.len())
        .any(|bytes| bytes == expected)
    {
        return Err(CommandError::BootstrapSmokeOutput);
    }

    print!("{}", String::from_utf8_lossy(&output.stdout));

    audit_bootstrap_link_map(&map)
}

pub(super) fn resident_host_object(
    target: NativeTarget,
    directory: &Path,
) -> Result<PathBuf, CommandError> {
    let root = xtask::workspace::root().map_err(CommandError::Workspace)?;
    let object = directory.join("runtime-resident-host.o");

    let compiler =
        bray_tooling::llvm_tool_path(bray_diagnostics::DiagnosticLlvmToolRole::CompilerDriver)
            .map_err(CommandError::NativeCompilerToolUnavailable)?;

    let mut command = Command::new(compiler);

    command
        .arg(format!("--target={}", target.as_str()))
        .args(["-std=c11", "-O2", "-c"])
        .arg(root.join("xtask/fixtures/runtime-resident-host.c"))
        .arg("-o")
        .arg(&object);

    let status = command.status().map_err(CommandError::NativeCompiler)?;

    if !status.success() {
        return Err(CommandError::SmokeLinkFailed);
    }

    Ok(object)
}

pub(super) fn compile_c_smoke(
    source_text: &str,
    name: &str,
    archives: &[&Path],
    target: NativeTarget,
    directory: &Path,
    native_links: &[NativeLinkRequirement],
    linker_arguments: &[&str],
) -> Result<(PathBuf, PathBuf), CommandError> {
    let source = directory.join(format!("{name}.c"));
    let map = directory.join(format!("{name}.map"));

    let executable = directory.join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    });

    fs::write(&source, source_text).map_err(|error| CommandError::write(&source, error))?;

    let compiler =
        bray_tooling::llvm_tool_path(bray_diagnostics::DiagnosticLlvmToolRole::CompilerDriver)
            .map_err(CommandError::NativeCompilerToolUnavailable)?;

    let mut command = Command::new(compiler);

    command
        .arg(format!("--target={}", target.as_str()))
        .args(["-std=c11", "-O2", "-fuse-ld=lld"])
        .arg(&source)
        .args(archives)
        .args(linker_arguments);

    if target.object_format() == bray_target::ObjectFormat::Elf {
        command.arg("-static-libgcc");
    }

    for directory in archives
        .iter()
        .filter_map(|archive| archive.parent())
        .collect::<std::collections::BTreeSet<_>>()
    {
        command.arg("-L").arg(directory);
    }

    for link in native_links {
        if target.object_format() == bray_target::ObjectFormat::Coff
            && link.kind() == NativeLinkKind::System
            && link.name().eq_ignore_ascii_case("ucrt")
        {
            continue;
        }

        if target.object_format() == bray_target::ObjectFormat::Elf
            && link.kind() == NativeLinkKind::Static
        {
            command.arg(format!("-l:lib{}.a", link.name()));
            continue;
        }

        match link.kind() {
            NativeLinkKind::Framework => {
                command.arg("-framework").arg(link.name());
            }
            NativeLinkKind::Dynamic | NativeLinkKind::Static | NativeLinkKind::System => {
                command.arg(format!("-l{}", link.name()));
            }
        }
    }

    match target.object_format() {
        bray_target::ObjectFormat::Coff => {
            command
                .arg("-Xlinker")
                .arg(linker_map_argument(target, &map)?);
        }
        bray_target::ObjectFormat::Elf | bray_target::ObjectFormat::MachO => {
            command
                .arg("-pthread")
                .arg(linker_map_argument(target, &map)?);
        }
        bray_target::ObjectFormat::WebAssembly | bray_target::ObjectFormat::Xcoff => {
            return Err(CommandError::HostTarget);
        }
    }

    let status = command
        .arg("-o")
        .arg(&executable)
        .status()
        .map_err(CommandError::NativeCompiler)?;

    if !status.success() {
        return Err(CommandError::NativeSmokeLinkFailed(name.to_owned()));
    }

    Ok((executable, map))
}

fn compile_smoke(
    source_text: &str,
    name: &str,
    archives: &[&Path],
    target: NativeTarget,
    directory: &Path,
    map: Option<&Path>,
    native_links: &[NativeLinkRequirement],
) -> Result<PathBuf, CommandError> {
    let source = directory.join(format!("{name}.rs"));

    let executable = directory.join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    });

    let report = directory.join("panic_report.rs");

    fs::write(&report, PANIC_REPORT_SOURCE).map_err(|error| CommandError::write(&report, error))?;
    fs::write(&source, source_text).map_err(|error| CommandError::write(&source, error))?;

    let mut command = Command::new("rustc");
    let resident = resident_host_object(target, directory)?;

    command.args(["--edition", "2024", "--target", target.as_str()]);

    command
        .arg("-C")
        .arg(format!("link-arg={}", resident.display()));

    for archive in archives {
        let archive = archive.to_str().ok_or(CommandError::NonUtf8Path)?;

        command.arg("-C").arg(format!("link-arg={archive}"));
    }

    for directory in archives
        .iter()
        .filter_map(|archive| archive.parent())
        .collect::<std::collections::BTreeSet<_>>()
    {
        command
            .arg("-L")
            .arg(format!("native={}", directory.display()));
    }

    for link in native_links {
        command
            .arg("-l")
            .arg(crate::rust_native_link_argument(link));
    }

    if let Some(map) = map {
        command
            .arg("-C")
            .arg(format!("link-arg={}", linker_map_argument(target, map)?));
    }

    let status = command
        .arg("-o")
        .arg(&executable)
        .arg(&source)
        .status()
        .map_err(CommandError::Rustc)?;

    if !status.success() {
        return Err(CommandError::SmokeLinkFailed);
    }

    Ok(executable)
}

pub(super) fn component_archives<'package>(
    package: &'package Package,
    kinds: &[RuntimeArchiveKind],
) -> Result<Vec<&'package Path>, CommandError> {
    let mut archives = Vec::new();

    for kind in kinds {
        let selected = package
            .components
            .iter()
            .filter(|component| component.kind == Some(*kind))
            .map(|component| component.archive.as_path())
            .collect::<Vec<_>>();

        if selected.is_empty() {
            return Err(CommandError::MetadataContract);
        }

        archives.extend(selected);
    }

    archives.extend(
        package
            .components
            .iter()
            .filter(|component| component.kind.is_none())
            .map(|component| component.archive.as_path()),
    );

    // Components share identical staged units, which link once.
    let mut seen = std::collections::BTreeSet::new();

    archives.retain(|archive| seen.insert(*archive));

    Ok(archives)
}

fn linker_map_argument(target: NativeTarget, map: &Path) -> Result<String, CommandError> {
    let map = map.to_str().ok_or(CommandError::NonUtf8Path)?;

    Ok(match target.object_format() {
        bray_target::ObjectFormat::Coff => format!("/MAP:{map}"),
        bray_target::ObjectFormat::Elf => format!("-Wl,-Map={map}"),
        bray_target::ObjectFormat::MachO => format!("-Wl,-map,{map}"),
        bray_target::ObjectFormat::WebAssembly | bray_target::ObjectFormat::Xcoff => {
            return Err(CommandError::HostTarget);
        }
    })
}

fn audit_synchronous_link_map(map: &Path) -> Result<(), CommandError> {
    let contents = fs::read_to_string(map).map_err(|error| CommandError::read(map, error))?;
    let required = [bray_runtime_abi::symbols::SYNCHRONOUS_ROOT_EXECUTION_SYMBOL];

    let forbidden = [
        bray_runtime_abi::symbols::DEADLINE_CREATION_SYMBOL,
        bray_runtime_abi::symbols::DEADLINE_DISPATCH_SYMBOL,
        bray_runtime_interface::PlatformServiceRole::ClockMonotonicNow.native_symbol(),
        bray_runtime_abi::symbols::ROOT_EXECUTION_SYMBOL,
        bray_runtime_abi::symbols::TASK_ALLOCATION_SYMBOL,
        bray_runtime_abi::symbols::TASK_START_SYMBOL,
        bray_runtime_abi::symbols::WAKE_SYMBOL,
        bray_runtime_abi::symbols::TEST_ENTRY_SELECTION_SYMBOL,
        "bray_runtime_memory_allocation",
        "bray_runtime_string_scalar_count",
        "bray_runtime_character_scalar_value",
    ];

    audit_link_symbols(&contents, &required, &forbidden)
        .map_err(CommandError::SynchronousLinkMapBoundary)?;

    if contents.contains("blake3") {
        return Err(CommandError::SynchronousLinkMapBoundary(
            "retained blake3".to_owned(),
        ));
    }

    Ok(())
}

fn audit_bootstrap_link_map(map: &Path) -> Result<(), CommandError> {
    let contents = fs::read_to_string(map).map_err(|error| CommandError::read(map, error))?;

    let required = [
        bray_runtime_abi::symbols::DEADLINE_CREATION_SYMBOL,
        bray_runtime_abi::symbols::DEADLINE_REGISTRATION_SYMBOL,
        bray_runtime_abi::symbols::DEADLINE_DISPATCH_SYMBOL,
        bray_runtime_abi::symbols::DEADLINE_WITHDRAWAL_SYMBOL,
        bray_runtime_abi::symbols::EVENT_CREATION_SYMBOL,
        bray_runtime_abi::symbols::EVENT_REGISTRATION_SYMBOL,
        bray_runtime_abi::symbols::EVENT_SIGNAL_SYMBOL,
        bray_runtime_abi::symbols::EVENT_WITHDRAWAL_SYMBOL,
        bray_runtime_abi::symbols::EVENT_READINESS_SYMBOL,
        bray_runtime_abi::symbols::EVENT_RELEASE_SYMBOL,
        bray_runtime_abi::symbols::ACTIVATION_ENTRY_SYMBOL,
        bray_runtime_abi::symbols::ACTIVATION_COMPOSITION_SYMBOL,
        bray_runtime_abi::symbols::ACTIVATION_STEP_SYMBOL,
        bray_runtime_abi::symbols::ACTIVATION_DISPATCH_SYMBOL,
        bray_runtime_abi::symbols::FRAME_COMPLETION_MOVE_SYMBOL,
        // The root smoke admits Bray-owned async roots and composes awaited frames directly.
        bray_runtime_abi::symbols::ROOT_EXECUTION_SYMBOL,
        bray_runtime_abi::symbols::AWAITED_FRAME_COMPOSITION_SYMBOL,
        bray_runtime_abi::symbols::CLEANUP_STORAGE_ADMISSION_SYMBOL,
        bray_runtime_abi::symbols::CLEANUP_STORAGE_ACTIVATION_SYMBOL,
        bray_runtime_abi::symbols::CLEANUP_STORAGE_CLAIM_SYMBOL,
        bray_runtime_abi::symbols::CLEANUP_STORAGE_RELEASE_SYMBOL,
        bray_runtime_abi::symbols::RUNTIME_INITIALIZATION_SYMBOL,
        bray_runtime_abi::symbols::PANIC_REPORT_CONSTRUCTION_SYMBOL,
        bray_runtime_abi::symbols::PANIC_REPORTING_SYMBOL,
        bray_runtime_abi::symbols::STRUCTURED_SHUTDOWN_SYMBOL,
        bray_runtime_abi::symbols::THREAD_ATTACHMENT_ENTER_SYMBOL,
        bray_runtime_abi::symbols::THREAD_ATTACHMENT_LEAVE_SYMBOL,
        bray_runtime_abi::symbols::THREAD_ATTACHMENT_CLEANUP_SYMBOL,
        bray_runtime_abi::symbols::CURRENT_NATIVE_THREAD_IDENTITY_SYMBOL,
        bray_runtime_abi::symbols::PRODUCT_HOST_CONTROL_RUNTIME_SYMBOL,
        bray_runtime_abi::symbols::THREAD_ATTACHMENT_IDENTITY_SYMBOL,
        bray_runtime_abi::symbols::THREAD_STATIC_CLEANUP_REGISTRATION_SYMBOL,
        bray_runtime_interface::PlatformServiceRole::ThreadStorageCreate.native_symbol(),
        bray_runtime_interface::PlatformServiceRole::ThreadStorageLoad.native_symbol(),
        bray_runtime_interface::PlatformServiceRole::ThreadStorageStore.native_symbol(),
        bray_runtime_interface::PlatformServiceRole::ThreadStorageDestroy.native_symbol(),
    ];

    let forbidden = [
        bray_runtime_abi::symbols::SYNCHRONOUS_ROOT_EXECUTION_SYMBOL,
        bray_runtime_abi::symbols::FOREIGN_CALLBACK_EXECUTION_SYMBOL,
        bray_runtime_abi::symbols::PRODUCT_EXECUTION_PROVIDER_SYMBOL,
        bray_runtime_abi::symbols::TASK_ALLOCATION_SYMBOL,
        bray_runtime_abi::symbols::TASK_START_SYMBOL,
        bray_runtime_abi::symbols::WAKE_SYMBOL,
        bray_runtime_abi::symbols::TEST_ENTRY_SELECTION_SYMBOL,
        "bray_runtime_substrate_report_primary",
        "__rust_alloc",
        "__rust_dealloc",
        "rust_eh_personality",
    ];

    audit_link_symbols(&contents, &required, &forbidden)
        .map_err(CommandError::BootstrapLinkMapBoundary)?;

    for archive in [
        "bray_runtime_common",
        "bray_runtime_host",
        "bray_runtime_callback",
        "bray_runtime_scheduler",
        "bray_runtime_cancellation",
        "bray_runtime_event",
        "bray_runtime_test_host",
        "std",
    ] {
        if crate::link_map::contains_archive(&contents, archive) {
            return Err(CommandError::BootstrapLinkMapBoundary(format!(
                "retained {archive}"
            )));
        }
    }

    Ok(())
}

pub(super) fn audit_link_symbols(
    contents: &str,
    required: &[&str],
    forbidden: &[&str],
) -> Result<(), String> {
    if let Some(symbol) = required
        .iter()
        .find(|symbol| !crate::link_map::contains_symbol(contents, symbol))
    {
        return Err(format!("missing {symbol}"));
    }

    if let Some(symbol) = forbidden
        .iter()
        .find(|symbol| crate::link_map::contains_symbol(contents, symbol))
    {
        return Err(format!("retained {symbol}"));
    }

    Ok(())
}

pub(super) fn command_output(command: Exec, name: &'static str) -> Result<Output, CommandError> {
    xtask::validation_process::output(command, xtask::validation_process::TIMEOUT)
        .map_err(|error| CommandError::SmokeExecution { name, error })
}

pub(super) fn standard_library(
    target: NativeTarget,
) -> Result<bray_standard_library::StandardLibraryRoot, CommandError> {
    let root = xtask::workspace::root().map_err(CommandError::Workspace)?;
    let path = super::bootstrap::standard_library_directory(&root, target);

    Ok(bray_standard_library::StandardLibraryRoot::try_new(path)
        .expect("workspace target resolves an absolute standard-library bundle path"))
}

pub(super) fn native_links(package: &Package) -> Result<Vec<NativeLinkRequirement>, String> {
    let metadata = crate::native_toolchain::runtime_artifact_metadata(&package.metadata)?;

    let artifact = bray_tooling::load_runtime_artifact(
        &package.metadata,
        metadata.contract().target(),
        metadata.contract().abi_version(),
    )
    .map_err(|error| format!("could not load runtime native units: {error:?}"))?;

    Ok(artifact.native_indexes()[0]
        .index()
        .units()
        .iter()
        .flat_map(bray_native_artifact::NativeUnit::native_links)
        .chain(&package.native_links)
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>())
}
