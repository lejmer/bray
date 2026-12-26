use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};
use bray_tooling::{InspectionTarget, OutputFormat, render_lowered_inspection};

use super::buffer::{
    audit_standard_buffer, audit_standard_format, build_standard_library_fixtures, standard_library_compilation,
};
use super::built_fixture::BuiltFixture;
use super::determinism::audit_deterministic_test_product;
use super::fixtures::{
    ASYNC_ERROR_FIXTURE, ASYNC_I32_FIXTURE, ASYNC_TASK_PANIC_SHUTDOWN_FIXTURE, ASYNC_TASKS_FIXTURE, ASYNC_UNIT_FIXTURE,
    ATOMIC_FIXTURE, BORROW_RECEIVERS_FIXTURE, CALL_REBORROWS_FIXTURE, CONDITIONAL_ADDITIONS_FIXTURE,
    ENTRY_RESULT_FIXTURE, GUARDED_PART_CLEANUP_FIXTURE, GUARDED_ROOT_CLEANUP_FIXTURE, HEAP_STORAGE_FIXTURE,
    IMPLEMENTATION_REQUIREMENTS_FIXTURE, MEMORY_FIXTURE, MEMORY_LAYOUT_FIXTURE, PATTERN_CONDITIONS_FIXTURE,
    PRODUCT_NAME, RANGE_FIXTURE, REFINED_OPERATIONS_FIXTURE, REFINED_VIEWS_FIXTURE, RETURNED_PANIC_REPORT_FIXTURE,
    SEQUENCE_ITERATION_FIXTURE, STANDARD_CHARACTER_SOURCE, STANDARD_MEMORY_SOURCE, STANDARD_POINTER_SOURCE,
    STANDARD_RUN_SOURCE, STANDARD_STRING_SOURCE, STANDARD_TASK_SOURCE, STANDARD_TESTING_SOURCE, STARTUP_FIXTURE,
    SYNC_CATCH_PROPAGATION_FIXTURE, SYNC_PANIC_FIXTURE, TEXT_CURSOR_FIXTURE, TRAIT_POSTCONDITIONS_FIXTURE,
    TRAIT_REQUIREMENTS_FIXTURE, VALUE_REPLACEMENT_FIXTURE,
};
use super::hello::audit_standard_hello_world;
use super::index_checks::audit_index_checks;
use super::libraries::audit_native_libraries;
use super::nullable::audit_nullable_state_queries;
use super::rejection::{audit_missing_symbol_version, audit_rejections};
use super::repeatable::audit_repeatable_fixture;
use super::static_storage::audit_static_storage;
use super::termination::audit_catastrophic_termination;

/// The workspace, compiler target, and runtime artifact that one native-execution audit builds and runs against.
#[derive(Clone, Copy)]
pub(super) struct NativeAuditTarget<'audit> {
    pub(super) root: &'audit Path,
    pub(super) target: NativeTarget,
    pub(super) runtime: &'audit Path,
}

