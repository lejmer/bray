use std::fs;
use std::path::Path;
use std::time::Instant;
use subprocess::Exec;

use bray_base::NonEmptySharedStr;
use bray_compilation::{BuildConfiguration, CompilationOptions, CompilationRequest, SelectedTarget, WorkerBudget};
use bray_diagnostics::DiagnosticLlvmToolRole;
use bray_emitter::{ArtifactKind, resolve_published_artifact};
use bray_linker::{LinkSearchPath, LinkSearchPathKind};
use bray_source::{SourceIdentity, SourceInput, SourceVersion};
use bray_symbols::{NativeLinkKind, NativeLinkRequirement, PackageIdentity, ProductIdentity, ProductKind};
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};
use bray_tooling::{llvm_tool_path, load_llvm_compilation};

use super::command::{CommandError, Package};
use super::smoke::{command_output, standard_library};

const PROCESS_START: &str = "process-start";

// Each fixture is built in development and release modes and must exit with its code. It must write one report line
// for each cleanup failure that no code receives or for its failed entry, and nothing else.
const EXECUTION_FIXTURES: [(&str, &str, i32, usize); 45] = [
    (
        "async-panicked-entry",
        include_str!("../../../fixtures/native-execution/async-panicked-entry.bray"),
        1,
        1,
    ),
    (
        "async-refused-allocation",
        include_str!("../../../fixtures/native-execution/async-refused-allocation.bray"),
        0,
        0,
    ),
    (
        "async-refused-records",
        include_str!("../../../fixtures/native-execution/async-refused-records.bray"),
        0,
        0,
    ),
    (
        "thread-refused-allocation",
        include_str!("../../../fixtures/native-execution/thread-refused-allocation.bray"),
        0,
        0,
    ),
    (
        "closing-thread-cleanup",
        include_str!("../../../fixtures/native-execution/closing-thread-cleanup.bray"),
        1,
        2,
    ),
    (
        "nested-native-entry",
        include_str!("../../../fixtures/native-execution/nested-native-entry.bray"),
        0,
        0,
    ),
    (
        "foreign-entry-cancellation",
        include_str!("../../../fixtures/native-execution/foreign-entry-cancellation.bray"),
        0,
        0,
    ),
    (
        "foreign-entry-cleanup",
        include_str!("../../../fixtures/native-execution/foreign-entry-cleanup.bray"),
        0,
        0,
    ),
    (
        "foreign-owners",
        include_str!("../../../fixtures/native-execution/foreign-owners.bray"),
        0,
        0,
    ),
    (
        "async-cancelled-entry",
        include_str!("../../../fixtures/native-execution/async-cancelled-entry.bray"),
        1,
        1,
    ),
    (
        "sync-cancelled-entry",
        include_str!("../../../fixtures/native-execution/sync-cancelled-entry.bray"),
        1,
        1,
    ),
    (
        "ownership-transitions",
        include_str!("../../../fixtures/native-execution/ownership-transitions.bray"),
        0,
        0,
    ),
    (
        "async-direct",
        include_str!("../../../fixtures/native-execution/async-direct.bray"),
        0,
        0,
    ),
    (
        "async-values",
        include_str!("../../../fixtures/native-execution/async-i32.bray"),
        42,
        0,
    ),
    (
        "async-ownership-composition",
        include_str!("../../../fixtures/native-execution/async-ownership-composition.bray"),
        0,
        0,
    ),
    (
        "ordinary-finalization",
        include_str!("../../../fixtures/native-execution/ordinary-finalization.bray"),
        0,
        2,
    ),
    (
        "recursive-values",
        include_str!("../../../fixtures/native-execution/recursive-values.bray"),
        0,
        0,
    ),
    (
        "scoped-cleanup",
        include_str!("../../../fixtures/native-execution/scoped-cleanup.bray"),
        0,
        11,
    ),
    (
        "operation-cleanup",
        include_str!("../../../fixtures/native-execution/operation-cleanup.bray"),
        0,
        19,
    ),
    (
        "channel-release",
        include_str!("../../../fixtures/native-execution/channel-release.bray"),
        0,
        0,
    ),
    (
        "task-start-rejection",
        include_str!("../../../fixtures/native-execution/task-start-rejection.bray"),
        0,
        0,
    ),
    (
        "worker-continuations",
        include_str!("../../../fixtures/native-execution/worker-continuations.bray"),
        0,
        0,
    ),
    (
        "blocked-tasks",
        include_str!("../../../fixtures/native-execution/blocked-tasks.bray"),
        0,
        0,
    ),
    (
        "async-kept-values",
        include_str!("../../../fixtures/native-execution/async-kept-values.bray"),
        0,
        0,
    ),
    (
        "async-nullables",
        include_str!("../../../fixtures/native-execution/async-nullables.bray"),
        0,
        0,
    ),
    (
        "deep-calls",
        include_str!("../../../fixtures/native-execution/deep-calls.bray"),
        0,
        0,
    ),
    (
        "repeated-waits",
        include_str!("../../../fixtures/native-execution/repeated-waits.bray"),
        0,
        0,
    ),
    (
        "same-thread-tasks",
        include_str!("../../../fixtures/native-execution/same-thread-tasks.bray"),
        0,
        0,
    ),
    (
        "same-thread-worker-task",
        include_str!("../../../fixtures/native-execution/same-thread-worker-task.bray"),
        0,
        0,
    ),
    (
        "cleanup-thread",
        include_str!("../../../fixtures/native-execution/cleanup-thread.bray"),
        0,
        0,
    ),
    (
        "worker-static",
        include_str!("../../../fixtures/native-execution/worker-static.bray"),
        0,
        0,
    ),
    (
        "thread-cancellation",
        include_str!("../../../fixtures/native-execution/thread-cancellation.bray"),
        0,
        0,
    ),
    (
        "cleanup-checkpoint",
        include_str!("../../../fixtures/native-execution/cleanup-checkpoint.bray"),
        0,
        0,
    ),
    (
        "task-observation-retained-error",
        include_str!("../../../fixtures/native-execution/task-observation-retained-error.bray"),
        0,
        24,
    ),
    (
        "sync-retained-error-future",
        include_str!("../../../fixtures/native-execution/sync-retained-error-future.bray"),
        0,
        1,
    ),
    (
        "async-root-retained-error-future",
        include_str!("../../../fixtures/native-execution/async-root-retained-error-future.bray"),
        0,
        1,
    ),
    (
        "sync-async-finalizers",
        include_str!("../../../fixtures/native-execution/sync-async-finalizers.bray"),
        0,
        1,
    ),
    (
        "waiting-async-finalizers",
        include_str!("../../../fixtures/native-execution/waiting-async-finalizers.bray"),
        0,
        1,
    ),
    (
        "threads-async-finalizers",
        include_str!("../../../fixtures/native-execution/threads-async-finalizers.bray"),
        0,
        0,
    ),
    (
        "async-part-reports",
        include_str!("../../../fixtures/native-execution/async-part-reports.bray"),
        0,
        16,
    ),
    (
        "async-failing-finalizers",
        include_str!("../../../fixtures/native-execution/async-failing-finalizers.bray"),
        0,
        0,
    ),
    (
        "sync-input-future-cleanup",
        include_str!("../../../fixtures/native-execution/sync-input-future-cleanup.bray"),
        0,
        0,
    ),
    (
        "task-observation-disposal",
        include_str!("../../../fixtures/native-execution/task-observation-disposal.bray"),
        0,
        0,
    ),
    (
        "task-observation-async-capture",
        include_str!("../../../fixtures/native-execution/task-observation-async-capture.bray"),
        0,
        0,
    ),
    (
        "async-tasks",
        include_str!("../../../fixtures/native-execution/async-tasks.bray"),
        0,
        0,
    ),
    (
        PROCESS_START,
        include_str!("../../../fixtures/native-execution/process-start.bray"),
        0,
        0,
    ),
];

