use bray_base::Cancellation;
use bray_codegen::{
    ArtifactContent, BackendArtifactKind, BackendBitcodeOptimizationOutcome, BackendBitcodeOptimizer, CodegenFailure,
};
use bray_target::ObjectFormat;
use inkwell::context::Context;
use inkwell::module::Module;

use crate::machine::LlvmTargetMachine;

/// LLVM stores the bitcode that its embedding pass writes in this global.
const EMBEDDED_BITCODE_GLOBAL: &str = "llvm.embedded.object";

/// Parses complete bitcode bytes, preserving LLVM's rejection report for external inputs.
pub fn parse_bitcode<'context>(bytes: &[u8], context: &'context Context) -> Result<Module<'context>, CodegenFailure> {
    let buffer = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range(bytes, "bitcode module");

    Module::parse_bitcode_from_buffer(&buffer, context).map_err(CodegenFailure::backend_library)
}

/// Serializes an LLVM module to bitcode bytes.
pub fn bitcode_bytes(module: &Module<'_>) -> Vec<u8> {
    module.write_bitcode_to_memory().as_slice().to_vec()
}

/// Links bitcode units of one target into one module.
pub(crate) fn merge_modules<'context>(
    units: &[&[u8]],
    context: &'context Context,
    cancellation: &dyn Cancellation,
) -> Result<Option<Module<'context>>, CodegenFailure> {
    let merged = context.create_module("bray.library.units");

    for (ordinal, unit) in units.iter().enumerate() {
        if cancellation.is_cancelled() {
            return Ok(None);
        }

        let module = parse_bitcode(unit, context)?;

        // The empty module has no target yet, and LLVM warns when the targets of linked modules differ.
        if ordinal == 0 {
            merged.set_triple(&module.get_triple());
            merged.set_data_layout(&module.get_data_layout());
        }

        merged.link_in_module(module).map_err(CodegenFailure::backend_library)?;
    }

    Ok(Some(merged))
}

/// Serializes a module with the summary and hash that thin link-time optimization needs.
///
/// LLVM's C interface writes a summary only through its embedding pass, which supports ELF and COFF. The host optimizer
/// covers Mach-O.
pub(crate) fn thin_lto_bitcode(
    machine: &LlvmTargetMachine,
    module: &Module<'_>,
    object_format: ObjectFormat,
    host: Option<&dyn BackendBitcodeOptimizer>,
    cancellation: &dyn Cancellation,
) -> Result<BackendBitcodeOptimizationOutcome, CodegenFailure> {
    if matches!(object_format, ObjectFormat::Elf | ObjectFormat::Coff) {
        // The pass adds a global, so it runs on a copy and other artifacts of the module stay as they were.
        let embedding = module.clone();

        // The summary refers to symbols by identities that a separate pass assigns.
        machine.run_passes(&embedding, "assign-guid,embed-bitcode<thinlto>")?;

        let initializer = embedding
            .get_global(EMBEDDED_BITCODE_GLOBAL)
            .and_then(|global| global.get_initializer())
            .expect("LLVM's embedding pass must define the embedded bitcode")
            .into_array_value();

        let bytes = initializer
            .as_const_string()
            .expect("LLVM's embedding pass must define the embedded bitcode as bytes");

        return content(bytes).map(BackendBitcodeOptimizationOutcome::Complete);
    }

    host.ok_or(CodegenFailure::InvalidConfiguration)?
        .add_thin_lto_summary(&content(bitcode_bytes(module))?, cancellation)
}

fn content(bytes: impl Into<std::sync::Arc<[u8]>>) -> Result<ArtifactContent, CodegenFailure> {
    ArtifactContent::try_memory(bytes)
        .map_err(|cause| CodegenFailure::invalid_artifact_content(BackendArtifactKind::BackendBitcode, cause))
}

#[cfg(test)]
mod tests {
    use bray_codegen::{BackendBitcodeOptimizationOutcome, CodeGenerator, CodegenFailure, CodegenTarget};
    use bray_target::{NativeTarget, ObjectFormat};
    use bray_testing::TemporaryFile;
    use inkwell::context::Context;
    use inkwell::memory_buffer::MemoryBuffer;
    use inkwell::module::Module;

    use super::{bitcode_bytes, parse_bitcode};
    use crate::LlvmCodeGenerator;
    use crate::machine::LlvmTargetMachine;

    /// Serializes a unit with symbol identities, as the backend publishes library bitcode.
    fn unit(target: &CodegenTarget, name: &str, ir: &str) -> Vec<u8> {
        let context = Context::create();
        let buffer = MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "library unit");
        let module = context.create_module_from_ir(buffer).expect("fixture IR is valid");
        let machine = LlvmTargetMachine::create(target).expect("native target is supported");

