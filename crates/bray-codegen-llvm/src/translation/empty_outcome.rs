use bray_codegen::{CodegenFailure, CodegenMappings};
use bray_runtime_abi::NativeRunState;
use bray_symbols::CallableAbi;
use inkwell::builder::Builder;
use inkwell::intrinsics::Intrinsic;
use inkwell::module::Module;
use inkwell::values::{FunctionValue, PointerValue};

use super::unit::native_run_state_is;

/// States in every function of a module that the outcome it receives is empty, as every caller leaves it.
///
/// LLVM then drops the check after a call that it inlined and that cannot fail. Its pipelines remove such statements at
/// their end, so a module needs them again before each pipeline that inlines more calls.
pub(crate) fn assume_empty_entry_outcomes(
    module: &Module<'_>,
    mappings: &CodegenMappings,
) -> Result<(), CodegenFailure> {
    for symbol in mappings.symbols() {
        let signature = symbol.signature();

        // Native code can call a function of another convention, and it does not make this promise.
        if !signature.has_panic_report_context() || signature.abi() != CallableAbi::Bray {
            continue;
        }

        if let Some(function) = module.get_function(symbol.name().as_str()) {
            assume_empty_entry_outcome(module, function)?;
        }
    }

    Ok(())
}

/// Adds the statement to one function, whose last parameter is the outcome. A declaration has no place for it.
fn assume_empty_entry_outcome<'context>(
    module: &Module<'context>,
    function: FunctionValue<'context>,
) -> Result<(), CodegenFailure> {
    let Some(entry) = function.get_first_basic_block() else {
        return Ok(());
    };

    let first = entry
        .get_first_instruction()
        .expect("a defined function starts with an instruction");

    let outcome = function
        .get_last_param()
        .expect("a function that can fail receives an outcome")
        .into_pointer_value();

    let builder = module.get_context().create_builder();

    builder.position_before(&first);

    assume_empty_outcome(module, &builder, outcome)
}

/// States that an outcome is empty where the builder stands. LLVM removes a later check of its state if nothing can
/// write the outcome in between.
pub(super) fn assume_empty_outcome<'context>(
    module: &Module<'context>,
    builder: &Builder<'context>,
    outcome: PointerValue<'context>,
) -> Result<(), CodegenFailure> {
    // The state is the first field of an outcome.
    let state = builder
        .build_load(module.get_context().i32_type(), outcome, "outcome.expected")
        .map_err(CodegenFailure::backend_library)?
        .into_int_value();

    let empty = native_run_state_is(builder, state, NativeRunState::COMPLETED, "outcome.empty")?;

    let assume = Intrinsic::find("llvm.assume")
        .expect("LLVM supplies assume")
        .get_declaration(module, &[])
        .expect("assume is not overloaded");

    builder
        .build_call(assume, &[empty.into()], "")
        .map_err(CodegenFailure::backend_library)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use bray_codegen::CodegenTarget;
    use bray_target::NativeTarget;
    use inkwell::context::Context;
    use inkwell::memory_buffer::MemoryBuffer;
    use inkwell::module::Module;
    use inkwell::values::AnyValue;

    use crate::machine::LlvmTargetMachine;

    #[test]
    fn an_inlined_call_that_cannot_fail_leaves_no_check() {
        let context = Context::create();

        let module = module(
            &context,
            "define internal i32 @infallible(i32 %value, ptr noalias %outcome) {
              %result = add i32 %value, 1
              ret i32 %result
            }
            declare void @failed()
            define i32 @caller(i32 %value, ptr noalias %outcome) {
              %result = call i32 @infallible(i32 %value, ptr %outcome)
              %state = load i32, ptr %outcome
              %completed = icmp eq i32 %state, 0
              br i1 %completed, label %continue, label %propagate
            propagate:
              call void @failed()
              br label %continue
            continue:
              ret i32 %result
            }",
        );

        let caller = module.get_function("caller").expect("the fixture defines the caller");

        super::assume_empty_entry_outcome(&module, caller).expect("a definition accepts the statement");

        let body = optimized(&module, "caller");

        assert!(!body.contains("@failed"), "{body}");
    }

    #[test]
    fn a_loop_only_checks_the_calls_that_fail() {
        let context = Context::create();

        // The write goes through a pointer that LLVM cannot tell from the outcome, because the call receives both alike.
        let module = module(
            &context,
            "define internal void @append(ptr %data, i64 %index, i64 %limit, ptr %outcome) {
              %fits = icmp ult i64 %index, %limit
              br i1 %fits, label %write, label %fail
            write:
              %address = getelementptr i32, ptr %data, i64 %index
              store i32 65, ptr %address
              br label %normal
            normal:
              ret void
            fail:
              store i32 2, ptr %outcome
              ret void
            }
            declare void @failed()
            define void @caller(ptr %data, i64 %limit, ptr %outcome) {
            entry:
              br label %loop
            loop:
              %index = phi i64 [ 0, %entry ], [ %next, %continue ]
              call void @append(ptr %data, i64 %index, i64 %limit, ptr %outcome)
              %state = load i32, ptr %outcome
              %completed = icmp eq i32 %state, 0
              br i1 %completed, label %continue, label %propagate
            continue:
              %next = add i64 %index, 1
              %more = icmp ne i64 %next, 4096
              br i1 %more, label %loop, label %done
            propagate:
              call void @failed()
              br label %done
            done:
              ret void
            }",
        );

        let append = module.get_function("append").expect("the fixture defines the callee");

        let normal = append
            .get_basic_blocks()
            .into_iter()
            .find(|block| block.get_name().to_bytes() == b"normal")
            .expect("the fixture has a normal return");

        let builder = context.create_builder();

        builder.position_before(&normal.get_first_instruction().expect("a block returns"));

        let outcome = append
            .get_last_param()
            .expect("the callee receives an outcome")
            .into_pointer_value();

        super::assume_empty_outcome(&module, &builder, outcome).expect("a return accepts the statement");

        let body = optimized(&module, "caller");

        assert!(!body.contains("load "), "{body}");
        assert!(body.contains("store i32 2, ptr %outcome"), "{body}");
        assert!(body.contains("@failed"), "{body}");
    }

    fn module<'context>(context: &'context Context, ir: &str) -> Module<'context> {
        let buffer = MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "fixture");

        context.create_module_from_ir(buffer).expect("fixture IR is valid")
    }

    /// Returns a function as LLVM leaves it after it optimized the module.
    fn optimized(module: &Module<'_>, function: &str) -> String {
        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);
        let machine = LlvmTargetMachine::create(&target).expect("native target is supported");

        machine.configure_module(module);
        module.verify().expect("the statement is valid LLVM");
        machine.run_passes(module, "default<O2>").expect("the fixture optimizes");

        module
            .get_function(function)
            .expect("the fixture defines the function")
            .print_to_string()
            .to_string()
    }
}
