use bray_codegen::{CodegenFailure, CodegenOptions, CodegenRequest, LinkableArtifactKind, SizePreference};
use bray_symbols::ProductKind;
use inkwell::GlobalVisibility;
use inkwell::module::{Linkage, Module};

use crate::machine::LlvmTargetMachine;

pub(crate) fn optimize_module(
    module: &Module<'_>,
    machine: &LlvmTargetMachine,
    request: CodegenRequest<'_>,
) -> Result<(), CodegenFailure> {
    let Some(pipeline) = optimization_pipeline(*request.options(), link_time_optimization_follows(request)) else {
        return Ok(());
    };

    if request.options().size_preference() == SizePreference::None {
        inline_by_size(module, machine)?;
    }

    machine.run_passes(module, pipeline)
}

/// Inlines the calls of a module without regard to how many callers a function has.
///
/// LLVM gives a local function with one caller a bonus that lets it inline a function of almost any size. A short
/// function with a rare large part, such as a push that sometimes grows its buffer, then becomes too large for its own
/// callers. The usual pipeline comes after this and still gives the bonus to the functions that are left.
fn inline_by_size(module: &Module<'_>, machine: &LlvmTargetMachine) -> Result<(), CodegenFailure> {
    let local = module
        .get_functions()
        .filter(|function| function.count_basic_blocks() > 0)
        .map(|function| (function, function.get_linkage()))
        .filter(|(_, linkage)| matches!(linkage, Linkage::Internal | Linkage::Private))
        .collect::<Vec<_>>();

    // LLVM can only know all callers of a function that is local.
    for (function, _) in &local {
        function.set_linkage(Linkage::External);
        function.as_global_value().set_visibility(GlobalVisibility::Hidden);
    }

    let result = machine.run_passes(module, INLINING);

    for (function, linkage) in local {
        function.as_global_value().set_visibility(GlobalVisibility::Default);
        function.set_linkage(linkage);
    }

    result
}

/// Whether the linker optimizes the code of the unit again, together with the rest of the program.
fn link_time_optimization_follows(request: CodegenRequest<'_>) -> bool {
    // A library also publishes its units for other products, so it optimizes them as far as it can.
    request.product() != ProductKind::Library
        && request
            .artifacts()
            .linkable_artifact()
            .is_some_and(|linkable| linkable.kind() == LinkableArtifactKind::BackendBitcode)
}

/// Inlines calls from the innermost functions to the outermost, and simplifies each function before its callers see it.
macro_rules! inlining {
    () => {
        concat!(
            "inferattrs,",
            "cgscc(inline,function-attrs,function(",
            "simplifycfg,sroa,early-cse<memssa>,instcombine<no-verify-fixpoint>,dse,simplifycfg",
            "))",
        )
    };
}

const INLINING: &str = inlining!();

/// Prepares a unit for link-time optimization, which repeats everything that this leaves out.
///
/// Inlining and removing what it makes redundant lets the linker see small functions. It also saves the linker work.
/// The global value numbering forwards the empty call outcomes, which the passes before it cannot do across a loop.
const LINK_TIME_PREPARATION: &str =
    concat!("globaldce,", inlining!(), ",globaldce,function(gvn,simplifycfg),hotcoldsplit");

const fn optimization_pipeline(options: CodegenOptions, link_time_optimization: bool) -> Option<&'static str> {
    if !options.runs_backend_optimizations() {
        return None;
    }

    Some(match options.size_preference() {
        SizePreference::MinimumSize => "default<Oz>",
        SizePreference::Size => "default<Os>",
        SizePreference::None if link_time_optimization => LINK_TIME_PREPARATION,
        // Expose small successful paths to inlining while retaining cold panic construction.
        SizePreference::None => "default<O2>,hotcoldsplit",
    })
}

#[cfg(test)]
mod tests {
    use bray_codegen::{CodegenOptions, CodegenTarget, DebugInformationMode, OptimizationLevel, SizePreference};
    use bray_target::NativeTarget;
    use inkwell::context::Context;
    use inkwell::memory_buffer::MemoryBuffer;
    use inkwell::module::Linkage;
    use inkwell::values::AnyValue;

    use super::{LINK_TIME_PREPARATION, inline_by_size, optimization_pipeline};
    use crate::machine::LlvmTargetMachine;

    #[test]
    fn optimization_intent_selects_canonical_llvm_pipelines() {
        assert_eq!(
            optimization_pipeline(options(OptimizationLevel::None, SizePreference::None), false),
            None
        );

        assert_eq!(
            optimization_pipeline(options(OptimizationLevel::Basic, SizePreference::None), false),
            None
        );

        assert_eq!(
            optimization_pipeline(options(OptimizationLevel::Full, SizePreference::None), false),
            Some("default<O2>,hotcoldsplit")
        );

        assert_eq!(
            optimization_pipeline(options(OptimizationLevel::Full, SizePreference::Size), false),
            Some("default<Os>")
        );

        assert_eq!(
            optimization_pipeline(options(OptimizationLevel::Basic, SizePreference::MinimumSize), false),
            Some("default<Oz>")
        );
    }

    #[test]
    fn units_that_the_linker_optimizes_again_are_only_prepared() {
        assert_eq!(
            optimization_pipeline(options(OptimizationLevel::Full, SizePreference::None), true),
            Some(LINK_TIME_PREPARATION)
        );

        assert_eq!(
            optimization_pipeline(options(OptimizationLevel::None, SizePreference::None), true),
            None
        );
    }

    #[test]
    fn a_rare_large_part_with_one_caller_does_not_keep_its_caller_out_of_other_functions() {
        // The volatile writes make the growth too large to copy into both callers of the push.
        let growth = "store volatile i64 0, ptr %buffer\n".repeat(100);

        let ir = format!(
            "define internal void @grow(ptr %buffer) {{
                {growth}
                ret void
            }}

            define internal void @push(ptr %buffer, i1 %full, i8 %value) {{
                br i1 %full, label %grows, label %stores
            grows:
                call void @grow(ptr %buffer)
                br label %stores
            stores:
                %data = load ptr, ptr %buffer
                store i8 %value, ptr %data
                ret void
            }}

            define void @first(ptr %buffer, i1 %full) {{
                call void @push(ptr %buffer, i1 %full, i8 1)
                ret void
            }}

            define void @second(ptr %buffer, i1 %full) {{
                call void @push(ptr %buffer, i1 %full, i8 2)
                ret void
            }}"
        );

        let context = Context::create();
        let buffer = MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "fixture");
        let module = context.create_module_from_ir(buffer).expect("fixture IR is valid");
        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);
        let machine = LlvmTargetMachine::create(&target).expect("native target is supported");

        machine.configure_module(&module);
        inline_by_size(&module, &machine).expect("the calls of the fixture inline");

        let push = module.get_function("push").expect("only the usual pipeline removes functions");

        assert_eq!(push.get_linkage(), Linkage::Internal);

        machine.run_passes(&module, "default<O2>").expect("the fixture optimizes");

        for caller in ["first", "second"] {
            let body = module
                .get_function(caller)
                .expect("the fixture defines the caller")
                .print_to_string()
                .to_string();

            assert!(!body.contains("@push"), "{body}");
            assert!(body.contains("@grow"), "{body}");
        }
    }

    const fn options(optimization: OptimizationLevel, size_preference: SizePreference) -> CodegenOptions {
        CodegenOptions::new(
            optimization,
            size_preference,
            DebugInformationMode::None,
            bray_codegen::ReproducibilityLevel::ByteForByte,
            bray_codegen::RuntimeObservationMode::None,
        )
    }
}
