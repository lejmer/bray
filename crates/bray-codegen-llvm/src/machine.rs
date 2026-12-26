use std::num::NonZeroU32;

use bray_codegen::{
    CodegenFailure, CodegenTarget, OptimizationLevel as BrayOptimizationLevel, TargetScalarKind, TargetScalarLayout,
};
use bray_target::{
    CodeModel as BrayCodeModel, Endianness as BrayEndianness, ObjectFormat, RelocationModel, TargetArchitecture,
};
use inkwell::OptimizationLevel;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::targets::{ByteOrdering, CodeModel, FileType, RelocMode, Target, TargetMachine, TargetTriple};
use inkwell::types::BasicTypeEnum;
use target_lexicon::{Architecture, BinaryFormat, Endianness, Triple};

use crate::initialization;
use crate::session::LlvmBackendSession;

pub(crate) struct LlvmTargetMachine {
    machine: TargetMachine,
    triple: TargetTriple,
    object_format: ObjectFormat,
}

impl LlvmTargetMachine {
    pub(crate) fn create(target: &CodegenTarget) -> Result<Self, CodegenFailure> {
        let session = LlvmBackendSession::try_new(target, BrayOptimizationLevel::None)?;

        Self::create_for_session(&session)
    }

    pub(crate) fn create_for_session(session: &LlvmBackendSession) -> Result<Self, CodegenFailure> {
        initialization::initialize();

        let target = session.target();

        let triple = TargetTriple::create(target.triple());

        let llvm_target = Target::from_triple(&triple).map_err(CodegenFailure::unbuilt_target)?;

        let relocation = relocation_model(target.relocation_model());
        let code_model = code_model(target.code_model(), target.triple());

        let Some(machine) = llvm_target.create_target_machine(
            &triple,
            target.profile().cpu().as_str(),
            // The CPU name selects every feature.
            "",
            llvm_optimization_level(session.optimization()),
            relocation,
            code_model,
        ) else {
            return Err(CodegenFailure::TargetMachineUnavailable);
        };

        Ok(Self {
            machine,
            triple,
            object_format: target.machine().object_format(),
        })
    }

    pub(crate) const fn object_format(&self) -> ObjectFormat {
        self.object_format
    }

    pub(crate) fn validate_contract(&self, target: &CodegenTarget, context: &Context) {
        let data = self.machine.get_target_data();
        let machine = target.machine();

        assert_eq!(
            data.get_pointer_byte_size(None) * 8,
            u32::from(machine.pointer_width_bits().get()),
            "LLVM data layout pointer width must match native target {:?}",
            target.triple()
        );

        assert_eq!(
            byte_ordering(data.get_byte_ordering()),
            machine.endianness(),
            "LLVM data layout byte order must match native target {:?}",
            target.triple()
        );

        if let Some(layout) = target
            .data_layout()
            .scalars()
            .iter()
            .find(|layout| !scalar_layout_matches(&data, context, **layout))
        {
            panic!(
                "LLVM data layout must match native scalar layout {layout:?} of target {:?}",
                target.triple()
            );
        }
    }

    pub(crate) fn configure_module(&self, module: &Module<'_>) {
        module.set_triple(&self.triple);
        module.set_data_layout(&self.machine.get_target_data().get_data_layout());
    }

    pub(crate) fn target_data(&self) -> inkwell::targets::TargetData {
        self.machine.get_target_data()
    }

    pub(crate) fn run_passes(&self, module: &Module<'_>, pipeline: &str) -> Result<(), CodegenFailure> {
        let options = inkwell::passes::PassBuilderOptions::create();

        module
            .run_passes(pipeline, &self.machine, options)
            .map_err(CodegenFailure::backend_library)
    }

    pub(crate) fn serialize(&self, module: &Module<'_>, file_type: FileType) -> Result<Vec<u8>, CodegenFailure> {
        let (buffer, error) =
            crate::errors::collect_errors(module, || self.machine.write_to_memory_buffer(module, file_type));

        // LLVM still returns machine code for some errors, such as inline assembly without enough registers.
        if let Some(error) = error {
            return Err(CodegenFailure::backend_library(error));
        }

        buffer
            .map(|buffer| buffer.as_slice().to_vec())
            .map_err(CodegenFailure::backend_library)
    }
}

const fn llvm_optimization_level(level: BrayOptimizationLevel) -> OptimizationLevel {
    match level {
        // Fast instruction selection serves development builds as it serves unoptimized ones.
        BrayOptimizationLevel::None | BrayOptimizationLevel::Basic => OptimizationLevel::None,
        BrayOptimizationLevel::Full => OptimizationLevel::Default,
    }
}

pub(crate) fn validate_target_configuration(target: &CodegenTarget) {
    let triple: Triple = target
        .triple()
        .parse()
        .unwrap_or_else(|report| panic!("native target triple {:?} must parse: {report}", target.triple()));

    let machine = target.machine();

    assert_eq!(
        architecture(triple.architecture),
        Some(machine.architecture()),
        "native target triple {triple} must name the machine architecture"
    );

    assert_eq!(
        object_format(triple.binary_format),
        Some(machine.object_format()),
        "native target triple {triple} must name the machine object format"
    );

    assert_eq!(
        triple.pointer_width().map(|width| u16::from(width.bits())),
        Ok(machine.pointer_width_bits().get()),
        "native target triple {triple} must name the machine pointer width"
    );

    assert_eq!(
        triple.endianness().map(endianness),
        Ok(machine.endianness()),
        "native target triple {triple} must name the machine byte order"
    );
}