        module.set_source_file_name(name);
        machine.configure_module(&module);

        machine
            .run_passes(&module, "assign-guid")
            .expect("symbol identities can be assigned");

        bitcode_bytes(&module)
    }

    fn merge(target: &CodegenTarget, units: &[&[u8]]) -> Result<Vec<u8>, CodegenFailure> {
        let backend = LlvmCodeGenerator::try_new().expect("LLVM backend constants must be valid");

        match backend.merge_bitcode(target, units, &|| false)? {
            BackendBitcodeOptimizationOutcome::Complete(content) => {
                Ok(content.read_shared().expect("merged bitcode is in memory").to_vec())
            }
            BackendBitcodeOptimizationOutcome::Cancelled => panic!("nothing cancels the merge"),
        }
    }

    #[test]
    fn merged_units_keep_every_definition_and_separate_private_names() {
        for native in NativeTarget::ALL {
            if native.object_format() == ObjectFormat::MachO {
                continue;
            }

            let target = CodegenTarget::for_native(native);

            let first = unit(
                &target,
                "first unit",
                "define internal i32 @helper() noinline { ret i32 1 }
                 define i32 @first() { %value = call i32 @helper() ret i32 %value }",
            );

            let second = unit(
                &target,
                "second unit",
                "declare i32 @first()
                 define internal i32 @helper() noinline { %value = call i32 @first() ret i32 %value }
                 define i32 @second() { %value = call i32 @helper() ret i32 %value }",
            );

            let units = [first.as_slice(), second.as_slice()];
            let merged = merge(&target, &units).expect("compatible units merge");

            assert_eq!(merged, merge(&target, &units).expect("compatible units merge"), "{native:?}");

            let context = Context::create();
            let module = parse_bitcode(&merged, &context).expect("merged bitcode parses");
            let input = parse_bitcode(&first, &context).expect("unit bitcode parses");

            module.verify().expect("merged bitcode verifies");

            assert_eq!(module.get_triple(), input.get_triple(), "{native:?}");

            assert_eq!(
                module.get_data_layout().as_str(),
                input.get_data_layout().as_str(),
                "{native:?}"
            );

            let defined = module
                .get_functions()
                .filter(|function| function.count_basic_blocks() > 0)
                .map(|function| function.get_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>();

            assert_eq!(defined.len(), 4, "{native:?}: {defined:?}");
            assert!(defined.iter().any(|name| name == "first"));
            assert!(defined.iter().any(|name| name == "second"));

            let text = module.print_to_string().to_string();

            let identities = text
                .lines()
                .filter(|line| line.starts_with('!') && line.contains(" = !{i64 "))
                .filter_map(|line| line.split_once(" = "))
                .map(|(_, identity)| identity)
                .collect::<std::collections::BTreeSet<_>>();

            assert_eq!(
                identities.len(),
                4,
                "{native:?}: private functions must keep separate identities:\n{text}"
            );

            assert!(
                module.get_global(super::EMBEDDED_BITCODE_GLOBAL).is_none(),
                "the embedding pass must not leave its global in the bitcode"
            );
        }
    }

    #[test]
    fn conflicting_units_report_the_linker_failure() {
        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);
        let duplicate = unit(&target, "unit", "define i32 @duplicate() { ret i32 1 }");

        let error = merge(&target, &[&duplicate, &duplicate]).expect_err("two strong definitions conflict");

        let CodegenFailure::BackendLibrary { report } = error else {
            panic!("a rejected merge must report the backend library: {error:?}");
        };

        assert!(format!("{report:?}").contains("duplicate"), "{report:?}");
    }

    #[test]
    fn a_cancelled_merge_publishes_nothing() {
        let backend = LlvmCodeGenerator::try_new().expect("LLVM backend constants must be valid");
        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);
        let bytes = unit(&target, "unit", "define i32 @only() { ret i32 1 }");

        assert!(matches!(
            backend.merge_bitcode(&target, &[&bytes], &|| true),
            Ok(BackendBitcodeOptimizationOutcome::Cancelled)
        ));
    }

    #[test]
    fn serialized_bitcode_excludes_the_memory_buffer_terminator() {
        let context = Context::create();
        let module = context.create_module("bitcode.serialization");
        let bytes = bitcode_bytes(&module);

        assert_eq!(bytes.len() % 4, 0);

        let file = TemporaryFile::write("serialization.bc", &bytes);

        let buffer = MemoryBuffer::create_from_file(file.path())
            .unwrap_or_else(|error| panic!("serialized bitcode must be readable: {error}"));

        assert!(Module::parse_bitcode_from_buffer(&buffer, &context).is_ok());
    }
}
