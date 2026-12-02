use std::path::{Path, PathBuf};
use std::process::Command;

use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};

use super::core::{
    inspect_objects, llvm_tool, object_files, reject_evidence, require_equal_artifacts,
    require_evidence,
};
use super::fixtures::PRODUCT_NAME;
use super::repeatable::{RepeatableFixtureAudit, audit_repeatable_fixtures};

const STATIC_STORAGE_FIXTURE: &str = "xtask/fixtures/native-execution/static-storage.bray";
const STATIC_STORAGE_CONTRIBUTION: &str =
    "xtask/fixtures/native-execution/static-storage-contribution.bray";
const STATIC_CLEANUP_FAILURE: &str = "xtask/fixtures/native-execution/static-cleanup-failure.bray";
const STATIC_STORAGE_HOST: &str = "xtask/fixtures/native-execution/static-storage-host.c";
const STATIC_STORAGE_ARCHIVE_CONSUMER: &str =
    "xtask/fixtures/native-execution/static-storage-archive-consumer.bray";
const ARCHIVE_PACKAGE: &str = "fixture.storage";

pub(super) fn audit_static_storage(
    root: &Path,
    target: NativeTarget,
    runtime: &Path,
) -> Result<(), String> {
    audit_repeatable_fixtures(
        root,
        target,
        runtime,
        "bray-native-thread-static-cleanup-",
        RepeatableFixtureAudit::new(
            &["xtask/fixtures/native-execution/thread-static-cleanup.bray"],
            42,
            "dependency-ordered exact-thread cleanup",
            &["bray.static.host."],
        ).with_stdout("consumer\nprovider\n"),
    )?;

    audit_repeatable_fixtures(
        root,
        target,
        runtime,
        "bray-native-static-storage-",
        RepeatableFixtureAudit::new(
            &[STATIC_STORAGE_FIXTURE, STATIC_STORAGE_CONTRIBUTION],
            42,
            "Bray-owned static storage",
            &["bray.static.host."],
        ),
    )?;

    audit_repeatable_fixtures(
        root,
        target,
        runtime,
        "bray-native-static-cleanup-failure-",
        RepeatableFixtureAudit::new(
            &[STATIC_CLEANUP_FAILURE],
            1,
            "static cleanup failure after a successful root",
            &["bray.static.host."],
        ),
    )?;

    audit_repeatable_fixtures(
        root,
        target,
        runtime,
        "bray-native-static-cleanup-panics-",
        RepeatableFixtureAudit::new(
            &["xtask/fixtures/native-execution/static-cleanup-panics.bray"],
            1,
            "static cleanup panics preserve every owner and error payload",
            &["bray.static.host."],
        ),
    )?;

    super::provider::audit(root, target, runtime)?;
    audit_library_host(root, target, runtime, None)?;

    audit_archive_host(root, target, runtime)
}

fn audit_archive_host(root: &Path, target: NativeTarget, runtime: &Path) -> Result<(), String> {
    let output = super::core::native_output("bray-native-static-archive-")?;

    build_library(
        root,
        target,
        runtime,
        output.path(),
        "static-library",
        None,
        &[STATIC_STORAGE_FIXTURE, STATIC_STORAGE_CONTRIBUTION],
    )?;

    let report = inspect_objects(root, &object_files(output.path(), target)?)?;

    require_evidence(&report, &["bray.static.host."])?;

    // Reusable archives contribute storage to the final product formed by the compiler.
    // Exercise the same foreign host contract after loading those native contributions.
    audit_library_host(root, target, runtime, Some(output.path()))
}