pub(super) fn smoke_test(runtime: &Package, target: NativeTarget, directory: &Path) -> Result<(), CommandError> {
    let probe = allocation_probe(target, directory)?;

    let caller = c_fixture_library(
        "bray_native_entry_caller",
        include_str!("../../../fixtures/native-entry-caller.c"),
        target,
        directory,
    )?;

    let owners = c_fixture_library(
        "bray_foreign_owners",
        include_str!("../../../fixtures/foreign-owners.c"),
        target,
        directory,
    )?;

    let process_start = c_fixture_library(
        "bray_process_start",
        include_str!("../../../fixtures/process-start.c"),
        target,
        directory,
    )?;

    let (bray_units, runtime_units) = super::provenance::load_runtime_provenance(runtime, target)?;

    for (name, source, expected, reports) in EXECUTION_FIXTURES {
        let preparing = Instant::now();

        let package =
            PackageIdentity::try_new("bray.runtime.execution.smoke").expect("fixture package identity is valid");

        let product = ProductIdentity::try_new(package.clone(), name).expect("fixture product identity is valid");

        let request = CompilationRequest::with_options(
            package,
            vec![SourceInput::virtual_text(
                SourceIdentity::new(0),
                name,
                SourceVersion::new(0),
                source,
            )],
            CompilationOptions::new(
                WorkerBudget::default(),
                ProductKind::Executable,
                SelectedTarget::for_native(target),
            )
            .with_native_link_inputs(match name {
                "ordinary-finalization"
                | "scoped-cleanup"
                | "operation-cleanup"
                | "task-observation-retained-error"
                | "task-start-rejection"
                | "sync-retained-error-future"
                | "async-root-retained-error-future"
                | "async-refused-allocation"
                | "async-refused-records"
                | "repeated-waits"
                | "thread-refused-allocation"
                | "sync-async-finalizers"
                | "async-failing-finalizers" => vec![probe.clone()],
                "foreign-owners" => vec![owners.clone(), probe.clone()],
                "blocked-tasks" | "nested-native-entry" | "foreign-entry-cancellation" | "foreign-entry-cleanup" => {
                    vec![caller.clone()]
                }
                PROCESS_START => vec![process_start.clone()],
                _ => Vec::new(),
            }),
        )
        .with_standard_library_root(standard_library(target)?);

        let compilation = load_llvm_compilation(request)
            .map_err(|error| CommandError::EntrySmoke(format!("could not load {name}: {error:?}")))?;

        let diagnostics = compilation.check_diagnostics();

        if diagnostics.has_errors() {
            return Err(CommandError::EntrySmoke(format!(
                "{name} did not pass compilation checks: {diagnostics:?}"
            )));
        }

        let preparation_seconds = preparing.elapsed().as_secs_f64();

        // Development instantiates imported MIR. Release reuses the standard
        // library's native constructors and must retain their companion backing.
        for (mode, configuration) in [
            ("development", BuildConfiguration::Development),
            ("release", BuildConfiguration::Release),
        ] {
            let output = directory.join(format!("{name}-{mode}"));
            let map = output.with_extension("map");

            let building = Instant::now();

            let native = crate::native_product::emit_executable_with_configuration(
                &compilation,
                product.clone(),
                target,
                &runtime.metadata,
                &output,
                [
                    LinkSearchPath::try_new(LinkSearchPathKind::Library, directory)
                        .expect("native smoke directory is a valid link search path"),
                ],
                bray_linker::SystemLinkerMapOutput::try_new(&map),
                configuration,
            )
            .map_err(CommandError::EntrySmoke)?;

            let build_seconds = building.elapsed().as_secs_f64();

            super::provenance::audit_product_runtime(&native, &bray_units, &output)
                .map_err(CommandError::EntrySmoke)?;

            super::provenance::audit_runtime_units(&runtime_units, &bray_units, target, &map)?;

            if name == "async-direct" {
                let host = native.executable_host().expect("async executable retains its host");

                assert!(
                    !host
                        .requirements()
                        .requires_role(bray_runtime_interface::RuntimeAbiRole::ExecutionWorkersStartup),
                    "minimal async root demanded the optional workers"
                );
            }

            // Development deliberately preserves unused linked content. Optional
            // service omission is a property of the final release executable.
            if configuration == BuildConfiguration::Release {
                let symbols = fs::read_to_string(&map).map_err(|error| CommandError::read(&map, error))?;

                // Synchronous code can end a value with an async finalizer. It then waits in an execution of its own, where
                // the finalizer can sleep. A program that waits for a time itself needs the clock as well. No other
                // program pays for that.
                if !source.contains("async finalize()") && name != "repeated-waits" {
                    super::smoke::audit_link_symbols(
                        &symbols,
                        &[],
                        &[
                            bray_runtime_abi::symbols::WAITING_ADMISSION_SYMBOL,
                            bray_runtime_abi::symbols::TASK_EVENT_DEADLINE_REGISTRATION_SYMBOL,
                            bray_runtime_interface::PlatformServiceRole::ClockMonotonicNow.native_symbol(),
                        ],
                    )
                    .map_err(CommandError::EntrySmoke)?;
                }

                if name == "async-direct" || name == "async-values" {
                    super::smoke::audit_link_symbols(
                        &symbols,
                        &[],
                        &[
                            bray_runtime_abi::symbols::EXECUTION_WORKERS_STARTUP_SYMBOL,
                            bray_runtime_abi::symbols::WORKER_POINTER_ENTRY_SYMBOL,
                            bray_runtime_abi::symbols::WORKER_WORD_ENTRY_SYMBOL,
                            bray_runtime_interface::PlatformServiceRole::ThreadCreate.native_symbol(),
                            "pthread_create",
                            "_beginthreadex",
                        ],
                    )
                    .map_err(CommandError::EntrySmoke)?;
                }
            }

            let destination = crate::native_product::managed_destination(&output).map_err(CommandError::EntrySmoke)?;

            let executable = resolve_published_artifact(destination, &product, ArtifactKind::Executable, 0)
                .map_err(|error| CommandError::EntrySmoke(format!("could not resolve {name}: {error:?}")))?;

            let starting = Instant::now();

            let command = if name == PROCESS_START {
                process_start_command(executable.path(), directory)?
            } else {
                Exec::cmd(executable.path())
            };

            let result = command_output(command, "generated async execution")?;
            let startup_seconds = starting.elapsed().as_secs_f64();

            let stderr = String::from_utf8_lossy(&result.stderr);

            let report = match name {
                "async-cancelled-entry" | "sync-cancelled-entry" => "entry was cancelled",
                "async-panicked-entry" => "main failed",
                "closing-thread-cleanup" => "probe",
                _ => "cleanup failed: error ",
            };

            let expected_stderr =
                stderr.lines().count() == reports && stderr.lines().all(|line| line.starts_with(report));

            if result.status.code() != Some(expected) || !expected_stderr {
                return Err(CommandError::EntrySmoke(xtask::command::failure(
                    &format!("{name} ({}, {mode}, expected exit {expected})", executable.path().display()),
                    &result,
                )));
            }

            if matches!(
                name,
                "async-refused-allocation" | "sync-async-finalizers" | "async-failing-finalizers" | "foreign-owners"
            ) {
                refuse_each_allocation(name, executable.path(), mode, 0, reports)?;
            }

            if name == PROCESS_START && cfg!(unix) {
                verify_restricted_start(executable.path(), directory, mode)?;
            }

            if matches!(name, "async-refused-records" | "thread-refused-allocation") {
                for held in 0..HELD_RECORD_COUNTS {
                    refuse_each_allocation(name, executable.path(), mode, held, reports)?;
                }
            }

            let bytes = fs::metadata(executable.path())
                .map_err(|error| CommandError::read(executable.path(), error))?
                .len();

            let whole_build_seconds = preparation_seconds + build_seconds;

            println!(
                "asynchronous_product name={name} mode={mode} bytes={bytes} preparation_seconds={preparation_seconds:.6} build_seconds={build_seconds:.6} whole_build_seconds={whole_build_seconds:.6} startup_seconds={startup_seconds:.6} exit={expected}"
            );
        }
    }

    Ok(())
}

