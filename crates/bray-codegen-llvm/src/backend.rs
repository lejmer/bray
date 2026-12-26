use std::collections::BTreeMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex};

use bray_base::{Cancellation, StableDigestHasher, lowercase_hex};
use bray_codegen::{
    ArtifactContent, AssemblySyntaxKind, BackendArtifactContribution, BackendArtifactKind, BackendArtifactRequirement,
    BackendBitcodeOptimizationOutcome, BackendBitcodeOptimizer, BackendCapabilities, BackendCapabilityRevision,
    BackendIdentity, BackendOptimizationCapabilities, BackendOutputCapabilities, BackendRuntimeCapabilities,
    BackendTargetCapabilities, BackendTargetConfiguration, CodeGenerator, CodegenFailure, CodegenOutcome,
    CodegenRequest, CodegenTarget, DebugInformationMode, DebugInformationOutputMode, OptimizationLevel,
    ReproducibilityLevel, SizePreference,
};
use bray_diagnostics::DiagnosticBag;
use bray_runtime_interface::EXECUTION_ABI_VERSION;
use bray_symbols::ProductKind;
#[cfg(test)]
use bray_target::ObjectFormat;
use bray_target::{CodeModel, NativeTarget, RelocationModel, TargetArchitecture};
use inkwell::context::Context;
use inkwell::module::Module;

use crate::bitcode::{merge_modules, thin_lto_bitcode};
use crate::machine::LlvmTargetMachine;
use crate::mapping::{LlvmTypeMappings, create_debug_metadata, declare_symbols};
use crate::optimization::optimize_module;
use crate::serialization::{ModuleUse, serialize_artifact};
use crate::session::LlvmBackendSession;
use crate::translation::{TranslationError, assume_empty_entry_outcomes, translate_instances};

const BACKEND_NAME: &str = "llvm";
const BACKEND_REVISION: &str = "1";
const LLVM_REVISION: &str = env!("BRAY_LLVM_REVISION");
const LLVM_TOOLCHAIN_IDENTITY: &str = env!("BRAY_LLVM_TOOLCHAIN_IDENTITY");
const LLVM_TARGETS: &str = env!("BRAY_LLVM_TARGETS");

type SerializedArtifact = (ArtifactContent, Option<bray_native_artifact::NativeUnit>);

/// LLVM implementation of Bray's coarse code generation contract.
pub struct LlvmCodeGenerator {
    identity: BackendIdentity,
    capabilities: BackendCapabilities,
    sessions: Mutex<BTreeMap<LlvmSessionKey, Arc<LlvmBackendSession>>>,
    bitcode_optimizer: Option<Arc<dyn BackendBitcodeOptimizer>>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct LlvmSessionKey {
    target: CodegenTarget,
    optimization: OptimizationLevel,
}

impl LlvmCodeGenerator {
    /// Returns the exact LLVM revision used by this backend.
    pub const fn llvm_revision() -> &'static str {
        LLVM_REVISION
    }