const fn architecture(architecture: Architecture) -> Option<TargetArchitecture> {
    match architecture {
        Architecture::X86_32(_) => Some(TargetArchitecture::X86),
        Architecture::X86_64 | Architecture::X86_64h => Some(TargetArchitecture::X86_64),
        Architecture::Arm(_) => Some(TargetArchitecture::Arm),
        Architecture::Aarch64(_) => Some(TargetArchitecture::Aarch64),
        Architecture::Riscv32(_) => Some(TargetArchitecture::Riscv32),
        Architecture::Riscv64(_) => Some(TargetArchitecture::Riscv64),
        Architecture::Powerpc64 | Architecture::Powerpc64le => Some(TargetArchitecture::PowerPc64),
        Architecture::Wasm32 => Some(TargetArchitecture::Wasm32),
        Architecture::Wasm64 => Some(TargetArchitecture::Wasm64),
        _ => None,
    }
}

const fn object_format(format: BinaryFormat) -> Option<ObjectFormat> {
    match format {
        BinaryFormat::Coff => Some(ObjectFormat::Coff),
        BinaryFormat::Elf => Some(ObjectFormat::Elf),
        BinaryFormat::Macho => Some(ObjectFormat::MachO),
        BinaryFormat::Wasm => Some(ObjectFormat::WebAssembly),
        BinaryFormat::Xcoff => Some(ObjectFormat::Xcoff),
        _ => None,
    }
}

const fn endianness(endianness: Endianness) -> BrayEndianness {
    match endianness {
        Endianness::Little => BrayEndianness::Little,
        Endianness::Big => BrayEndianness::Big,
    }
}

const fn byte_ordering(ordering: ByteOrdering) -> BrayEndianness {
    match ordering {
        ByteOrdering::LittleEndian => BrayEndianness::Little,
        ByteOrdering::BigEndian => BrayEndianness::Big,
    }
}

fn scalar_layout_matches(data: &inkwell::targets::TargetData, context: &Context, layout: TargetScalarLayout) -> bool {
    let ty: BasicTypeEnum<'_> = match layout.kind() {
        TargetScalarKind::Boolean => context.bool_type().into(),
        TargetScalarKind::Integer(width) => {
            // A 16-bit scalar width is always within LLVM's integer width limit.
            context
                .custom_width_int_type(NonZeroU32::from(width))
                .unwrap_or_else(|error| panic!("a {width}-bit scalar has an LLVM integer type: {error}"))
                .into()
        }
        TargetScalarKind::Float(width) => match width.get() {
            16 => context.f16_type().into(),
            32 => context.f32_type().into(),
            64 => context.f64_type().into(),
            128 => context.f128_type().into(),
            _ => return false,
        },
    };

    data.get_store_size(&ty) == u64::from(layout.size_bytes().get())
        && data.get_abi_alignment(&ty) == u32::from(layout.alignment_bytes().get())
}

const fn relocation_model(model: RelocationModel) -> RelocMode {
    match model {
        RelocationModel::Default => RelocMode::Default,
        RelocationModel::Static => RelocMode::Static,
        RelocationModel::PositionIndependent => RelocMode::PIC,
        RelocationModel::DynamicNoPic => RelocMode::DynamicNoPic,
    }
}

fn code_model(model: BrayCodeModel, triple: &str) -> CodeModel {
    match model {
        BrayCodeModel::Default => CodeModel::Default,
        BrayCodeModel::Small => CodeModel::Small,
        BrayCodeModel::Medium => CodeModel::Medium,
        BrayCodeModel::Large => CodeModel::Large,
        BrayCodeModel::Kernel => CodeModel::Kernel,
        BrayCodeModel::Tiny => {
            panic!("native target {triple:?} must not select the tiny code model, which LLVM code generation lacks")
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_codegen::test_support::codegen_target;

    use super::LlvmTargetMachine;

    #[test]
    fn target_machines_configure_task_local_modules() {
        let target = codegen_target();

        let Ok(machine) = LlvmTargetMachine::create(&target) else {
            panic!("test target must be supported by LLVM");
        };

        let context = inkwell::context::Context::create();
        let module = context.create_module("bray.codegen.test");

        machine.configure_module(&module);

        assert_eq!(
            module.get_triple().as_str(),
            inkwell::targets::TargetTriple::create(target.triple()).as_str()
        );

        assert!(!module.get_data_layout().as_str().is_empty());
    }

    #[test]
    fn inline_assembly_without_enough_registers_fails() {
        let target = codegen_target();

        let machine = LlvmTargetMachine::create(&target).expect("LLVM must support the test target");
        let context = inkwell::context::Context::create();
        let clobbers = (0..16).map(|index| format!(",~{{xmm{index}}}")).collect::<String>();

        let ir = format!(
            "define double @entry() {{\n\
             %value = call double asm sideeffect \"\", \"=x{clobbers}\"()\n\
             ret double %value\n\
             }}"
        );

        let buffer = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "assembly");
        let module = context.create_module_from_ir(buffer).expect("the fixture must parse");

        machine.configure_module(&module);

        let error = machine
            .serialize(&module, inkwell::targets::FileType::Object)
            .expect_err("no register is left for the operand");

        assert!(format!("{error:?}").contains("register"), "{error:?}");
    }
}