/// Starts the program in the directory, which it knows only by its relative name from there.
fn process_start_command(executable: &Path, directory: &Path) -> Result<Exec, CommandError> {
    let canonical = |path: &Path| fs::canonicalize(path).map_err(|error| CommandError::read(path, error));
    let path = canonical(executable)?;

    let relative = path
        .strip_prefix(canonical(directory)?)
        .expect("fixture executables are published in the smoke directory");

    Ok(Exec::cmd(executable)
        .cwd(directory)
        .env("BRAY_PROCESS_START", "start")
        .arg(relative))
}

/// Starts the program without standard input, whose descriptor the start directory must not take, and without any
/// descriptor for the start directory.
fn verify_restricted_start(executable: &Path, directory: &Path, mode: &str) -> Result<(), CommandError> {
    for restriction in [
        "BRAY_PROCESS_START_CLOSE_INPUT",
        "BRAY_PROCESS_START_NO_DESCRIPTORS",
    ] {
        let command = process_start_command(executable, directory)?.env(restriction, "1");
        let result = command_output(command, "restricted process start")?;

        if !result.status.success() {
            return Err(CommandError::EntrySmoke(xtask::command::failure(
                &format!("{PROCESS_START} ({mode}, {restriction})"),
                &result,
            )));
        }
    }

    Ok(())
}