pub(crate) fn audit(root: &Path) -> Result<(), String> {
    let target = NativeTarget::current()
        .ok_or_else(|| "native execution readiness requires a supported compiler host".to_owned())?;

    crate::native_toolchain::build_compiler(root)?;

    let (runtime, standard_library) = crate::native_toolchain::prepare_bundles(root, target)?;

    let native = NativeAuditTarget { root, target, runtime: &runtime.metadata };

    let mut failures = Vec::<String>::new();

    macro_rules! keep {
        ($check:expr) => {
            if let Err(error) = $check {
                eprintln!("SURVEY FAILURE: {error}");
                failures.push(error);
            }
        };
    }

    keep!(xtask::progress::run("Checking native semantic rejections", || {
        audit_rejections(root, target, &standard_library)?;

        audit_missing_symbol_version(native)
    }));

    keep!(xtask::progress::run("Checking native static storage", || audit_static_storage(native)));

    keep!(xtask::progress::run("Checking transitive native libraries through Tack", || {
        audit_native_libraries(native)
    }));

    keep!(xtask::progress::run("Checking deterministic test product output", || {
        audit_deterministic_test_product(native)
    }));

    keep!(xtask::progress::run("Checking standard-library hello world execution", || {
        audit_standard_hello_world(native)
    }));

    keep!(xtask::progress::run("Checking standard formatting execution", || audit_standard_format(native)));

    keep!(xtask::progress::run("Checking standard buffer execution", || audit_standard_buffer(native)));

    keep!(xtask::progress::run("Checking text cursor execution", || audit_text_cursor(native)));

    keep!(xtask::progress::run("Checking native startup", || audit_startup(native)));

    keep!(xtask::progress::run("Checking half-open range execution", || audit_half_open_ranges(native)));

    keep!(xtask::progress::run("Checking array and slice iteration", || audit_sequence_iteration(native)));

    keep!(xtask::progress::run("Checking nullable state queries", || audit_nullable_state_queries(native)));

    keep!(xtask::progress::run("Checking guarded root cleanup", || {
        audit_repeatable_fixture(
            native,
            "bray-native-guarded-root-",
            GUARDED_ROOT_CLEANUP_FIXTURE,
            0,
            "guarded root cleanup",
            &[],
        )
    }));

    keep!(xtask::progress::run("Checking guarded represented-part cleanup", || {
        audit_repeatable_fixture(
            native,
            "bray-native-guarded-part-",
            GUARDED_PART_CLEANUP_FIXTURE,
            0,
            "guarded represented-part cleanup",
            &[],
        )
    }));

    keep!(xtask::progress::run("Checking heap storage execution", || {
        audit_repeatable_fixture(
            native,
            "bray-native-heap-storage-",
            HEAP_STORAGE_FIXTURE,
            0,
            "heap storage execution",
            &[],
        )
    }));

    for (fixture, prefix, name) in [
        (
            ASYNC_TASK_PANIC_SHUTDOWN_FIXTURE,
            "bray-native-child-panic-shutdown-",
            "joined child panic shutdown",
        ),
        (VALUE_REPLACEMENT_FIXTURE, "bray-native-replacement-", "value replacement"),
        (
            BORROW_RECEIVERS_FIXTURE,
            "bray-native-borrow-receivers-",
            "methods of borrow types",
        ),
        (CALL_REBORROWS_FIXTURE, "bray-native-call-reborrows-", "call reborrows"),
        (
            RETURNED_PANIC_REPORT_FIXTURE,
            "bray-native-returned-report-",
            "returned panic reports",
        ),
        (
            CONDITIONAL_ADDITIONS_FIXTURE,
            "bray-native-conditional-additions-",
            "additions under a condition",
        ),
    ] {
        keep!(xtask::progress::run(&format!("Checking {name}"), || {
            audit_repeatable_fixture(native, prefix, fixture, 0, name, &[])
        }));
    }

    keep!(xtask::progress::run("Checking pattern conditions", || {
        audit_repeatable_fixture(
            native,
            "bray-native-pattern-",
            PATTERN_CONDITIONS_FIXTURE,
            0,
            "pattern conditions",
            &[],
        )
    }));

    keep!(xtask::progress::run("Checking views of trait refinements", || {
        audit_repeatable_fixture(
            native,
            "bray-native-refined-views-",
            REFINED_VIEWS_FIXTURE,
            0,
            "views of trait refinements",
            &[],
        )
    }));

    keep!(xtask::progress::run("Checking asserted postconditions of trait members", || {
        audit_repeatable_fixture(
            native,
            "bray-native-trait-postconditions-",
            TRAIT_POSTCONDITIONS_FIXTURE,
            0,
            "asserted postconditions of trait members",
            &[],
        )
    }));

    keep!(xtask::progress::run("Checking asserted requirements of trait members", || {
        audit_repeatable_fixture(
            native,
            "bray-native-trait-requirements-",
            TRAIT_REQUIREMENTS_FIXTURE,
            0,
            "asserted requirements of trait members",
            &[],
        )
    }));

    keep!(xtask::progress::run("Checking what implementations assert beyond their traits", || {
        audit_repeatable_fixture(
            native,
            "bray-native-implementation-requirements-",
            IMPLEMENTATION_REQUIREMENTS_FIXTURE,
            0,
            "asserted requirements of implementation members",
            &[],
        )
    }));

    keep!(xtask::progress::run("Checking operations that follow a trait refinement", || {
        audit_repeatable_fixture(
            native,
            "bray-native-refined-operations-",
            REFINED_OPERATIONS_FIXTURE,
            0,
            "operations that follow a trait refinement",
            &[],
        )
    }));

    keep!(xtask::progress::run("Checking native entry results", || audit_entry_result(native)));

    keep!(xtask::progress::run("Checking native memory operations", || audit_memory_operations(native)));

    keep!(xtask::progress::run("Checking native atomic operations", || audit_atomic_operations(native)));

    keep!(xtask::progress::run("Checking native memory layout", || audit_memory_layout(native)));

    keep!(xtask::progress::run("Checking native host behavior", || audit_host_behavior(native)));

    keep!(xtask::progress::run("Checking catastrophic termination", || audit_catastrophic_termination(native)));

    keep!(xtask::progress::run("Checking native index checks", || audit_index_checks(native)));

    if failures.is_empty() { Ok(()) } else { Err(failures.join("\n\n")) }
}

