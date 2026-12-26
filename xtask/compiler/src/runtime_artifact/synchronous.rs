use std::fs;
use std::path::Path;
use std::time::Instant;

use bray_compilation::{BuildConfiguration, CompilationOptions, CompilationRequest, SelectedTarget, WorkerBudget};
use bray_emitter::{ArtifactKind, resolve_published_artifact};
use bray_source::{SourceIdentity, SourceInput, SourceVersion};
use bray_symbols::{PackageIdentity, ProductIdentity, ProductKind};
use bray_target::NativeTarget;
use subprocess::Exec;

use super::command::{CommandError, Package};
use super::smoke::{command_output, standard_library};

/// The name, source, exit code, standard output and standard error of each synchronous product.
const SYNCHRONOUS_FIXTURES: &[(&str, &str, i32, &str, &str)] = &[
    (
        "direct",
        include_str!("../../../fixtures/native-execution/sync-direct.bray"),
        0,
        "",
        "",
    ),
    (
        "empty",
        include_str!("../../../fixtures/native-execution/sync-empty.bray"),
        0,
        "",
        "",
    ),
    (
        "output",
        include_str!("../../../fixtures/native-execution/sync-output.bray"),
        0,
        "sync output\n",
        "",
    ),
    (
        "layout",
        include_str!("../../../fixtures/native-execution/sync-layout.bray"),
        0,
        "",
        "",
    ),
    (
        "numeric",
        include_str!("../../../fixtures/native-execution/sync-numeric.bray"),
        0,
        "",
        "",
    ),
    (
        "wide-division",
        include_str!("../../../fixtures/native-execution/sync-wide-division.bray"),
        0,
        "",
        "",
    ),
    (
        "constant-callables",
        include_str!("../../../fixtures/native-execution/sync-constant-callables.bray"),
        0,
        "",
        "",
    ),
    (
        "member-functions",
        include_str!("../../../fixtures/native-execution/sync-member-functions.bray"),
        0,
        "",
        "",
    ),
    (
        "panic",
        include_str!("../../../fixtures/native-execution/sync-panic.bray"),
        1,
        "",
        "panic",
    ),
    (
        "static",
        include_str!("../../../fixtures/native-execution/sync-static.bray"),
        0,
        "static cleanup\n",
        "",
    ),
    (
        "thread-static",
        include_str!("../../../fixtures/native-execution/thread-static-cleanup.bray"),
        42,
        "consumer\nprovider\n",
        "",
    ),
    (
        "entry-error",
        include_str!("../../../fixtures/native-execution/sync-result-cleanup.bray"),
        1,
        "",
        "entry returned an error",
    ),
    (
        "denied-cleanup",
        include_str!("../../../fixtures/native-execution/sync-denied-cleanup.bray"),
        1,
        "",
        "panic\npanic\npanic\npanic\n",
    ),
    // Without a host, the program itself returns the memory that its reports used.
    (
        "denied-report",
        include_str!("../../../fixtures/native-execution/sync-denied-report.bray"),
        1,
        "",
        "panic\npanic\n",
    ),
    // Without a thread-local static, the program cleans its statics without a host.
    (
        "denied-static-cleanup",
        include_str!("../../../fixtures/native-execution/sync-denied-static-cleanup.bray"),
        1,
        "",
        "panic\npanic\npanic\n",
    ),
    // A refused static ends the start, but the statics before it are still cleaned.
    (
        "denied-static-admission",
        include_str!("../../../fixtures/native-execution/sync-denied-static-admission.bray"),
        1,
        "A",
        "allocation failure\n",
    ),
    // A comparison leaves no reference to the memory of its operands behind.
    (
        "denied-string-comparison",
        include_str!("../../../fixtures/native-execution/sync-string-comparison.bray"),
        0,
        "",
        "",
    ),
    (
        "cleanup-reports",
        include_str!("../../../fixtures/native-execution/sync-cleanup-reports.bray"),
        0,
        "",
        concat!(
            "cleanup failed: error -1 of type i32 from sync_cleanup_reports.Number.finalize at cleanup-reports:30\n",
            "cleanup failed: error \"line one\\nsays \\\"no\\\" \\\\ ümlaut\" of type string from sync_cleanup_reports.Text.finalize at cleanup-reports:38\n",
            "cleanup failed: error Busy of type sync_cleanup_reports.Fault from sync_cleanup_reports.Choice.finalize at cleanup-reports:48\n",
            "cleanup failed: error Missing(path = \"a/b\") of type sync_cleanup_reports.Fault from sync_cleanup_reports.Choice.finalize at cleanup-reports:48\n",
            "cleanup failed: error Refused(code = 7, retry = true) of type sync_cleanup_reports.Fault from sync_cleanup_reports.Choice.finalize at cleanup-reports:48\n",
            "cleanup failed: error { code = -9223372036854775807, limit = 18446744073709551615, ready = true, mark = 'é', newline = '\\n', text = \"\", note = 5, missing = none, kept = \"kept\", asked = false, letter = none, pair = (255, -32768), values = [1, 2, 3], ratio = <r64> } of type sync_cleanup_reports.Details from sync_cleanup_reports.Everything.finalize at cleanup-reports:66\n",
        ),
    ),
    // The parts of a value end after its finalizer, also when that fails.
    (
        "part-reports",
        include_str!("../../../fixtures/native-execution/sync-part-reports.bray"),
        0,
        "",
        concat!(
            "cleanup failed: error 10 of type i32 from sync_part_reports.Owner.finalize at part-reports:26\n",
            "cleanup failed: error 12 of type i32 from sync_part_reports.Part.finalize at part-reports:8\n",
            "cleanup failed: error 11 of type i32 from sync_part_reports.Part.finalize at part-reports:8\n",
            "cleanup failed: error 20 of type i32 from sync_part_reports.Holder.finalize at part-reports:37\n",
            "cleanup failed: error 21 of type i32 from sync_part_reports.Holder.finalize at part-reports:37\n",
            "cleanup failed: error 22 of type i32 from sync_part_reports.Part.finalize at part-reports:8\n",
            "cleanup failed: error 30 of type i32 from sync_part_reports.Holder.finalize at part-reports:37\n",
            "cleanup failed: error 32 of type i32 from sync_part_reports.Part.finalize at part-reports:8\n",
            "cleanup failed: error 31 of type i32 from sync_part_reports.Part.finalize at part-reports:8\n",
            "cleanup failed: error 35 of type i32 from sync_part_reports.Holder.finalize at part-reports:37\n",
            "cleanup failed: error 40 of type i32 from sync_part_reports.Moving.finalize at part-reports:47\n",
            "cleanup failed: error 41 of type i32 from sync_part_reports.Part.finalize at part-reports:8\n",
            "cleanup failed: error 51 of type i32 from sync_part_reports.Part.finalize at part-reports:8\n",
        ),
    ),
    ("hello-world", crate::performance::HELLO_WORLD_SOURCE, 0, "Hello world!", ""),
];