/// The record pool doubles when its records run out. An admission that finds up to eight live records therefore has to
/// allocate in one of as many runs, each of which holds one more record.
const HELD_RECORD_COUNTS: usize = 8;

/// Runs the program once for each of its allocations and refuses that one and every later one, then once more for each
/// and refuses only that one. A program that needs the memory must report the failure once, end with exit status 1 and
/// release all its memory, which the probe checks. A program that can do without it must complete. A report has one line
/// for the failure and one for each failure of the cleanup that follows it, next to the `reports` of a complete run.
fn refuse_each_allocation(
    name: &str,
    executable: &Path,
    mode: &str,
    held: usize,
    reports: usize,
) -> Result<(), CommandError> {
    // A sweep that ends earlier than this has not reached the entry of any of these programs.
    const STARTUP_ATTEMPTS: usize = 20;

    const MAXIMUM_ATTEMPTS: usize = 1000;

    let mut attempts = MAXIMUM_ATTEMPTS;

    // The boundary of a C callback reports the refusal, and the entry then misses the callback's value.
    let boundary_reports = usize::from(name == "foreign-owners");

    // Without any more memory, each of these fails on its own: the entry, its child task, the finalizers of their two
    // live sessions, and the static that misses them.
    for (variable, refuses_later, failures) in [
        ("BRAY_ALLOCATION_PROBE_REJECT", true, 5),
        ("BRAY_ALLOCATION_PROBE_REJECT_ONE", false, 1),
    ] {
        for attempt in 1..=attempts {
            let command = Exec::cmd(executable)
                .env(variable, attempt.to_string())
                .env("BRAY_ALLOCATION_PROBE_HELD_RECORDS", held.to_string());

            let result = command_output(command, "async execution with a refused allocation")?;
            let lines = String::from_utf8_lossy(&result.stderr).lines().count();

            let completed = attempt > STARTUP_ATTEMPTS && result.status.code() == Some(0) && lines == reports;

            let failed =
                result.status.code() == Some(1) && (1..=failures + boundary_reports + reports).contains(&lines);

            if attempt == MAXIMUM_ATTEMPTS || !completed && !failed {
                return Err(CommandError::EntrySmoke(xtask::command::failure(
                    &format!("{name} ({mode}, {variable}={attempt}, held records={held})"),
                    &result,
                )));
            }

            // Nothing that the program needs is left to refuse.
            if completed && refuses_later {
                attempts = attempt;

                break;
            }
        }
    }

    Ok(())
}