fn audit_memory_operations(native: NativeAuditTarget<'_>) -> Result<(), String> {
    audit_repeatable_fixture(
        native,
        "bray-native-memory-",
        MEMORY_FIXTURE,
        42,
        "Bray-provided memory operations",
        &[],
    )
}

fn audit_atomic_operations(native: NativeAuditTarget<'_>) -> Result<(), String> {
    let first = native_output("bray-native-atomic-first-")?;
    let second = native_output("bray-native-atomic-second-")?;

    build_fixture(native, ATOMIC_FIXTURE, first.path())?;
    build_fixture(native, ATOMIC_FIXTURE, second.path())?;

    let first_executable = executable_path(first.path(), "command.line")?;
    let second_executable = executable_path(second.path(), "command.line")?;
    let first_objects = object_files(first.path(), native.target)?;
    let second_objects = object_files(second.path(), native.target)?;

    require_equal_files(first_executable.path(), second_executable.path(), "atomic executable")?;

    require_equal_artifacts(&first_objects, &second_objects)?;

    let report = inspect_objects(native.root, &first_objects)?;

    reject_evidence(&report, &["__atomic", "pthread_mutex", "WaitForSingleObject"])?;

    execute_product(first_executable.path(), 42, "executing compiler-provided atomic operations")
}

fn audit_memory_layout(native: NativeAuditTarget<'_>) -> Result<(), String> {
    let fixtures = [STANDARD_MEMORY_SOURCE, MEMORY_LAYOUT_FIXTURE];

    let first = BuiltFixture::build_standard_library("bray-native-memory-layout-first-", native.target, |output| {
        build_standard_library_fixtures(native, output, &fixtures)
    })?;

    let second = BuiltFixture::build_standard_library("bray-native-memory-layout-second-", native.target, |output| {
        build_standard_library_fixtures(native, output, &fixtures)
    })?;

    require_equal_files(first.executable(), second.executable(), "memory layout executable")?;

    require_equal_artifacts(first.objects(), second.objects())?;
    require_lowered_layout_operations(native.root, native.target)?;

    execute_product(first.executable(), 42, "executing memory layout operations")
}

fn audit_text_cursor(native: NativeAuditTarget<'_>) -> Result<(), String> {
    let output = BuiltFixture::build_standard_library("bray-native-text-cursor-", native.target, |output| {
        build_standard_library_fixtures(
            native,
            output,
            &[
                STANDARD_CHARACTER_SOURCE,
                STANDARD_STRING_SOURCE,
                TEXT_CURSOR_FIXTURE,
            ],
        )
    })?;

    execute_product(output.executable(), 42, "executing standard text scalar iteration")
}

fn require_lowered_layout_operations(root: &Path, target: NativeTarget) -> Result<(), String> {
    let compilation = standard_library_compilation(root, target, &[STANDARD_MEMORY_SOURCE, MEMORY_LAYOUT_FIXTURE])?;

    let inspection = render_lowered_inspection(&compilation, InspectionTarget::source(1), OutputFormat::Json)
        .map_err(|error| format!("could not inspect lowered memory layout operations: {error:?}"))?;

    let (report, diagnostics) = inspection.into_parts();

    if diagnostics.has_errors() {
        return Err(format!(
            "lowered memory layout inspection reported diagnostics: {diagnostics:?}"
        ));
    }

    require_evidence(
        report.as_str(),
        &[
            r#""value": "size_of""#,
            r#""value": "align_of""#,
            r#""value": "stride_of""#,
            r#""value": "layout_of""#,
        ],
    )
}

fn audit_startup(native: NativeAuditTarget<'_>) -> Result<(), String> {
    audit_repeatable_fixture(
        native,
        "bray-native-startup-",
        STARTUP_FIXTURE,
        0,
        "generated Bray startup",
        &[],
    )
}

fn audit_half_open_ranges(native: NativeAuditTarget<'_>) -> Result<(), String> {
    audit_repeatable_fixture(native, "bray-native-range-", RANGE_FIXTURE, 0, "half-open ranges", &[])
}

fn audit_sequence_iteration(native: NativeAuditTarget<'_>) -> Result<(), String> {
    audit_repeatable_fixture(
        native,
        "bray-native-sequence-",
        SEQUENCE_ITERATION_FIXTURE,
        0,
        "array and slice iteration",
        &[],
    )
}