    /// Returns the exact pinned linker and instrumentation identity.
    pub const fn llvm_toolchain_identity() -> &'static str {
        LLVM_TOOLCHAIN_IDENTITY
    }

    /// Creates the LLVM backend with its stable identity and declared capabilities.
    pub fn try_new() -> Result<Self, CodegenFailure> {
        Self::try_with_bitcode_optimizer(None)
    }

    /// Returns the stable identity of this backend and its compatible LLVM revision.
    pub fn backend_identity() -> BackendIdentity {
        BackendIdentity::try_new(BACKEND_NAME, BACKEND_REVISION, LLVM_REVISION)
            .expect("the LLVM backend identity constants are nonempty")
    }

    /// Creates the LLVM backend with compiler-host support for summarized bitcode.
    pub fn try_with_bitcode_optimizer(
        bitcode_optimizer: Option<Arc<dyn BackendBitcodeOptimizer>>,
    ) -> Result<Self, CodegenFailure> {
        Ok(Self {
            identity: Self::backend_identity(),
            capabilities: capabilities(bitcode_optimizer.is_some())?,
            sessions: Mutex::new(BTreeMap::new()),
            bitcode_optimizer,
        })
    }

    fn session(
        &self,
        target: &CodegenTarget,
        optimization: OptimizationLevel,
    ) -> Result<Arc<LlvmBackendSession>, CodegenFailure> {
        let key = LlvmSessionKey {
            // The session cache owns target policy independently of request lifetimes.
            target: target.clone(),
            optimization,
        };

        let mut sessions = self.sessions.lock().expect("LLVM backend session cache mutex was poisoned");

        if let Some(session) = sessions.get(&key) {
            // Generation owns a shared immutable session after releasing the cache lock.
            return Ok(Arc::clone(session));
        }

        let session = Arc::new(LlvmBackendSession::try_new(target, optimization)?);

        // The cache and caller share the same immutable session allocation.
        sessions.insert(key, Arc::clone(&session));

        Ok(session)
    }

    pub(crate) fn prepare_module<'context>(
        &self,
        request: CodegenRequest<'_>,
        context: &'context Context,
    ) -> Result<Option<(LlvmTargetMachine, Module<'context>)>, CodegenFailure> {
        let session = self.session(request.target(), request.options().optimization())?;

        let machine = LlvmTargetMachine::create_for_session(&session)?;

        let module = context.create_module("bray.codegen.unit");

        module.set_source_file_name(&unit_source_name(request.unit()));

        machine.validate_contract(request.target(), context);
        machine.configure_module(&module);

        let target_data = machine.target_data();

        let mut types = LlvmTypeMappings::new(context, request.mappings(), request.target(), &target_data);

        declare_symbols(&module, request.mappings(), request.target(), &mut types)?;

        let debug = create_debug_metadata(
            context,
            &module,
            request.mappings(),
            request.options().debug_information(),
            request.options().optimization() != OptimizationLevel::None,
            request.target().machine().object_format(),
        );

        match translate_instances(context, &module, request, &mut types, debug.as_ref()) {
            Ok(()) => {}
            Err(TranslationError::Cancelled) => return Ok(None),
            Err(TranslationError::Failed(failure)) => return Err(failure),
        }

        if let Some(debug) = debug {
            debug.finalize();
        }

        crate::mapping::project_fallbacks(&module, request.mappings(), request.target(), &mut types)?;

        crate::mapping::set_function_cpus(&module, request.target());

        Ok(Some((machine, module)))
    }

    fn generate_artifacts(&self, request: CodegenRequest<'_>) -> Result<CodegenOutcome, CodegenFailure> {
        let context = Context::create();

        let Some((machine, module)) = self.prepare_module(request, &context)? else {
            return Ok(CodegenOutcome::cancelled(DiagnosticBag::new()));
        };

        if request.cancellation().is_cancelled() {
            return Ok(CodegenOutcome::cancelled(DiagnosticBag::new()));
        }

        verify_generated_module(&module, request.target(), "before optimization");

        let mut serialized: BTreeMap<BackendArtifactKind, Result<SerializedArtifact, CodegenFailure>> = BTreeMap::new();

        // Unoptimized IR is the only artifact taken before the pipeline. Builds that do not
        // request it never print the module.
        if request
            .artifacts()
            .entries()
            .iter()
            .any(|entry| entry.id().kind() == BackendArtifactKind::UnoptimizedBackendIr)
        {
            let kind = BackendArtifactKind::UnoptimizedBackendIr;

            match self.serialize_artifact(request, &machine, &module, kind, ModuleUse::Kept) {
                Ok(None) => return Ok(CodegenOutcome::cancelled(DiagnosticBag::new())),
                Ok(Some(content)) => {
                    serialized.insert(kind, Ok(content));
                }
                Err(failure) => {
                    serialized.insert(kind, Err(failure));
                }
            }
        }

        if request.cancellation().is_cancelled() {
            return Ok(CodegenOutcome::cancelled(DiagnosticBag::new()));
        }

        optimize_module(&module, &machine, request)?;

        if request.cancellation().is_cancelled() {
            return Ok(CodegenOutcome::cancelled(DiagnosticBag::new()));
        }

        verify_generated_module(&module, request.target(), "after optimization");

        let mut contributions = Vec::new();
        let mut diagnostics = DiagnosticBag::new();
        let mut warned = std::collections::BTreeSet::new();

        let entries = request.artifacts().entries();

        for entry in entries {
            if request.cancellation().is_cancelled() {
                return Ok(CodegenOutcome::cancelled(DiagnosticBag::new()));
            }

            let kind = entry.id().kind();

            let serialized = if let Some(serialized) = serialized.get(&kind) {
                // Artifact bytes and native obligations share immutable storage across repeated requests.
                serialized.clone()
            } else {
                // Entries are in the order of their kinds, so the entries of the last kind share one serialization.
                let module_use = if entries.last().is_some_and(|last| last.id().kind() == kind) {
                    ModuleUse::Last
                } else {
                    ModuleUse::Kept
                };

                let serialized_artifact = self.serialize_artifact(request, &machine, &module, kind, module_use);

                let Some(result) = serialized_artifact.transpose() else {
                    return Ok(CodegenOutcome::cancelled(DiagnosticBag::new()));
                };

                // The cache retains the immutable result for later same-kind entries.
                serialized.insert(kind, result.clone());

                result
            };

            let (content, native_unit) = match serialized {
                Ok(content) => content,
                // The build continues without an optional artifact, and the warning tells the user it is missing.
                Err(failure) if entry.requirement() == BackendArtifactRequirement::Optional => {
                    // Entries of one kind share one serialization, so its failure is reported once.
                    if warned.insert(kind) {
                        let warning = bray_codegen::optional_artifact_failure_diagnostic(request, &failure);

                        diagnostics = diagnostics.merged(&DiagnosticBag::single(warning));
                    }

                    continue;
                }
                Err(failure) => return Err(failure),
            };

            let mut contribution = BackendArtifactContribution::new(
                // Contributions retain Arc-backed request identities after generation returns.
                entry.id().clone(),
                content,
                None,
            );

            if let Some(unit) = native_unit {
                contribution = contribution.with_native_unit(unit);
            }

            contributions.push(contribution);
        }

        if request.cancellation().is_cancelled() {
            return Ok(CodegenOutcome::cancelled(DiagnosticBag::new()));
        }

        Ok(CodegenOutcome::complete(contributions, diagnostics))
    }

    fn thin_lto_bitcode(
        &self,
        target: &CodegenTarget,
        machine: &LlvmTargetMachine,
        module: &Module<'_>,
        cancellation: &dyn Cancellation,
    ) -> Result<BackendBitcodeOptimizationOutcome, CodegenFailure> {
        thin_lto_bitcode(
            machine,
            module,
            target.machine().object_format(),
            self.bitcode_optimizer.as_deref(),
            cancellation,
        )
    }

    fn serialize_artifact(
        &self,
        request: CodegenRequest<'_>,
        machine: &LlvmTargetMachine,
        module: &Module<'_>,
        kind: BackendArtifactKind,
        module_use: ModuleUse,
    ) -> Result<Option<SerializedArtifact>, CodegenFailure> {
        let content = if kind == BackendArtifactKind::BackendBitcode
            && request.artifacts().serialization().bitcode_semantics() == bray_codegen::BackendBitcodeSemantics::ThinLto
        {
            // Only link-time optimization needs the statements, so other artifacts of the module stay as they were.
            let module = module.clone();

            assume_empty_entry_outcomes(&module, request.mappings())?;

            match self.thin_lto_bitcode(request.target(), machine, &module, request.cancellation())? {
                BackendBitcodeOptimizationOutcome::Complete(content) => content,
                BackendBitcodeOptimizationOutcome::Cancelled => return Ok(None),
            }
        } else {
            serialize_artifact(machine, module, kind, module_use)?
        };

        let native_unit = if request.product() == ProductKind::Library {
            crate::serialization::native_unit(&content, kind, request.target())
        } else {
            None
        };

        Ok(Some((content, native_unit)))
    }
}