pub(super) fn allocation_probe(target: NativeTarget, directory: &Path) -> Result<NativeLinkRequirement, CommandError> {
    c_fixture_library(
        "bray_allocation_probe",
        include_str!("../../../fixtures/runtime-allocation-probe.c"),
        target,
        directory,
    )
}

/// Compiles C source into a static library that a Bray fixture can link from the directory.
pub(super) fn c_fixture_library(
    name: &str,
    contents: &str,
    target: NativeTarget,
    directory: &Path,
) -> Result<NativeLinkRequirement, CommandError> {
    let source = directory.join(format!("{name}.c"));
    let object = directory.join(format!("{name}.o"));

    let archive = directory.join(
        TargetOutputName::for_native(target.object_format(), TargetOutputKind::StaticLibrary)
            .file_name(name)
            .expect("C fixture library name is valid"),
    );

    fs::write(&source, contents).map_err(|error| CommandError::write(&source, error))?;

    let compiler =
        llvm_tool_path(DiagnosticLlvmToolRole::CompilerDriver).map_err(CommandError::NativeCompilerToolUnavailable)?;

    crate::native_product::compile_c_fixture(&compiler, &source, &object, &[]).map_err(CommandError::EntrySmoke)?;

    let bytes = fs::read(&object).map_err(|error| CommandError::read(&object, error))?;

    let archiver =
        llvm_tool_path(DiagnosticLlvmToolRole::Archiver).map_err(CommandError::NativeCompilerToolUnavailable)?;

    let bytes =
        crate::native_archive::archive_bytes(&archiver, &[bytes], "o").map_err(CommandError::RuntimeArchiver)?;

    fs::write(&archive, bytes).map_err(|error| CommandError::write(&archive, error))?;

    Ok(NativeLinkRequirement::new(
        NonEmptySharedStr::try_new(name).expect("C fixture link name is valid"),
        NativeLinkKind::Static,
    ))
}