fn audit_entry_result(native: NativeAuditTarget<'_>) -> Result<(), String> {
    audit_repeatable_fixture(
        native,
        "bray-native-entry-result-",
        ENTRY_RESULT_FIXTURE,
        42,
        "generated i32 entry result",
        &[],
    )
}

fn audit_host_behavior(native: NativeAuditTarget<'_>) -> Result<(), String> {
    for (name, fixture, expected, stderr, uses_standard_library) in [
        ("async unit", ASYNC_UNIT_FIXTURE, 0, None, false),
        ("async i32", ASYNC_I32_FIXTURE, 42, None, false),
        ("synchronous catch propagation", SYNC_CATCH_PROPAGATION_FIXTURE, 0, None, false),
        ("independently started tasks", ASYNC_TASKS_FIXTURE, 0, None, true),
        (
            "async Result.Error",
            ASYNC_ERROR_FIXTURE,
            1,
            Some("entry returned an error"),
            false,
        ),
        (
            "synchronous Result.Error cleanup",
            "xtask/fixtures/runtime-products/synchronous/sync-result-cleanup.bray",
            1,
            Some("entry returned an error\nentry error finalizer\nentry error destructor"),
            false,
        ),
        (
            "synchronous panic",
            SYNC_PANIC_FIXTURE,
            1,
            Some("native readiness panic"),
            false,
        ),
    ] {
        let first = build_host_fixture(native, "bray-native-host-first-", fixture, uses_standard_library)?;

        let second = build_host_fixture(native, "bray-native-host-second-", fixture, uses_standard_library)?;

        require_equal_files(first.executable(), second.executable(), name)?;

        require_equal_artifacts(first.objects(), second.objects())?;

        let output = product_output(first.executable(), name)?;

        if output.status.code() != Some(expected) {
            return Err(xtask::command::failure(
                &format!("{name} ({})", first.executable().display()),
                &output,
            ));
        }

        if let Some(required) = stderr
            && !output_contains(&output, required)
        {
            return Err(xtask::command::failure(
                &format!(
                    "{name} ({}) did not report required stderr evidence",
                    first.executable().display()
                ),
                &output,
            ));
        }
    }

    Ok(())
}

pub(super) fn build_host_fixture(
    native: NativeAuditTarget<'_>,
    prefix: &str,
    fixture: &str,
    uses_standard_library: bool,
) -> Result<BuiltFixture, String> {
    if uses_standard_library {
        BuiltFixture::build_standard_library(prefix, native.target, |output| {
            build_standard_library_fixtures(
                native,
                output,
                &[
                    STANDARD_RUN_SOURCE,
                    STANDARD_POINTER_SOURCE,
                    STANDARD_TASK_SOURCE,
                    STANDARD_TESTING_SOURCE,
                    fixture,
                ],
            )
        })
    } else {
        BuiltFixture::build_command_line(prefix, native.target, |output| build_fixture(native, fixture, output))
    }
}

pub(super) fn native_output(prefix: &str) -> Result<tempfile::TempDir, String> {
    xtask::workspace::test_directory(prefix)
        .map_err(|error| format!("could not create native output directory: {error}"))
}

fn build_fixture(native: NativeAuditTarget<'_>, fixture: &str, output: &Path) -> Result<(), String> {
    build_fixtures(native, output, BuildMode::Debug, None, &[fixture])
}

#[derive(Clone, Copy, Debug)]
pub(super) enum BuildMode {
    Debug,
    Release,
}

pub(super) fn build_fixtures(
    native: NativeAuditTarget<'_>,
    output: &Path,
    mode: BuildMode,
    package: Option<&str>,
    fixtures: &[&str],
) -> Result<(), String> {
    let mut command = fixture_build_command(native, output);

    if let Some(package) = package {
        command.args(["--package", package]);
    }

    if matches!(mode, BuildMode::Release) {
        command.arg("--release");
    }

    for fixture in fixtures {
        command.arg(native.root.join(fixture));
    }

    let operation = format!("building native execution fixtures {fixtures:?}");

    xtask::command::require_success(command, &operation).map(|_| ())
}

pub(super) fn fixture_build_command(native: NativeAuditTarget<'_>, output: &Path) -> Command {
    let compiler = crate::native_toolchain::compiler_executable("brayc");

    let mut command = Command::new(compiler);

    command.current_dir(native.root).args([
        "build",
        "--product-kind",
        "executable",
        "--target",
        native.target.as_str(),
        "--inspect",
        "relocatable-object",
        "--runtime-artifact",
    ]);

    command.arg(native.runtime).args(["--output"]);

    command.arg(output);

    command
        .arg("--standard-library-root")
        .arg(crate::runtime_artifact::standard_library_directory(native.root, native.target));

    command
}