impl CodeGenerator for LlvmCodeGenerator {
    fn identity(&self) -> &BackendIdentity {
        &self.identity
    }

    fn capabilities(&self) -> &BackendCapabilities {
        &self.capabilities
    }

    fn validate_target(&self, target: &CodegenTarget) -> Result<(), CodegenFailure> {
        let session = self.session(target, OptimizationLevel::None)?;
        let machine = LlvmTargetMachine::create_for_session(&session)?;
        let context = Context::create();

        machine.validate_contract(target, &context);

        Ok(())
    }

    fn merge_bitcode(
        &self,
        target: &CodegenTarget,
        units: &[&[u8]],
        cancellation: &dyn Cancellation,
    ) -> Result<BackendBitcodeOptimizationOutcome, CodegenFailure> {
        let session = self.session(target, OptimizationLevel::None)?;
        let machine = LlvmTargetMachine::create_for_session(&session)?;
        let context = Context::create();

        let Some(module) = merge_modules(units, &context, cancellation)? else {
            return Ok(BackendBitcodeOptimizationOutcome::Cancelled);
        };

        self.thin_lto_bitcode(target, &machine, &module, cancellation)
    }

    fn generate(&self, request: CodegenRequest<'_>) -> CodegenOutcome {
        if request.cancellation().is_cancelled() {
            return CodegenOutcome::cancelled(DiagnosticBag::new());
        }

        if request.backend() != self.identity() {
            return CodegenOutcome::failed(request, CodegenFailure::InvalidConfiguration, DiagnosticBag::new());
        }

        self.generate_artifacts(request)
            .unwrap_or_else(|failure| CodegenOutcome::failed(request, failure, DiagnosticBag::new()))
    }
}

/// Names a unit by the definitions that it generates.
///
/// LLVM identifies a private symbol by its own name and the source name of its module. Merged library modules and thin
/// link-time optimization need different identities for private symbols of different units.
fn unit_source_name(unit: &bray_codegen::CodegenUnit) -> String {
    let mut hasher = StableDigestHasher::new();

    for instance in unit.instances() {
        instance.key().hash(&mut hasher);
    }

    lowercase_hex(&hasher.finalize()[..8])
}

fn capabilities(supports_thin_lto: bool) -> Result<BackendCapabilities, CodegenFailure> {
    let Some(revision) = BackendCapabilityRevision::try_new(1) else {
        return Err(CodegenFailure::InvalidConfiguration);
    };

    let targets = NativeTarget::ALL
        .into_iter()
        .filter(|target| llvm_target_is_built(target.architecture()))
        .map(|target| {
            // The capability record owns exact machine policy independently of target profiles.
            BackendTargetConfiguration::new(
                target.profile().machine().clone(),
                RelocationModel::PositionIndependent,
                CodeModel::Small,
            )
        });

    Ok(BackendCapabilities::new(
        revision,
        [
            ProductKind::Executable,
            ProductKind::Library,
            ProductKind::Test,
        ],
        BackendTargetCapabilities::new(targets),
        BackendRuntimeCapabilities::new([EXECUTION_ABI_VERSION], true, true),
        BackendOptimizationCapabilities::new(
            [
                OptimizationLevel::None,
                OptimizationLevel::Basic,
                OptimizationLevel::Full,
            ],
            [
                SizePreference::None,
                SizePreference::Size,
                SizePreference::MinimumSize,
            ],
        ),
        BackendOutputCapabilities::new(
            [
                BackendArtifactKind::RelocatableObject,
                BackendArtifactKind::Assembly,
                BackendArtifactKind::BackendIr,
                BackendArtifactKind::UnoptimizedBackendIr,
                BackendArtifactKind::BackendBitcode,
            ],
            [DebugInformationMode::None, DebugInformationMode::LineTables],
            [
                DebugInformationOutputMode::Omit,
                DebugInformationOutputMode::Embedded,
            ],
            [AssemblySyntaxKind::TargetDefault],
            std::iter::once(bray_codegen::BackendBitcodeSemantics::Plain)
                .chain(supports_thin_lto.then_some(bray_codegen::BackendBitcodeSemantics::ThinLto)),
        ),
        ReproducibilityLevel::ByteForByte,
    ))
}

fn verify_generated_module(module: &Module<'_>, target: &CodegenTarget, stage: &'static str) {
    module.verify().unwrap_or_else(|error| {
        let report = error.to_string();

        panic!(
            "LLVM rejected compiler-generated IR {stage} for target {}: {report}",
            target.identity().as_str()
        )
    });
}

fn llvm_target_is_built(architecture: TargetArchitecture) -> bool {
    let family = match architecture {
        TargetArchitecture::X86 | TargetArchitecture::X86_64 => "X86",
        TargetArchitecture::Arm => "ARM",
        TargetArchitecture::Aarch64 => "AArch64",
        TargetArchitecture::Riscv32 | TargetArchitecture::Riscv64 => "RISCV",
        TargetArchitecture::PowerPc64 => "PowerPC",
        TargetArchitecture::Wasm32 | TargetArchitecture::Wasm64 => "WebAssembly",
    };

    LLVM_TARGETS.split(',').any(|target| target == family)
}