/// Exercise ordinary compiler emission, including source and native standard-library reuse.
/// The release hello world must stay within 5% of its Rust peer's size.
pub(super) fn smoke_test(runtime: &Package, target: NativeTarget, directory: &Path) -> Result<(), CommandError> {
    let mut release_sizes = Vec::new();

    let (bray_units, runtime_units) = super::provenance::load_runtime_provenance(runtime, target)?;

    let probe = super::execution::allocation_probe(target, directory)?;

    for &(name, source, expected, stdout, stderr) in SYNCHRONOUS_FIXTURES {
        let preparing = Instant::now();

        let package =
            PackageIdentity::try_new("bray.runtime.synchronous.smoke").expect("fixture package identity is valid");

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
            .with_native_link_inputs(name.starts_with("denied-").then(|| probe.clone())),
        )
        .with_standard_library_root(standard_library(target)?);

        let compilation = bray_tooling::load_llvm_compilation(request)
            .map_err(|error| CommandError::EntrySmoke(format!("could not load {name}: {error:?}")))?;

        let preparation_seconds = preparing.elapsed().as_secs_f64();

        for (mode, configuration) in [
            ("development", BuildConfiguration::Development),
            ("release", BuildConfiguration::Release),
        ] {
            let output = directory.join(format!("synchronous-{name}-{mode}"));
            let map = output.with_extension("map");
            let started = Instant::now();

            let native = crate::native_product::emit_executable_with_configuration(
                &compilation,
                product.clone(),
                target,
                &runtime.metadata,
                &output,
                [
                    bray_linker::LinkSearchPath::try_new(bray_linker::LinkSearchPathKind::Library, directory)
                        .expect("fixture directory is a valid search path"),
                ],
                bray_linker::SystemLinkerMapOutput::try_new(&map),
                configuration,
            )
            .map_err(CommandError::EntrySmoke)?;

            let build_seconds = started.elapsed().as_secs_f64();

            audit_synchronous_product(&native, &bray_units, &output).map_err(CommandError::EntrySmoke)?;

            super::provenance::audit_runtime_units(&runtime_units, &bray_units, target, &map)?;

            let destination = crate::native_product::managed_destination(&output).map_err(CommandError::EntrySmoke)?;

            let executable = resolve_published_artifact(destination, &product, ArtifactKind::Executable, 0)
                .map_err(|error| CommandError::EntrySmoke(format!("could not resolve {name}: {error:?}")))?;

            let started = Instant::now();
            let mut command = Exec::cmd(executable.path());

            if name == "denied-static-admission" {
                command = command.env("BRAY_ALLOCATION_PROBE_REJECT", "1");
            }

            let result = command_output(command, "synchronous product")?;
            let startup_seconds = started.elapsed().as_secs_f64();
            let actual_stdout = String::from_utf8_lossy(&result.stdout).replace("\r\n", "\n");
            let actual_stderr = String::from_utf8_lossy(&result.stderr);

            if result.status.code() != Some(expected)
                || actual_stdout != stdout
                || (stderr.is_empty() && !actual_stderr.is_empty())
                || (!stderr.is_empty() && !actual_stderr.contains(stderr))
                || ((name.starts_with("denied-") || name == "cleanup-reports") && actual_stderr != stderr)
            {
                return Err(CommandError::EntrySmoke(xtask::command::failure(
                    &format!("synchronous {name} {mode}"),
                    &result,
                )));
            }

            let bytes = fs::metadata(executable.path())
                .map_err(|error| CommandError::read(executable.path(), error))?
                .len();

            if configuration == BuildConfiguration::Release {
                release_sizes.push((name, bytes));

                if name == "hello-world" {
                    let root = xtask::workspace::root().map_err(CommandError::Workspace)?;

                    crate::performance::guard_hello_world_size(
                        &root,
                        target,
                        executable.path(),
                        &directory.join("hello-world-peer"),
                    )
                    .map_err(CommandError::EntrySmoke)?;
                }
            }

            let whole_build_seconds = preparation_seconds + build_seconds;

            println!(
                "synchronous_product name={name} mode={mode} bytes={bytes} preparation_seconds={preparation_seconds:.6} build_seconds={build_seconds:.6} whole_build_seconds={whole_build_seconds:.6} startup_seconds={startup_seconds:.6}"
            );
        }
    }

    assert!(
        release_sizes[0].1 < release_sizes[1].1,
        "direct product must avoid the hosted synchronous closure"
    );

    Ok(())
}