pub(super) fn require_equal_files(left: &Path, right: &Path, artifact: &str) -> Result<(), String> {
    let left = std::fs::read(left).map_err(|error| format!("could not read first {artifact}: {error}"))?;

    let right = std::fs::read(right).map_err(|error| format!("could not read second {artifact}: {error}"))?;

    if left != right {
        return Err(format!("{artifact} differs across repeated native builds"));
    }

    Ok(())
}

pub(super) fn object_files(directory: &Path, target: NativeTarget) -> Result<Vec<PathBuf>, String> {
    let suffix = TargetOutputName::for_native(target.object_format(), TargetOutputKind::RelocatableObject)
        .suffix()
        .trim_start_matches('.')
        .to_owned();

    let entries =
        std::fs::read_dir(directory).map_err(|error| format!("could not list native output directory: {error}"))?;

    let mut objects = entries
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|error| format!("could not read native output entry: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;

    objects.retain(|path| path.extension().is_some_and(|extension| extension == suffix.as_str()));

    objects.sort();

    if objects.is_empty() {
        return Err("native build produced no relocatable objects".to_owned());
    }

    Ok(objects)
}

pub(super) fn require_equal_artifacts(left: &[PathBuf], right: &[PathBuf]) -> Result<(), String> {
    if left.len() != right.len() {
        return Err("repeated native builds produced different object counts".to_owned());
    }

    for (left, right) in left.iter().zip(right) {
        if left.file_name() != right.file_name() {
            return Err("repeated native builds produced different object names".to_owned());
        }

        require_equal_files(left, right, "relocatable object")?;
    }

    Ok(())
}

pub(super) fn inspect_objects(root: &Path, objects: &[PathBuf]) -> Result<String, String> {
    let tool = crate::native_toolchain::llvm_tool(root, bray_diagnostics::DiagnosticLlvmToolRole::ObjectInspector)?;

    let mut report = String::new();

    for object in objects {
        let mut command = Command::new(&tool);

        command.args(["--file-headers", "--sections", "--relocations", "--symbols"]);

        command.arg(object);

        let output = xtask::command::require_success(command, "inspecting native object")?;

        report.push_str(&String::from_utf8_lossy(&output.stdout));
    }

    Ok(report)
}

pub(super) fn require_evidence(report: &str, required: &[&str]) -> Result<(), String> {
    for required in required {
        if !report.contains(required) {
            return Err(format!("native object inspection is missing required evidence: {required}"));
        }
    }

    Ok(())
}

pub(super) fn reject_evidence(report: &str, forbidden: &[&str]) -> Result<(), String> {
    for forbidden in forbidden {
        if report.contains(forbidden) {
            return Err(format!("native object inspection contains forbidden evidence: {forbidden}"));
        }
    }

    Ok(())
}

pub(super) fn execute_product(executable: &Path, expected: i32, operation: &str) -> Result<(), String> {
    let output = product_output(executable, operation)?;

    if output.status.code() == Some(expected) {
        return Ok(());
    }

    Err(xtask::command::failure(
        &format!("{operation} ({})", executable.display()),
        &output,
    ))
}

pub(super) fn product_output(executable: &Path, operation: &str) -> Result<Output, String> {
    xtask::validation_process::output(subprocess::Exec::cmd(executable), xtask::validation_process::TIMEOUT)
        .map_err(|error| format!("{operation}: {error}"))
}

pub(super) fn executable_path(
    destination: impl Into<bray_emitter::ManagedFilesystemDestination>,
    package: &str,
) -> Result<bray_emitter::PublishedArtifact, String> {
    let package = bray_symbols::PackageIdentity::try_new(package)
        .ok_or_else(|| "native fixture package identity is invalid".to_owned())?;

    let product = bray_symbols::ProductIdentity::try_new(package, PRODUCT_NAME)
        .ok_or_else(|| "native fixture product identity is invalid".to_owned())?;

    bray_emitter::resolve_published_artifact(destination, &product, bray_emitter::ArtifactKind::Executable, 0)
        .map_err(|error| format!("could not resolve native fixture executable: {error:?}"))
}

pub(super) fn output_contains(output: &Output, required: &str) -> bool {
    String::from_utf8_lossy(&output.stdout).contains(required)
        || String::from_utf8_lossy(&output.stderr).contains(required)
}