#[cfg(test)]
fn representative_triple(machine: &bray_target::TargetMachineProperties) -> &'static str {
    match (machine.architecture(), machine.object_format()) {
        (TargetArchitecture::X86, ObjectFormat::Coff) => "i686-pc-windows-msvc",
        (TargetArchitecture::X86, ObjectFormat::Elf) => "i686-unknown-linux-gnu",
        (TargetArchitecture::X86, ObjectFormat::MachO) => "i686-apple-darwin",
        (TargetArchitecture::X86_64, ObjectFormat::Coff) => "x86_64-pc-windows-msvc",
        (TargetArchitecture::X86_64, ObjectFormat::Elf) => "x86_64-unknown-linux-gnu",
        (TargetArchitecture::X86_64, ObjectFormat::MachO) => "x86_64-apple-darwin",
        (TargetArchitecture::Arm, ObjectFormat::Coff) => "armv7-pc-windows-msvc",
        (TargetArchitecture::Arm, ObjectFormat::Elf) => "armv7-unknown-linux-gnueabihf",
        (TargetArchitecture::Arm, ObjectFormat::MachO) => "armv7-apple-darwin",
        (TargetArchitecture::Aarch64, ObjectFormat::Coff) => "aarch64-pc-windows-msvc",
        (TargetArchitecture::Aarch64, ObjectFormat::Elf) => "aarch64-unknown-linux-gnu",
        (TargetArchitecture::Aarch64, ObjectFormat::MachO) => "aarch64-apple-darwin",
        (TargetArchitecture::Riscv32, ObjectFormat::Elf) => "riscv32-unknown-linux-gnu",
        (TargetArchitecture::Riscv64, ObjectFormat::Elf) => "riscv64-unknown-linux-gnu",
        (TargetArchitecture::PowerPc64, ObjectFormat::Elf) => "powerpc64-unknown-linux-gnu",
        (TargetArchitecture::PowerPc64, ObjectFormat::Xcoff) => "powerpc64-ibm-aix",
        (TargetArchitecture::Wasm32, ObjectFormat::WebAssembly) => "wasm32-unknown-unknown",
        (TargetArchitecture::Wasm64, ObjectFormat::WebAssembly) => "wasm64-unknown-unknown",
        _ => "unknown-unknown-unknown",
    }
}

#[cfg(test)]
mod tests {
    use bray_codegen::CodegenRequest;
    use bray_symbols::ProductKind;
    use inkwell::context::Context;
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use bray_base::Cancellation;
    use bray_codegen::test_support::{
        codegen_request_for_backend, codegen_request_for_seed_and_backend, codegen_request_for_target_and_backend,
        codegen_target, codegen_target_with_profile,
    };
    use bray_codegen::{
        ArtifactContent, BackendArtifactKind, BackendBitcodeOptimizationOutcome, BackendBitcodeOptimizer,
        CodeGenerator, CodegenFailure, CodegenStatus, OptimizationLevel as CodegenOptimizationLevel,
    };
    use bray_target::test_support::test_target_profile;
    use bray_target::{BuildTarget, NativeTarget, ObjectFormat, TargetArchitecture, TargetCpu};
    use inkwell::OptimizationLevel;
    use inkwell::attributes::AttributeLoc;
    use inkwell::targets::{CodeModel, RelocMode, Target, TargetTriple};

    use super::{LLVM_REVISION, LlvmCodeGenerator, representative_triple, verify_generated_module};
    use crate::initialization;
    use crate::serialization::{ModuleUse, serialize_artifact};

    #[test]
    fn backend_identity_and_capabilities_are_stable() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        assert_eq!(backend.identity().name(), "llvm");
        assert_eq!(backend.identity().revision(), "1");
        assert_eq!(backend.identity().toolchain_revision(), LLVM_REVISION);
        assert!(backend.capabilities().supports_target(&codegen_target()));

        assert!(backend.capabilities().supports_artifact(BackendArtifactKind::RelocatableObject));

        assert_eq!(
            backend.capabilities().outputs().assembly_syntax(),
            &[bray_codegen::AssemblySyntaxKind::TargetDefault]
        );

        assert!(
            backend
                .capabilities()
                .supports_bitcode_semantics(bray_codegen::BackendBitcodeSemantics::Plain)
        );

        assert!(
            !backend
                .capabilities()
                .supports_bitcode_semantics(bray_codegen::BackendBitcodeSemantics::ThinLto)
        );

        assert!(
            backend
                .capabilities()
                .supports_debug_information(bray_codegen::DebugInformationMode::LineTables)
        );

        assert!(
            !backend
                .capabilities()
                .supports_debug_information(bray_codegen::DebugInformationMode::Full)
        );

