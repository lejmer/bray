//! Runs threaded Bray programs under a controller that decides which thread runs next.
//!
//! The program, the standard library, and the runtime reach the linker as bitcode. Every atomic
//! operation and thread operation in it calls the controller, so a seed selects one exact order.

use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bray_base::Cancellation;
use bray_compilation::{CompilationOptions, CompilationRequest, SelectedTarget, WorkerBudget};
use bray_diagnostics::DiagnosticLlvmToolRole;
use bray_emitter::{ArtifactKind, LinkStaging, resolve_published_artifact};
use bray_linker::{
    ExternalToolFailure, ExternalToolHost, ExternalToolInvocation, ExternalToolOutput, ExternalToolResponseFile,
    LinkSearchPath, LinkSearchPathKind, NativeExternalToolHost,
};
use bray_native_artifact::NativeUnitKind;
use bray_source::{SourceIdentity, SourceInput, SourceVersion};
use bray_symbols::{NativeLinkRequirement, PackageIdentity, ProductIdentity, ProductKind};
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};
use bray_tooling::{llvm_tool_path, load_llvm_compilation};
use inkwell::AtomicOrdering;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::values::{InstructionOpcode, InstructionValue};
use subprocess::Exec;

use super::bootstrap::BrayRuntimeComponent;
use super::command::{CommandError, Package};
use super::execution::c_fixture_library;
use super::smoke::standard_library;

const CONTROLLER: &str = include_str!("../../../fixtures/thread-schedule.c");
const SEEDS: usize = 200;

const PROGRAM: &str = include_str!("../../../fixtures/native-execution/thread-schedules.bray");
const PROGRAM_NAME: &str = "thread-schedules";

/// System functions that the controller replaces on the targets that have them.
const SYSTEM_FUNCTIONS: [&str; 13] = [
    "WaitOnAddress",
    "WakeByAddressAll",
    "WakeByAddressSingle",
    "_beginthreadex",
    "WaitForSingleObject",
    "pthread_create",
    "pthread_join",
    "pthread_detach",
    "syscall",
    "os_sync_wait_on_address",
    "os_sync_wait_on_address_with_timeout",
    "os_sync_wake_by_address_any",
    "os_sync_wake_by_address_all",
];

pub(super) fn smoke_test(runtime: &Package, target: NativeTarget, directory: &Path) -> Result<(), CommandError> {
    let objects = runtime
        .metadata
        .parent()
        .expect("runtime package has an artifact directory")
        .join("native");

    let host = Arc::new(ControlledLinkHost {
        native: NativeExternalToolHost::default(),
        runtime: std::path::absolute(&objects).map_err(|error| CommandError::read(&objects, error))?,
        runtime_archive: packed_runtime_name(target),
        directory: directory.to_path_buf(),
        archive: runtime_archive(runtime, target, directory)?,
    });

    let controller = c_fixture_library("bray_thread_schedule", CONTROLLER, target, directory)?;

    let executable = build(runtime, target, directory, controller, host)?;

    // A controlled program uses one processor, so several seeds can run at once.
    let workers = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);

    let failures = std::thread::scope(|scope| {
        let workers = (0..workers)
            .map(|first| {
                let executable = &executable;

                scope.spawn(move || {
                    (first..SEEDS)
                        .step_by(workers)
                        .find_map(|seed| run(executable, seed).err().map(|error| (seed, error)))
                })
            })
            .collect::<Vec<_>>();

        workers
            .into_iter()
            .map(|worker| worker.join().expect("seed worker must not panic"))
            .collect::<Vec<_>>()
    });

    match failures.into_iter().flatten().min_by_key(|(seed, _)| *seed) {
        Some((seed, error)) => Err(CommandError::EntrySmoke(format!(
            "{PROGRAM_NAME} failed with seed {seed}: {error}"
        ))),
        None => Ok(()),
    }
}

fn run(executable: &Path, seed: usize) -> Result<(), Box<xtask::validation_process::Failure>> {
    xtask::validation_process::success(
        Exec::cmd(executable).env("BRAY_THREAD_SEED", seed.to_string()),
        xtask::validation_process::TIMEOUT,
    )
    .map(|_| ())
}