fn audit_library_host(
    root: &Path,
    target: NativeTarget,
    runtime: &Path,
    dependency: Option<&Path>,
) -> Result<(), String> {
    let first = super::core::native_output("bray-native-static-library-first-")?;
    let second = super::core::native_output("bray-native-static-library-second-")?;

    build_library(
        root,
        target,
        runtime,
        first.path(),
        "shared-library",
        dependency,
        if dependency.is_some() {
            &[STATIC_STORAGE_ARCHIVE_CONSUMER]
        } else {
            &[STATIC_STORAGE_FIXTURE, STATIC_STORAGE_CONTRIBUTION]
        },
    )?;

    build_library(
        root,
        target,
        runtime,
        second.path(),
        "shared-library",
        dependency,
        if dependency.is_some() {
            &[STATIC_STORAGE_ARCHIVE_CONSUMER]
        } else {
            &[STATIC_STORAGE_FIXTURE, STATIC_STORAGE_CONTRIBUTION]
        },
    )?;

    let first_library = shared_library_path(first.path(), target)?;
    let second_library = shared_library_path(second.path(), target)?;
    let first_objects = object_files(first.path(), target)?;
    let second_objects = object_files(second.path(), target)?;

    require_equal_artifacts(&first_objects, &second_objects)?;

    let first_bytes = std::fs::read(&first_library)
        .map_err(|error| format!("could not read first static-host shared library: {error}"))?;

    let second_bytes = std::fs::read(&second_library)
        .map_err(|error| format!("could not read second static-host shared library: {error}"))?;

    if first_bytes != second_bytes {
        return Err("static-host shared libraries differ across repeated builds".to_owned());
    }

    let mut inspected_objects = first_objects;

    if let Some(dependency) = dependency {
        inspected_objects.extend(object_files(dependency, target)?);
    }

    let report = inspect_objects(root, &inspected_objects)?;

    require_evidence(
        &report,
        &[
            "bray.static.host.",
            bray_codegen::LINKED_PRODUCT_HOST_SYMBOL,
            "bray_product_host_control_",
            initialized_data_section(target),
            zero_data_section(target),
        ],
    )?;

    reject_evidence(
        &report,
        &[
            "SHARED_COUNTER",
            "THREAD_ANSWER",
            "GENERIC_VALUE",
            "ZERO_VALUE",
        ],
    )?;

    let control = report_symbol(&report, target, "bray_product_host_control_", None)?;

    let descriptor = bray_codegen::LINKED_PRODUCT_HOST_SYMBOL;

    let hidden_static = report_symbol(&report, target, "bray_static_", None)?;
    let loaded = super::core::native_output("bray-native-static-host-load-")?;
    let first_copy = loaded.path().join(shared_copy_name(target, "first")?);
    let second_copy = loaded.path().join(shared_copy_name(target, "second")?);

    std::fs::copy(&first_library, &first_copy)
        .map_err(|error| format!("could not copy first static-host library: {error}"))?;

    std::fs::copy(&first_library, &second_copy)
        .map_err(|error| format!("could not copy second static-host library: {error}"))?;

    let identities = thread_static_identities(
        dependency.unwrap_or(first.path()),
        if dependency.is_some() {
            ARCHIVE_PACKAGE
        } else {
            "command.line"
        },
    )?;

    let harness = compile_fixture(
        root,
        target,
        runtime,
        loaded.path(),
        STATIC_STORAGE_HOST,
        TargetOutputKind::Executable,
    )?;

    let command = subprocess::Exec::cmd(&harness)
        .args([&first_copy, &second_copy])
        .args([control, descriptor, hidden_static])
        .args(identities)
        .arg(if dependency.is_some() {
            "bray_archive_provider_probe_read"
        } else {
            "bray_provider_probe_read"
        });

    crate::validation_process::success(command, crate::validation_process::TIMEOUT)
        .map(|_| ())
        .map_err(|error| format!("executing the native static product host: {error}"))
}

fn thread_static_identities(output: &Path, package: &str) -> Result<[String; 2], String> {
    let artifact = published_library(
        output,
        package,
        bray_emitter::ArtifactKind::PackageImplementation,
    )?;

    let implementation = bray_package_interface::PackageArtifactInput::file(artifact.path(), None)
        .load_implementation()
        .map_err(|error| format!("could not load static fixture implementation: {error:?}"))?;

    let index = implementation
        .native_artifact()
        .map_err(|error| format!("could not load static fixture native index: {error:?}"))?
        .expect("published static fixture must have a native index");

    let mut entries = index
        .units()
        .iter()
        .flat_map(|unit| unit.statics())
        .filter(|entry| entry.duration() == bray_symbols::StaticStorageDuration::ExactThread)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();

    entries.sort_unstable_by_key(|entry| entry.order_key());

    // The fixture's ASYNC_THREAD_CLEANUP_PROBE precedes THREAD_ANSWER structurally.
    // The C host checks their initial values, lifetime isolation and cleanup behavior.
    let [cleanup, answer] = entries.as_slice() else {
        return Err("static fixture must own exactly two thread-local statics".to_owned());
    };

    Ok([
        bray_base::lowercase_hex(&answer.identity()),
        bray_base::lowercase_hex(&cleanup.identity()),
    ])
}