        assert_eq!(backend.validate_target(&codegen_target()), Ok(()));
    }

    #[test]
    #[should_panic(expected = "must name the machine object format")]
    fn target_definitions_that_disagree_with_their_triple_are_compiler_bugs() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        let mismatched = codegen_target_with_profile(test_target_profile(), "x86_64-pc-windows-msvc");

        let _ = backend.validate_target(&mismatched);
    }

    #[test]
    fn verifier_panics_retain_stage_target_and_exact_report() {
        let context = inkwell::context::Context::create();
        let module = context.create_module("invalid.generated.module");

        let function = module.add_function("unterminated", context.void_type().fn_type(&[], false), None);

        context.append_basic_block(function, "entry");

        let report = module
            .verify()
            .expect_err("unterminated generated function must fail verification")
            .to_string();

        let target = codegen_target();
        let stage = "test verification stage";

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            verify_generated_module(&module, &target, stage);
        }))
        .expect_err("invalid generated module must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains(stage));
        assert!(message.contains(target.identity().as_str()));
        assert!(message.contains(&report));
    }

    #[test]
    fn compatible_generation_tasks_reuse_immutable_sessions() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        let target = codegen_target();

        let first = backend
            .session(&target, CodegenOptimizationLevel::Basic)
            .unwrap_or_else(|error| panic!("test session must be valid: {error:?}"));

        let repeated = backend
            .session(&target, CodegenOptimizationLevel::Basic)
            .unwrap_or_else(|error| panic!("test session must be valid: {error:?}"));

        let differently_optimized = backend
            .session(&target, CodegenOptimizationLevel::Full)
            .unwrap_or_else(|error| panic!("test session must be valid: {error:?}"));

        assert!(Arc::ptr_eq(&first, &repeated));
        assert!(!Arc::ptr_eq(&first, &differently_optimized));
    }

    #[test]
    fn generation_publishes_only_immutable_requested_contributions() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        let fixture = codegen_request_for_backend(backend.identity().clone());
        let outcome = backend.generate(fixture.request());

        assert!(matches!(outcome.status(), CodegenStatus::Complete(_)));

        let Some(artifacts) = outcome.artifacts() else {
            panic!("successful generation must publish requested artifacts");
        };

        assert_eq!(artifacts.len(), 2);

        for contribution in artifacts {
            assert_eq!(contribution.id().kind(), BackendArtifactKind::RelocatableObject);

            assert_ne!(contribution.content().byte_len(), 0);
        }
    }

    #[test]
    fn requested_llvm_artifact_formats_serialize_from_the_verified_module() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        let fixture = codegen_request_for_backend(backend.identity().clone());
        let request = fixture.request();
        let context = inkwell::context::Context::create();

        let Ok(Some((machine, module))) = backend.prepare_module(request, &context) else {
            panic!("test mappings must produce a valid LLVM module");
        };

        let emit = |kind| {
            serialize_artifact(&machine, &module, kind, ModuleUse::Kept)
                .unwrap_or_else(|error| panic!("{kind:?} must serialize: {error:?}"))
                .shared_bytes()
        };

        let object = emit(BackendArtifactKind::RelocatableObject);

        assert!(object.starts_with(b"\x7fELF"));

        let assembly = emit(BackendArtifactKind::Assembly);
        let assembly = std::str::from_utf8(&assembly).expect("emitted assembly is text");

        assert!(
            assembly
                .lines()
                .any(|line| line.split_whitespace().next() == Some("bray_test_0:"))
        );

        let ir = emit(BackendArtifactKind::BackendIr);
        let buffer = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range_copy(&ir, "emitted LLVM text");
        let parsed_ir = context.create_module_from_ir(buffer).expect("emitted LLVM text parses");
        let bitcode = emit(BackendArtifactKind::BackendBitcode);
        let parsed_bitcode = crate::parse_bitcode(&bitcode, &context).expect("emitted bitcode parses");

        for parsed in [parsed_ir, parsed_bitcode] {
            parsed.verify().expect("the emitted module verifies");

            let function = parsed
                .get_function("bray_test_0")
                .expect("the emitted module retains the mapped function");

            assert_ne!(function.count_basic_blocks(), 0);
        }
    }

    #[test]
    fn an_optional_artifact_that_fails_warns_and_generation_completes() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        // The backend cannot serialize an executable module, so the optional request fails.
        let fixture = codegen_request_for_backend(backend.identity().clone())
            .with_inspections(&[BackendArtifactKind::ExecutableModule]);

        let outcome = backend.generate(fixture.request());

        let Some(artifacts) = outcome.artifacts() else {
            panic!("generation must complete without the optional artifact: {outcome:?}");
        };

        assert!(
            artifacts
                .iter()
                .all(|contribution| contribution.id().kind() != BackendArtifactKind::ExecutableModule)
        );

        assert!(!artifacts.is_empty(), "the required artifacts are still produced");

        let warning = bray_testing::single_diagnostic(outcome.diagnostics());

        assert_eq!(warning.kind(), bray_diagnostics::DiagnosticKind::CodegenUnsupportedArtifact);
        assert_eq!(warning.severity(), bray_diagnostics::SeverityKind::Warning);
    }

    #[test]
    fn unoptimized_ir_precedes_the_pipeline_without_changing_generated_objects() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        let generate = |inspections: &[BackendArtifactKind]| {
            let fixture = codegen_request_for_backend(backend.identity().clone())
                .with_optimization(bray_codegen::OptimizationLevel::Full)
                .with_inspections(inspections);

            let outcome = backend.generate(fixture.request());

            assert!(matches!(outcome.status(), CodegenStatus::Complete(_)));

            outcome
                .artifacts()
                .unwrap_or_else(|| panic!("successful generation must publish artifacts"))
                .iter()
                .map(|contribution| {
                    let bytes = contribution.content().shared_bytes();

                    (contribution.id().kind(), bytes.to_vec())
                })
                .collect::<Vec<_>>()
        };

        let plain = generate(&[]);

        let inspected = generate(&[
            BackendArtifactKind::UnoptimizedBackendIr,
            BackendArtifactKind::BackendIr,
        ]);

        let objects = |artifacts: &[(BackendArtifactKind, Vec<u8>)]| {
            artifacts
                .iter()
                .filter(|(kind, _)| *kind == BackendArtifactKind::RelocatableObject)
                .map(|(_, bytes)| bytes.clone())
                .collect::<Vec<_>>()
        };

        assert!(!objects(&plain).is_empty());
        assert_eq!(objects(&plain), objects(&inspected));

        let text = |kind| {
            let (_, bytes) = inspected
                .iter()
                .find(|(candidate, _)| *candidate == kind)
                .unwrap_or_else(|| panic!("{kind:?} must be published"));

            String::from_utf8(bytes.clone()).expect("backend IR is text")
        };

        let unoptimized = text(BackendArtifactKind::UnoptimizedBackendIr);
        let optimized = text(BackendArtifactKind::BackendIr);

        assert_ne!(unoptimized, optimized);

        let context = inkwell::context::Context::create();

        for ir in [unoptimized, optimized] {
            let buffer = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range_copy(
                ir.as_bytes(),
                "inspected LLVM text",
            );

            let module = context.create_module_from_ir(buffer).expect("inspected LLVM text parses");

            module.verify().expect("inspected LLVM text verifies");

            assert!(module.get_function("bray_test_0").is_some());
        }
    }

    #[test]
    fn thin_lto_bitcode_uses_the_host_optimizer_transactionally() {
        let optimizer = Arc::new(RecordingBitcodeOptimizer::new(false));

        let Ok(backend) = LlvmCodeGenerator::try_with_bitcode_optimizer(Some(
            Arc::clone(&optimizer) as Arc<dyn BackendBitcodeOptimizer>
        )) else {
            panic!("LLVM backend constants must be valid");
        };

        assert!(
            backend
                .capabilities()
                .supports_bitcode_semantics(bray_codegen::BackendBitcodeSemantics::ThinLto)
        );

        let fixture = host_optimized_fixture(&backend);

        let outcome = backend.generate(fixture.request());

        assert!(matches!(outcome.status(), CodegenStatus::Complete(_)));
        assert_eq!(optimizer.calls(), 1);

        let Some(artifacts) = outcome.artifacts() else {
            panic!("successful generation must publish bitcode");
        };

        assert!(
            artifacts
                .iter()
                .all(|contribution| { contribution.id().kind() == BackendArtifactKind::BackendBitcode })
        );
    }

    #[test]
    fn native_summary_and_digest_observe_post_serialization_bytes_once() {
        struct FinalizingOptimizer(std::sync::atomic::AtomicUsize);

        impl BackendBitcodeOptimizer for FinalizingOptimizer {
            fn add_thin_lto_summary(
                &self,
                content: &ArtifactContent,
                _: &dyn bray_base::Cancellation,
            ) -> Result<BackendBitcodeOptimizationOutcome, CodegenFailure> {
                self.0.fetch_add(1, Ordering::Relaxed);

                let context = Context::create();

                let bytes = content.shared_bytes();

                let module = crate::parse_bitcode(&bytes, &context)?;
                let storage = module.add_global(context.i32_type(), None, "finalized_storage");

                storage.set_initializer(&context.i32_type().const_int(7, false));

                Ok(BackendBitcodeOptimizationOutcome::Complete(
                    ArtifactContent::try_new(crate::bitcode_bytes(&module)).expect("fixture memory must succeed"),
                ))
            }
        }

        let optimizer = Arc::new(FinalizingOptimizer(AtomicUsize::new(0)));

        let backend = LlvmCodeGenerator::try_with_bitcode_optimizer(Some(
            Arc::clone(&optimizer) as Arc<dyn BackendBitcodeOptimizer>
        ))
        .expect("fixture with bitcode optimizer must succeed");

        let fixture = host_optimized_fixture(&backend);

        let input = fixture.request();

        let request = CodegenRequest::new(
            input.unit(),
            input.backend(),
            input.capability_revision(),
            ProductKind::Library,
            input.target(),
            input.mappings(),
            input.options(),
            input.artifacts(),
            input.cancellation(),
        );

        let outcome = backend.generate(request);

        let artifacts = outcome.artifacts().expect("fixture `artifacts` call must succeed");

        assert_eq!(optimizer.0.load(Ordering::Relaxed), 1);
        assert_eq!(artifacts.len(), 2);

        for contribution in artifacts {
            let unit = contribution.native_unit().expect("fixture `native_unit` call must succeed");

            let bytes = contribution.content().shared_bytes();

            assert_eq!(
                unit.digest().bytes(),
                bray_base::sha256_reader(bytes.as_ref()).expect("fixture contents must have a complete SHA-256 digest")
            );

            assert!(
                unit.summary()
                    .defined_symbols()
                    .any(|name| name.name() == Some("_finalized_storage"))
            );

            assert_eq!(
                contribution.digest().expect("fixture `digest` call must succeed").bytes(),
                unit.digest().bytes()
            );
        }

        assert_eq!(artifacts[0].native_unit(), artifacts[1].native_unit());
    }

    #[test]
    fn cancelled_host_optimization_publishes_no_bitcode() {
        let optimizer = Arc::new(RecordingBitcodeOptimizer::new(true));

        let Ok(backend) = LlvmCodeGenerator::try_with_bitcode_optimizer(Some(
            Arc::clone(&optimizer) as Arc<dyn BackendBitcodeOptimizer>
        )) else {
            panic!("LLVM backend constants must be valid");
        };

        let fixture = host_optimized_fixture(&backend);

        let outcome = backend.generate(fixture.request());

        assert!(matches!(outcome.status(), CodegenStatus::Cancelled));
        assert!(outcome.artifacts().is_none());
        assert_eq!(optimizer.calls(), 1);
    }

    #[test]
    fn units_with_different_definitions_have_different_source_names() {
        let unit = |declaration| {
            bray_codegen::CodegenUnit::try_new(
                bray_codegen::CodegenPartitionPolicy::NATIVE_BALANCED,
                bray_codegen::test_support::codegen_partition_compatibility(),
                [bray_testing::test_mir_unit_with_declaration(1, declaration)],
                bray_testing::test_mir_content_identity,
            )
            .expect("fixture unit must be valid")
        };

        let first = super::unit_source_name(&unit(1));

        assert_eq!(first, super::unit_source_name(&unit(1)));
        assert_ne!(first, super::unit_source_name(&unit(2)));

        let backend = LlvmCodeGenerator::try_new().expect("LLVM backend constants must be valid");
        let fixture = codegen_request_for_backend(backend.identity().clone());
        let context = Context::create();

        let (_, module) = backend
            .prepare_module(fixture.request(), &context)
            .expect("fixture unit must translate")
            .expect("nothing cancels the translation");

        assert_eq!(
            module.get_source_file_name().to_str(),
            Ok(super::unit_source_name(fixture.request().unit()).as_str())
        );
    }

    #[test]
    fn elf_and_coff_bitcode_never_starts_the_host_optimizer() {
        for target in NativeTarget::ALL {
            if target.object_format() == ObjectFormat::MachO {
                continue;
            }

            let optimizer = Arc::new(RecordingBitcodeOptimizer::new(false));

            let backend = LlvmCodeGenerator::try_with_bitcode_optimizer(Some(
                Arc::clone(&optimizer) as Arc<dyn BackendBitcodeOptimizer>
            ))
            .expect("fixture with bitcode optimizer must succeed");

            let fixture =
                codegen_request_for_target_and_backend(target, backend.identity().clone()).with_thin_lto_bitcode();

            let first = backend.generate(fixture.request());
            let second = backend.generate(fixture.request());

            assert!(matches!(first.status(), CodegenStatus::Complete(_)), "{target:?}: {first:?}");
            assert_eq!(artifact_bytes(&first), artifact_bytes(&second), "{target:?}");
            assert_eq!(optimizer.calls(), 0, "{target:?}");
        }
    }

    #[test]
    fn repeated_generation_is_byte_for_byte_deterministic() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        let fixture = codegen_request_for_backend(backend.identity().clone());
        let first = backend.generate(fixture.request());
        let second = backend.generate(fixture.request());

        assert_eq!(artifact_bytes(&first), artifact_bytes(&second));
    }

    #[test]
    fn generated_functions_record_the_selected_cpu() {
        let backend = LlvmCodeGenerator::try_new().expect("LLVM backend constants must be valid");

        for cpu in [TargetCpu::X86_64, TargetCpu::X86_64V3] {
            let target = BuildTarget::try_new(NativeTarget::X86_64LinuxGnu, cpu).expect("x86-64 has the CPU");
            let fixture = codegen_request_for_target_and_backend(target, backend.identity().clone());
            let context = Context::create();

            let Ok(Some((_, module))) = backend.prepare_module(fixture.request(), &context) else {
                panic!("test mappings must produce a valid LLVM module");
            };

            let attribute = module
                .get_function("bray_test_0")
                .expect("the module defines the mapped function")
                .get_string_attribute(AttributeLoc::Function, "target-cpu")
                .expect("a defined function records its CPU");

            assert_eq!(attribute.get_string_value().to_str(), Ok(cpu.as_str()));
        }
    }

    #[test]
    fn native_targets_generate_reproducible_objects_with_the_expected_headers() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        for target in NativeTarget::ALL {
            let fixture = codegen_request_for_target_and_backend(target, backend.identity().clone());

            let first = backend.generate(fixture.request());
            let second = backend.generate(fixture.request());

            let first = artifact_bytes(&first);
            let second = artifact_bytes(&second);

            assert_eq!(first, second, "{}", target.as_str());

            let Some(object) = first.first() else {
                panic!("native generation must produce an object");
            };

            assert_native_object_header(object, target);
        }
    }

    #[test]
    fn serial_and_parallel_reversed_demand_produce_identical_artifacts() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        let backend = Arc::new(backend);
        let identity = backend.identity().clone();
        let mut serial = BTreeMap::new();

        for seed in [1, 2] {
            let fixture = codegen_request_for_seed_and_backend(seed, identity.clone());

            serial.insert(seed, artifact_bytes(&backend.generate(fixture.request())));
        }

        let workers = [2, 1].map(|seed| {
            let backend = Arc::clone(&backend);
            let identity = identity.clone();

            std::thread::spawn(move || {
                let fixture = codegen_request_for_seed_and_backend(seed, identity);
                let bytes = artifact_bytes(&backend.generate(fixture.request()));

                (seed, bytes)
            })
        });

        let parallel = workers
            .into_iter()
            .map(|worker| worker.join().unwrap_or_else(|_| panic!("parallel code generation must finish")))
            .collect::<BTreeMap<_, _>>();

        assert_eq!(parallel, serial);
    }

    #[test]
    fn unsupported_artifact_kinds_fail_with_typed_capability_errors() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        let fixture = codegen_request_for_backend(backend.identity().clone());
        let context = inkwell::context::Context::create();

        let Ok(Some((machine, module))) = backend.prepare_module(fixture.request(), &context) else {
            panic!("test mappings must produce a valid LLVM module");
        };

        for kind in [
            BackendArtifactKind::ExecutableModule,
            BackendArtifactKind::DebugCompanion,
        ] {
            assert_eq!(
                serialize_artifact(&machine, &module, kind, ModuleUse::Kept),
                Err(CodegenFailure::UnsupportedArtifact(kind))
            );
        }
    }

    #[test]
    fn cancellation_during_serialization_discards_completed_contributions() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        let fixture = codegen_request_for_backend(backend.identity().clone());
        let cancellation = CancelAfter::new(6);
        let outcome = backend.generate(fixture.request_with_cancellation(&cancellation));

        assert!(matches!(outcome.status(), CodegenStatus::Cancelled));
        assert!(outcome.artifacts().is_none());
    }

    #[test]
    fn cancellation_during_translation_is_not_reported_as_backend_failure() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        let fixture = codegen_request_for_backend(backend.identity().clone());
        let cancellation = CancelAfter::new(1);
        let outcome = backend.generate(fixture.request_with_cancellation(&cancellation));

        assert!(matches!(outcome.status(), CodegenStatus::Cancelled));
    }

    #[test]
    fn mapped_symbols_use_exact_names_linkage_abi_and_source_locations() {
        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        let fixture = codegen_request_for_backend(backend.identity().clone());
        let request = fixture.request();
        let context = inkwell::context::Context::create();

        let Ok(Some((_, module))) = backend.prepare_module(request, &context) else {
            panic!("test mappings must produce a valid LLVM module");
        };

        let Some(function) = module.get_function("bray_test_0") else {
            panic!("exact mapped symbol name must be declared");
        };

        assert_eq!(function.get_linkage(), inkwell::module::Linkage::External);

        assert_eq!(function.as_global_value().get_visibility(), inkwell::GlobalVisibility::Hidden,);

        assert_eq!(function.get_call_conventions(), 0);
        assert_ne!(function.count_basic_blocks(), 0);

        let source = request.unit().mir_units().next().map(|mir| mir.blocks()[0].source());

        assert!(source.is_some_and(|source| request.mappings().debug_location(source).is_some()));
        assert!(module.verify().is_ok());
    }

    #[test]
    fn every_advertised_platform_has_a_compiled_llvm_target() {
        initialization::initialize();

        let Ok(backend) = LlvmCodeGenerator::try_new() else {
            panic!("LLVM backend constants must be valid");
        };

        for configuration in backend.capabilities().targets().configurations() {
            let machine = configuration.machine();
            let triple = TargetTriple::create(representative_triple(machine));

            assert_eq!(
                configuration.relocation_model(),
                bray_target::RelocationModel::PositionIndependent
            );

            assert_eq!(configuration.code_model(), bray_target::CodeModel::Small);

            let Ok(target) = Target::from_triple(&triple) else {
                panic!("{machine:?} must have a compiled LLVM target");
            };

            assert!(
                target
                    .create_target_machine(&triple, "", "", OptimizationLevel::None, RelocMode::PIC, CodeModel::Small,)
                    .is_some(),
                "{machine:?} must construct an LLVM target machine"
            );
        }
    }

    fn artifact_bytes(outcome: &bray_codegen::CodegenOutcome) -> Vec<Vec<u8>> {
        let Some(artifacts) = outcome.artifacts() else {
            panic!("test generation must complete");
        };

        artifacts
            .iter()
            .map(|contribution| contribution.content().bytes().to_vec())
            .collect()
    }

    /// Requests thin link-time optimization for a target whose summary only the host optimizer can write.
    fn host_optimized_fixture(backend: &LlvmCodeGenerator) -> bray_codegen::test_support::CodegenRequestFixture {
        codegen_request_for_target_and_backend(NativeTarget::Aarch64MacOs, backend.identity().clone())
            .with_thin_lto_bitcode()
    }

    struct RecordingBitcodeOptimizer {
        calls: AtomicUsize,
        cancels: bool,
    }

    impl RecordingBitcodeOptimizer {
        const fn new(cancels: bool) -> Self {
            Self { calls: AtomicUsize::new(0), cancels }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::Relaxed)
        }
    }

    impl BackendBitcodeOptimizer for RecordingBitcodeOptimizer {
        fn add_thin_lto_summary(
            &self,
            bitcode: &ArtifactContent,
            _cancellation: &dyn Cancellation,
        ) -> Result<BackendBitcodeOptimizationOutcome, CodegenFailure> {
            self.calls.fetch_add(1, Ordering::Relaxed);

            if self.cancels {
                Ok(BackendBitcodeOptimizationOutcome::Cancelled)
            } else {
                Ok(BackendBitcodeOptimizationOutcome::Complete(bitcode.clone()))
            }
        }
    }

    fn assert_native_object_header(object: &[u8], target: NativeTarget) {
        match target.object_format() {
            ObjectFormat::Elf => {
                assert_eq!(&object[..4], b"\x7fELF", "{}", target.as_str());

                let machine = u16::from_le_bytes([object[18], object[19]]);

                let expected = match target.architecture() {
                    TargetArchitecture::X86_64 => 62,
                    TargetArchitecture::Aarch64 => 183,
                    _ => unreachable!("native target matrix contains only 64-bit architectures"),
                };

                assert_eq!(machine, expected, "{}", target.as_str());
            }
            ObjectFormat::Coff => {
                let machine = u16::from_le_bytes([object[0], object[1]]);

                let expected = match target.architecture() {
                    TargetArchitecture::X86_64 => 0x8664,
                    TargetArchitecture::Aarch64 => 0xaa64,
                    _ => unreachable!("native target matrix contains only 64-bit architectures"),
                };

                assert_eq!(machine, expected, "{}", target.as_str());
            }
            ObjectFormat::MachO => {
                assert_eq!(&object[..4], b"\xcf\xfa\xed\xfe", "{}", target.as_str());

                let cpu = u32::from_le_bytes([object[4], object[5], object[6], object[7]]);

                let expected = match target.architecture() {
                    TargetArchitecture::X86_64 => 0x0100_0007,
                    TargetArchitecture::Aarch64 => 0x0100_000c,
                    _ => unreachable!("native target matrix contains only 64-bit architectures"),
                };

                assert_eq!(cpu, expected, "{}", target.as_str());
            }
            ObjectFormat::WebAssembly | ObjectFormat::Xcoff => {
                unreachable!("native target matrix excludes non-native object formats")
            }
        }
    }

    struct CancelAfter {
        remaining_checks: AtomicUsize,
    }

    impl CancelAfter {
        const fn new(checks: usize) -> Self {
            Self { remaining_checks: AtomicUsize::new(checks) }
        }
    }

    impl Cancellation for CancelAfter {
        fn is_cancelled(&self) -> bool {
            self.remaining_checks
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |remaining| remaining.checked_sub(1))
                .is_err()
        }
    }
}