/// Prove the ordinary emitter's selected synchronous runtime before executing its product.
fn audit_synchronous_product(
    native: &bray_compilation::NativeProductPlan,
    bray_units: &std::collections::BTreeSet<bray_native_artifact::NativeContentDigest>,
    output: &Path,
) -> Result<(), String> {
    let map = output.with_extension("map");
    let symbols = fs::read_to_string(&map).map_err(|error| format!("could not read synchronous link map: {error}"))?;

    super::smoke::audit_link_symbols(
        &symbols,
        &[],
        &[
            bray_runtime_abi::symbols::WAITING_ADMISSION_SYMBOL,
            bray_runtime_abi::symbols::TASK_EVENT_DEADLINE_REGISTRATION_SYMBOL,
            bray_runtime_interface::PlatformServiceRole::ClockMonotonicNow.native_symbol(),
            bray_runtime_abi::symbols::PROCESS_START_STATE_SYMBOL,
        ],
    )?;

    let Some(host) = native.executable_host() else {
        return Err("synchronous executable must retain its entry contract".to_owned());
    };

    if host
        .requirements()
        .capabilities()
        .contains(&bray_runtime_interface::RuntimeCapability::CooperativeExecution)
        || host
            .entries()
            .iter()
            .any(|entry| entry.root() != bray_runtime_interface::RootExecution::Synchronous)
    {
        return Err("synchronous product acquired asynchronous execution demand".to_owned());
    }

    super::provenance::audit_product_runtime(native, bray_units, output)
}