fn build(
    runtime: &Package,
    target: NativeTarget,
    directory: &Path,
    controller: NativeLinkRequirement,
    host: Arc<ControlledLinkHost>,
) -> Result<PathBuf, CommandError> {
    let package = PackageIdentity::try_new("bray.runtime.schedule.smoke").expect("fixture package identity is valid");

    let product = ProductIdentity::try_new(package.clone(), PROGRAM_NAME).expect("fixture product identity is valid");

    let request = CompilationRequest::with_options(
        package,
        vec![SourceInput::virtual_text(
            SourceIdentity::new(0),
            PROGRAM_NAME,
            SourceVersion::new(0),
            PROGRAM,
        )],
        CompilationOptions::new(
            WorkerBudget::default(),
            ProductKind::Executable,
            SelectedTarget::for_native(target),
        )
        .with_native_link_inputs([controller]),
    )
    .with_standard_library_root(standard_library(target)?);

    let compilation = load_llvm_compilation(request)
        .map_err(|error| CommandError::EntrySmoke(format!("could not load {PROGRAM_NAME}: {error:?}")))?;

    let output = directory.join(PROGRAM_NAME);

    crate::native_product::emit_executable_through(
        host,
        &compilation,
        product.clone(),
        target,
        &runtime.metadata,
        &output,
        [
            LinkSearchPath::try_new(LinkSearchPathKind::Library, directory)
                .expect("native smoke directory is a valid link search path"),
        ],
    )
    .map_err(CommandError::EntrySmoke)?;

    let destination = crate::native_product::managed_destination(&output).map_err(CommandError::EntrySmoke)?;

    resolve_published_artifact(destination, &product, ArtifactKind::Executable, 0)
        .map(|artifact| artifact.path().to_path_buf())
        .map_err(|error| CommandError::EntrySmoke(format!("could not resolve {PROGRAM_NAME}: {error:?}")))
}