pub(super) fn build_library(
    root: &Path,
    target: NativeTarget,
    runtime: &Path,
    output: &Path,
    artifact: &str,
    dependency: Option<&Path>,
    sources: &[&str],
) -> Result<(), String> {
    let compiler = crate::native_toolchain::compiler_executable("brayc");
    let mut command = Command::new(compiler);

    command.current_dir(root).args([
        "build",
        "--product-kind",
        "library",
        "--product",
        PRODUCT_NAME,
        "--target",
        target.as_str(),
        "--artifact",
        artifact,
        "--inspect",
        "relocatable-object",
        "--runtime-artifact",
    ]);

    command.arg(runtime).args(["--output"]);
    command.arg(output);

    command
        .arg("--standard-library-root")
        .arg(crate::runtime_artifact::standard_library_directory(root, target));

    command.args([
        "--artifact",
        "package-interface",
        "--artifact",
        "package-implementation",
        "--artifact",
        "package-native-implementation",
    ]);

    if artifact == "static-library" {
        command.args(["--package", ARCHIVE_PACKAGE]);
    }

    if let Some(dependency) = dependency {
        command.args([
            "--dependency-product",
            &format!("{ARCHIVE_PACKAGE}/{PRODUCT_NAME}"),
        ]);

        for (argument, kind) in [
            (
                "--dependency-interface",
                bray_emitter::ArtifactKind::PackageInterface,
            ),
            (
                "--dependency-implementation",
                bray_emitter::ArtifactKind::PackageImplementation,
            ),
            (
                "--native-implementation",
                bray_emitter::ArtifactKind::PackageNativeImplementation,
            ),
        ] {
            command
                .arg(argument)
                .arg(published_library(dependency, ARCHIVE_PACKAGE, kind)?.path());
        }
    }

    command.args(sources.iter().map(|source| root.join(source)));

    crate::command::require_success(command, "building the native static-host library").map(|_| ())
}

pub(super) fn compile_fixture(
    root: &Path,
    target: NativeTarget,
    runtime: &Path,
    output: &Path,
    source: &str,
    kind: TargetOutputKind,
) -> Result<PathBuf, String> {
    let compiler = llvm_tool(
        root,
        bray_diagnostics::DiagnosticLlvmToolRole::CompilerDriver,
    );

    let executable = output.join(
        TargetOutputName::for_native(target.object_format(), kind)
            .file_name(
                Path::new(source)
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .expect("native fixture source has its valid executable stem"),
            )
            .ok_or_else(|| "native static-host executable name is invalid".to_owned())?,
    );

    let mut command = Command::new(compiler);

    // The driver compiles to scratch objects before linking. Keep them with the fixture outputs.
    for variable in ["TMP", "TEMP", "TMPDIR"] {
        command.env(variable, output);
    }

    let runtime_directory = runtime
        .parent()
        .expect("published runtime metadata has its package directory");

    let implementation_name = TargetOutputName::for_native(
        target.object_format(),
        TargetOutputKind::PackageImplementation,
    )
    .file_name("runtime")
    .expect("bootstrap implementation has its target artifact name");

    let implementation = bray_package_interface::PackageArtifactInput::file(
        runtime_directory.join(implementation_name),
        None,
    )
    .load_implementation()
    .map_err(|error| format!("could not load resident bootstrap implementation: {error:?}"))?;

    let standard_library = crate::workspace::cargo_target(root)
        .join("runtime-bootstrap-standard-library")
        .join(target.as_str());

    let (inputs, links) = crate::native_package::standard_library_inputs(
        &[implementation],
        target,
        &standard_library,
        [],
        output,
    )?;

    let archive =
        TargetOutputName::for_native(target.object_format(), TargetOutputKind::StaticLibrary)
            .file_name("bray_runtime_bootstrap")
            .expect("resident bootstrap archive has its target artifact name");

    command
        .arg(format!("--target={}", target.as_str()))
        .args(["-std=c11", "-O2", "-fuse-ld=lld"])
        .arg(root.join(source))
        .arg(runtime_directory.join(archive))
        .args(inputs.iter().map(|input| &input.path))
        .arg("-L")
        .arg(runtime_directory)
        .arg("-L")
        .arg(output)
        .arg("-o")
        .arg(&executable);

    match kind {
        TargetOutputKind::Executable => {
            command
                .arg(root.join("xtask/fixtures/native-execution/provider-host.c"))
                .arg(root.join("xtask/fixtures/runtime-resident-host.c"))
                .arg(root.join("xtask/fixtures/runtime-allocation-probe.c"));
        }
        TargetOutputKind::SharedLibrary => match target.object_format() {
            bray_target::ObjectFormat::Elf => {
                command.args(["-shared", "-fPIC", "-Wl,-Bsymbolic", "-Wl,-z,defs"]);
            }
            bray_target::ObjectFormat::MachO => {
                command.args(["-dynamiclib", "-fPIC"]);
            }
            bray_target::ObjectFormat::Coff => {
                command.arg("-shared");
            }
            _ => unreachable!("native fixture target has a supported object format"),
        },
        _ => unreachable!("native provider fixture is an executable or a shared image"),
    }

    for link in links {
        match link.kind() {
            bray_symbols::NativeLinkKind::Framework => {
                command.arg("-framework").arg(link.name());
            }
            _ => {
                command.arg(format!("-l{}", link.name()));
            }
        }
    }

    if matches!(
        target,
        NativeTarget::X86_64LinuxGnu | NativeTarget::Aarch64LinuxGnu
    ) {
        command.args(["-ldl", "-pthread"]);
    } else if matches!(
        target,
        NativeTarget::X86_64MacOs | NativeTarget::Aarch64MacOs
    ) {
        command.arg("-pthread");
    }

    crate::command::require_success(command, "compiling the native static-host harness")?;

    Ok(executable)
}

