use bray_codegen::{CodegenFailure, CodegenMappings};
use bray_runtime_abi::NativeRunState;
use bray_symbols::CallableAbi;
use inkwell::intrinsics::Intrinsic;
use inkwell::module::Module;
use inkwell::values::FunctionValue;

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

    let context = module.get_context();
    let builder = context.create_builder();

    builder.position_before(&first);

    // The state is the first field of an outcome.
    let state = builder
        .build_load(context.i32_type(), outcome, "outcome.entry")
        .map_err(CodegenFailure::backend_library)?
        .into_int_value();

    let empty = native_run_state_is(&builder, state, NativeRunState::COMPLETED, "outcome.empty")?;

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
    use inkwell::values::AnyValue;

    use crate::machine::LlvmTargetMachine;

    #[test]
    fn an_inlined_call_that_cannot_fail_leaves_no_check() {
        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);
        let machine = LlvmTargetMachine::create(&target).expect("native target is supported");
        let context = Context::create();

        let ir = "define internal i32 @infallible(i32 %value, ptr noalias %outcome) {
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
            }";

        let buffer = MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "caller");
        let module = context.create_module_from_ir(buffer).expect("fixture IR is valid");

        machine.configure_module(&module);

        let caller = module.get_function("caller").expect("the fixture defines the caller");

        super::assume_empty_entry_outcome(&module, caller).expect("a definition accepts the statement");

        module.verify().expect("the statement is valid LLVM");

        machine.run_passes(&module, "default<O2>").expect("the fixture optimizes");

        let body = caller.print_to_string().to_string();

        assert!(!body.contains("@failed"), "{body}");
    }
}