/// Packs the runtime's bitcode into an archive whose code calls the controller.
fn runtime_archive(runtime: &Package, target: NativeTarget, directory: &Path) -> Result<PathBuf, CommandError> {
    let package = BrayRuntimeComponent::Bootstrap.artifact_path(
        runtime.metadata.parent().expect("runtime package has an artifact directory"),
        target,
        TargetOutputKind::PackageNativeImplementation,
    );

    let package = bray_package_interface::PackageArtifactInput::file(package, None)
        .load_implementation()
        .map_err(|error| CommandError::EntrySmoke(format!("runtime bitcode could not load: {error:?}")))?;

    let index = package
        .native_variant(NativeUnitKind::Bitcode)
        .expect("runtime bitcode has a valid index")
        .expect("runtime package contains bitcode");

    let members = index
        .units()
        .iter()
        .map(|unit| {
            let bytes = package
                .native_unit_bytes(unit.digest().bytes())
                .expect("runtime bitcode can be read")
                .expect("runtime package contains its indexed units");

            let path = directory.join("runtime-unit.bc");

            fs::write(&path, bytes).map_err(|error| CommandError::write(&path, error))?;
            call_controller(&path, &path);

            fs::read(&path).map_err(|error| CommandError::read(&path, error))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let archiver =
        llvm_tool_path(DiagnosticLlvmToolRole::Archiver).map_err(CommandError::NativeCompilerToolUnavailable)?;

    let archive = directory.join("controlled-runtime.a");

    let bytes =
        crate::native_archive::archive_bytes(&archiver, &members, "bc").map_err(CommandError::RuntimePartitionTool)?;

    fs::write(&archive, bytes).map_err(|error| CommandError::write(&archive, error))?;

    Ok(archive)
}

/// Makes every atomic operation and thread operation of one module call the controller.
fn call_controller(input: &Path, output: &Path) {
    let context = Context::create();

    let module = Module::parse_bitcode_from_path(input, &context).expect("compiler-produced bitcode can be read");

    let builder = context.create_builder();

    let step = module.add_function("bray_thread_step", context.void_type().fn_type(&[], false), None);

    let operations = module
        .get_functions()
        .flat_map(|function| function.get_basic_block_iter())
        .flat_map(|block| block.get_instructions())
        .filter(|instruction| is_atomic(*instruction))
        .collect::<Vec<_>>();

    for operation in operations {
        builder.position_before(&operation);

        builder
            .build_call(step, &[], "")
            .expect("a call can precede an atomic operation");
    }

    for name in SYSTEM_FUNCTIONS {
        if let Some(function) = module.get_function(name) {
            function.as_global_value().set_name(&format!("bray_thread_{name}"));
        }
    }

    for hint in ["llvm.x86.sse2.pause", "llvm.aarch64.hint"] {
        if let Some(function) = module.get_function(hint) {
            function.replace_all_uses_with(module.add_function("bray_thread_spin", function.get_type(), None));
        }
    }

    assert!(
        module.write_bitcode_to_path(output),
        "controlled bitcode can be written to {}",
        output.display()
    );
}

fn is_atomic(instruction: InstructionValue<'_>) -> bool {
    match instruction.get_opcode() {
        InstructionOpcode::AtomicRMW | InstructionOpcode::AtomicCmpXchg => true,
        InstructionOpcode::Load | InstructionOpcode::Store => instruction
            .get_atomic_ordering()
            .is_ok_and(|ordering| ordering != AtomicOrdering::NotAtomic),
        _ => false,
    }
}

/// Links a program with the controller and with bitcode that calls it.
struct ControlledLinkHost {
    native: NativeExternalToolHost,
    /// The directory of the runtime's own objects, for targets that link them one by one.
    runtime: PathBuf,
    /// The file name of the archive that holds the runtime's objects on the other targets.
    runtime_archive: String,
    directory: PathBuf,
    archive: PathBuf,
}

impl ControlledLinkHost {
    fn response_file(&self, file: &ExternalToolResponseFile) -> ExternalToolResponseFile {
        let contents = str::from_utf8(file.contents()).expect("linker arguments are UTF-8");
        let mut arguments = Vec::new();
        let mut replaces_runtime = false;

        for (index, line) in contents.lines().enumerate() {
            let path = PathBuf::from(line.trim_matches('"').replace(r"\\", r"\"));

            if path.starts_with(&self.runtime)
                || path.file_name().is_some_and(|name| name == self.runtime_archive.as_str())
            {
                replaces_runtime = true;
                continue;
            }

            if path.extension().is_some_and(|extension| extension == "bc") {
                let output = self.directory.join(format!("program-unit-{index}.bc"));

                call_controller(&path, &output);
                arguments.push(argument(&output));
            } else {
                arguments.push(line.to_owned());
            }
        }

        assert!(
            replaces_runtime,
            "a program that links both runtimes runs outside the controller"
        );

        arguments.push(argument(&self.archive));

        ExternalToolResponseFile::try_new(file.path(), arguments.join("\n").into_bytes())
            .expect("the response file keeps its path")
    }
}

fn packed_runtime_name(target: NativeTarget) -> String {
    TargetOutputName::for_native(target.object_format(), TargetOutputKind::StaticLibrary)
        .file_name(LinkStaging::RUNTIME_OBJECT_ARCHIVE)
        .expect("the runtime object archive has a valid name")
}

fn argument(path: &Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', r"\\"))
}

impl ExternalToolHost for ControlledLinkHost {
    fn run(
        &self,
        invocation: &ExternalToolInvocation,
        cancellation: &dyn Cancellation,
    ) -> Result<ExternalToolOutput, ExternalToolFailure> {
        let invocation = ExternalToolInvocation::try_new(
            invocation.program(),
            invocation.arguments().iter().cloned(),
            invocation.environment().iter().cloned(),
            invocation.current_directory().map(Path::to_path_buf),
            invocation.response_files().iter().map(|file| self.response_file(file)),
        )
        .expect("the controlled link keeps a valid invocation");

        self.native.run(&invocation, cancellation)
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use bray_linker::{ExternalToolResponseFile, NativeExternalToolHost};
    use bray_target::NativeTarget;

    use super::{ControlledLinkHost, packed_runtime_name};

    #[test]
    fn the_controlled_runtime_replaces_the_packed_runtime_on_every_naming_scheme() {
        for (target, runtime) in [
            (NativeTarget::X86_64LinuxGnu, "staging/libruntime-objects.a"),
            (NativeTarget::X86_64WindowsMsvc, "/wholearchive:staging/runtime-objects.lib"),
        ] {
            let host = ControlledLinkHost {
                native: NativeExternalToolHost::default(),
                runtime: PathBuf::from("runtime/native"),
                runtime_archive: packed_runtime_name(target),
                directory: PathBuf::from("staging"),
                archive: PathBuf::from("controlled-runtime.a"),
            };

            let arguments = format!("\"program.o\"\n\"{runtime}\"");

            let file = ExternalToolResponseFile::try_new(Path::new("link.rsp"), arguments.into_bytes())
                .expect("fixture response file must be valid");

            assert_eq!(
                String::from_utf8_lossy(host.response_file(&file).contents()),
                "\"program.o\"\n\"controlled-runtime.a\"",
                "{target:?}"
            );
        }
    }
}
