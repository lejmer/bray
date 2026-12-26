use std::collections::{HashMap, HashSet};

use bray_codegen::{CodegenFailure, CodegenOptions, CodegenRequest, LinkableArtifactKind, SizePreference};
use bray_symbols::ProductKind;
use inkwell::GlobalVisibility;
use inkwell::module::{Linkage, Module};
use inkwell::values::{CallSiteValue, FunctionValue, InstructionValue};

use super::choice::add_without_jumps;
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
        return optimize_for_speed(module, machine, pipeline);
    }

    machine.run_passes(module, pipeline)
}

/// The most instructions of a function that is worth copying into its callers, whatever it calls.
///
/// A longer function gains more from a part of its own that joins it than from the copies. The performance corpus is
/// fastest with a limit between 35 and 50.
const SHORT_FUNCTION: usize = 40;

/// Runs a pipeline so that a rare large part, such as the growth of a buffer, does not make a short function large.
///
/// LLVM gives the call of a local function with one caller a bonus that lets it inline a function of almost any size.
/// The caller can then become too large for its own callers. So the first round inlines without the bonus. The pipeline
/// gives it afterwards, but not in a short function that other units can call and may still copy.
fn optimize_for_speed(module: &Module<'_>, machine: &LlvmTargetMachine, pipeline: &str) -> Result<(), CodegenFailure> {
    let local = module
        .get_functions()
        .map(|function| (function, function.get_linkage()))
        .filter(|(function, linkage)| {
            function.count_basic_blocks() > 0 && matches!(linkage, Linkage::Internal | Linkage::Private)
        })
        .collect::<HashMap<_, _>>();

    // LLVM can only know all callers of a function that is local.
    for function in local.keys() {
        function.set_linkage(Linkage::External);
        function.as_global_value().set_visibility(GlobalVisibility::Hidden);
    }

    machine.run_passes(module, INLINING)?;
    add_without_jumps(module)?;

    // LLVM removes the copy of another unit's function when it has inlined all calls of it.
    let called = module
        .get_functions()
        .filter(|function| !local.contains_key(function) && instructions(*function).nth(SHORT_FUNCTION).is_none())
        .flat_map(instructions)
        .filter_map(|instruction| CallSiteValue::try_from(instruction).ok()?.get_called_fn_value())
        .collect::<HashSet<_>>();

    let (kept, joinable) = local
        .into_iter()
        .partition::<Vec<_>, _>(|(function, _)| called.contains(function));

    restore_linkage(joinable);
    machine.run_passes(module, pipeline)?;

    restore_linkage(kept);

    machine.run_passes(module, "globaldce")
}

fn instructions<'context>(function: FunctionValue<'context>) -> impl Iterator<Item = InstructionValue<'context>> {
    function.get_basic_block_iter().flat_map(|block| block.get_instructions())
}

fn restore_linkage(functions: Vec<(FunctionValue<'_>, Linkage)>) {
    for (function, linkage) in functions {
        function.as_global_value().set_visibility(GlobalVisibility::Default);
        function.set_linkage(linkage);
    }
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
    use inkwell::module::{Linkage, Module};
    use inkwell::values::CallSiteValue;

    use super::{LINK_TIME_PREPARATION, instructions, optimization_pipeline, optimize_for_speed};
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
    fn copies_of_functions_from_other_units_can_go_away_while_calls_are_inlined() {
        let copies = (0..100)
            .map(|index| {
                format!(
                    "define available_externally i64 @copy{index}(i64 %value) {{
                        %next = add i64 %value, {index}
                        ret i64 %next
                    }}

                    define i64 @caller{index}(i64 %value) {{
                        %result = call i64 @copy{index}(i64 %value)
                        ret i64 %result
                    }}
                    "
                )
            })
            .collect::<String>();

        let context = Context::create();
        let module = optimized(&context, &copies);

        assert!(module.get_function("copy0").is_none(), "its only caller holds the body");
        assert_eq!(module.get_functions().count(), 100);
    }

    #[test]
    fn a_rare_large_part_stays_out_of_a_short_function_that_others_call() {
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
            }}

            define internal void @grow_shared(ptr %buffer) {{
                {growth}
                ret void
            }}

            define void @reserve(ptr %buffer, i1 %full) {{
                br i1 %full, label %grows, label %fits
            grows:
                call void @grow_shared(ptr %buffer)
                br label %fits
            fits:
                ret void
            }}"
        );

        let context = Context::create();
        let module = optimized(&context, &ir);

        assert!(module.get_function("push").is_none(), "both callers hold a copy");

        for (caller, callee) in [
            ("first", "grow"),
            ("second", "grow"),
            ("reserve", "grow_shared"),
        ] {
            let [caller, callee] = [caller, callee]
                .map(|name| module.get_function(name).unwrap_or_else(|| panic!("the module keeps `{name}`")));

            let calls = instructions(caller)
                .filter_map(|instruction| CallSiteValue::try_from(instruction).ok()?.get_called_fn_value())
                .collect::<Vec<_>>();

            assert_eq!(calls, [callee]);
            assert_eq!(callee.get_linkage(), Linkage::Internal);
        }
    }

    fn optimized<'context>(context: &'context Context, ir: &str) -> Module<'context> {
        let buffer = MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "fixture");
        let module = context.create_module_from_ir(buffer).expect("fixture IR is valid");
        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);
        let machine = LlvmTargetMachine::create(&target).expect("native target is supported");

        machine.configure_module(&module);
        optimize_for_speed(&module, &machine, "default<O2>").expect("the fixture optimizes");

        module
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