pub(super) fn shared_library_path(
    output: &Path,
    target: NativeTarget,
) -> Result<bray_emitter::PublishedArtifact, String> {
    let path = published_library(
        output,
        "command.line",
        bray_emitter::ArtifactKind::SharedLibrary,
    )?;

    let expected =
        TargetOutputName::for_native(target.object_format(), TargetOutputKind::SharedLibrary)
            .file_name(PRODUCT_NAME)
            .ok_or_else(|| "native static-host shared-library name is invalid".to_owned())?;

    if path.path().file_name() != Some(expected.as_ref()) {
        return Err("native static-host shared-library name is inconsistent".to_owned());
    }

    Ok(path)
}

fn published_library(
    output: &Path,
    package: &str,
    artifact: bray_emitter::ArtifactKind,
) -> Result<bray_emitter::PublishedArtifact, String> {
    let package = bray_symbols::PackageIdentity::try_new(package)
        .ok_or_else(|| "native static-host package identity is invalid".to_owned())?;

    let product = bray_symbols::ProductIdentity::try_new(package, PRODUCT_NAME)
        .ok_or_else(|| "native static-host product identity is invalid".to_owned())?;

    bray_emitter::resolve_published_artifact(output, &product, artifact, 0)
        .map_err(|error| format!("could not resolve native static-host library: {error:?}"))
}

fn shared_copy_name(target: NativeTarget, stem: &str) -> Result<String, String> {
    TargetOutputName::for_native(target.object_format(), TargetOutputKind::SharedLibrary)
        .file_name(stem)
        .ok_or_else(|| "native static-host shared-library copy name is invalid".to_owned())
}

fn report_symbol<'report>(
    report: &'report str,
    target: NativeTarget,
    fragment: &str,
    excluded_fragment: Option<&str>,
) -> Result<&'report str, String> {
    let symbol = report.lines().find_map(|line| {
        let name = line
            .trim()
            .strip_prefix("Name: ")?
            .split_whitespace()
            .next()?;

        let name = if matches!(
            target,
            NativeTarget::X86_64MacOs | NativeTarget::Aarch64MacOs
        ) {
            name.strip_prefix('_').unwrap_or(name)
        } else {
            name
        };

        let suffix = name.strip_prefix(fragment)?;

        if suffix.len() != 64
            || !suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
            || excluded_fragment.is_some_and(|excluded| name.contains(excluded))
        {
            return None;
        }

        Some(name)
    });

    symbol.ok_or_else(|| format!("native object inspection is missing symbol {fragment}"))
}

const fn initialized_data_section(target: NativeTarget) -> &'static str {
    match target {
        NativeTarget::X86_64MacOs | NativeTarget::Aarch64MacOs => "__data",
        NativeTarget::X86_64WindowsMsvc
        | NativeTarget::Aarch64WindowsMsvc
        | NativeTarget::X86_64LinuxGnu
        | NativeTarget::Aarch64LinuxGnu => ".data",
    }
}

const fn zero_data_section(target: NativeTarget) -> &'static str {
    match target {
        NativeTarget::X86_64MacOs | NativeTarget::Aarch64MacOs => "__bss",
        NativeTarget::X86_64WindowsMsvc
        | NativeTarget::Aarch64WindowsMsvc
        | NativeTarget::X86_64LinuxGnu
        | NativeTarget::Aarch64LinuxGnu => ".bss",
    }
}
