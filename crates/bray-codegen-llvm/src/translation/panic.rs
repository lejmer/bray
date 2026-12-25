use bray_codegen::{CodegenFailure, CodegenMappings, CodegenSymbolKey, CodegenTarget};
use bray_runtime_abi::NativeRunState;
use bray_runtime_interface::{RuntimeAbiRole, RuntimeAbiVersion};
use bray_symbols::CallableAbi;
use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::intrinsics::Intrinsic;
use inkwell::module::Module;
use inkwell::types::StructType;
use inkwell::values::{BasicValueEnum, FunctionValue, PointerValue};

use super::unit::{native_run_outcome, native_run_state_is};

/// Branches to `failed` when `condition` holds, weighting the failure as cold.
pub(crate) fn build_failure_branch<'context>(
    context: &'context Context,
    builder: &Builder<'context>,
    condition: inkwell::values::IntValue<'context>,
    failed: BasicBlock<'context>,
    continued: BasicBlock<'context>,
) -> Result<(), CodegenFailure> {
    let branch = builder
        .build_conditional_branch(condition, failed, continued)
        .map_err(CodegenFailure::backend_library)?;

    let weight = context.i32_type();

    let weights = context.metadata_node(&[
        context.metadata_string("branch_weights").into(),
        weight.const_int(1, false).into(),
        weight.const_int(2000, false).into(),
    ]);

    branch
        .set_metadata(weights, context.get_kind_id("prof"))
        .expect("conditional branches accept branch weights");

    Ok(())
}

pub(crate) fn branch_on_pending_outcome<'context>(
    context: &'context Context,
    builder: &Builder<'context>,
    ty: StructType<'context>,
    storage: PointerValue<'context>,
) -> Result<(BasicValueEnum<'context>, BasicBlock<'context>, BasicBlock<'context>), CodegenFailure> {
    let outcome = builder
        .build_load(ty, storage, "call.panic.report")
        .map_err(CodegenFailure::backend_library)?;

    let (state, _) = native_run_outcome(builder, outcome)?;

    let report = builder
        .build_extract_value(outcome.into_struct_value(), 2, "call.report")
        .map_err(CodegenFailure::backend_library)?;

    let completed = native_run_state_is(builder, state, NativeRunState::COMPLETED, "call.completed")?;

    let function = builder
        .get_insert_block()
        .and_then(BasicBlock::get_parent)
        .expect("LLVM translation requires an established mapping or value");

    let propagate = context.append_basic_block(function, "call.panic.propagate");
    let continued = context.append_basic_block(function, "call.panic.continue");
    let inspect = context.append_basic_block(function, "call.outcome.inspect");
    let cancelled = context.append_basic_block(function, "call.cancelled.propagate");

    let failed = builder
        .build_not(completed, "call.failed")
        .map_err(CodegenFailure::backend_library)?;

    build_failure_branch(context, builder, failed, inspect, continued)?;

    builder.position_at_end(inspect);

    let cancellation = native_run_state_is(builder, state, NativeRunState::CANCELLED, "call.cancelled")?;

    builder
        .build_conditional_branch(cancellation, cancelled, propagate)
        .map_err(CodegenFailure::backend_library)?;

    builder.position_at_end(propagate);

    Ok((report, continued, cancelled))
}

pub(crate) fn merge_pending_outcomes<'context>(
    module: &Module<'context>,
    context: &'context Context,
    builder: &Builder<'context>,
    target: &CodegenTarget,
    runtime_abi: RuntimeAbiVersion,
    destination: PointerValue<'context>,
    secondary: PointerValue<'context>,
) -> Result<(), CodegenFailure> {
    let ty = crate::native::run_outcome_type(context, target);

    let load_field = |pointer, index, name| {
        let field = builder
            .build_struct_gep(ty, pointer, index, name)
            .map_err(CodegenFailure::backend_library)?;

        let value = builder
            .build_load(
                ty.get_field_type_at_index(index).expect("native outcome field exists"),
                field,
                name,
            )
            .map_err(CodegenFailure::backend_library)?;

        Ok::<_, CodegenFailure>((field, value))
    };

    let (state, first_state) = load_field(destination, 0, "outcome.first.state")?;

    let (_, second_state) = load_field(secondary, 0, "outcome.second.state")?;

    let first_panicked = native_run_state_is(
        builder,
        first_state.into_int_value(),
        NativeRunState::PANICKED,
        "outcome.first.panicked",
    )?;

    let second_completed = native_run_state_is(
        builder,
        second_state.into_int_value(),
        NativeRunState::COMPLETED,
        "outcome.second.completed",
    )?;

    let keep_first = builder
        .build_or(first_panicked, second_completed, "outcome.keep.first")
        .map_err(CodegenFailure::backend_library)?;

    let selected = builder
        .build_select(keep_first, first_state, second_state, "outcome.state")
        .map_err(CodegenFailure::backend_library)?;

    builder.build_store(state, selected).map_err(CodegenFailure::backend_library)?;

    let (payload, first_payload) = load_field(destination, 1, "outcome.first.payload")?;

    let (_, second_payload) = load_field(secondary, 1, "outcome.second.payload")?;

    let selected = builder
        .build_select(keep_first, first_payload, second_payload, "outcome.payload")
        .map_err(CodegenFailure::backend_library)?;

    builder
        .build_store(payload, selected)
        .map_err(CodegenFailure::backend_library)?;

    let first_report = builder
        .build_struct_gep(ty, destination, 2, "outcome.first.report")
        .map_err(CodegenFailure::backend_library)?;

    let second_report = builder
        .build_struct_gep(ty, secondary, 2, "outcome.second.report")
        .map_err(CodegenFailure::backend_library)?;

    suppress_report_slot(module, context, builder, target, runtime_abi, first_report, second_report)?;

    builder
        .build_store(secondary, ty.const_zero())
        .map_err(CodegenFailure::backend_library)?;

    Ok(())
}

/// Attaches an owned incident to a retained report in place, leaving the incident slot empty.
pub(crate) fn suppress_report_slot<'context>(
    module: &Module<'context>,
    context: &'context Context,
    builder: &Builder<'context>,
    target: &CodegenTarget,
    runtime_abi: RuntimeAbiVersion,
    report: PointerValue<'context>,
    incident: PointerValue<'context>,
) -> Result<(), CodegenFailure> {
    let function = builder
        .get_insert_block()
        .and_then(BasicBlock::get_parent)
        .expect("LLVM report suppression requires an active function");

    let suppress = context.append_basic_block(function, "report.suppress");
    let finished = context.append_basic_block(function, "report.suppressed");

    // An empty incident owns nothing, so the retained report is already complete.
    let owned = report_slot_has_ownership(context, builder, incident)?;

    builder
        .build_conditional_branch(owned, suppress, finished)
        .map_err(CodegenFailure::backend_library)?;

    builder.position_at_end(suppress);

    let role = RuntimeAbiRole::PanicReportSuppression;
    let runtime = crate::native::declare_runtime_function(module, context, target, role)?;

    crate::native::invoke_function(
        context,
        builder,
        target,
        &CodegenSymbolKey::Runtime(bray_ir::MirRuntimeReference::new(role, runtime_abi)),
        runtime,
        &[report.into(), incident.into()],
        "report.suppression",
    )?;

    builder
        .build_unconditional_branch(finished)
        .map_err(CodegenFailure::backend_library)?;

    builder.position_at_end(finished);

    Ok(())
}

/// What the consumption of a report does before it destroys the report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReportConsumption {
    /// Write the report to the panic sink, because no code can receive it.
    Report,
    /// Write nothing, because other code reports the failure.
    Discard,
}

/// Destroys an owned report and leaves the slot empty. Reports it first if no code can receive it.
pub(crate) fn consume_report_slot<'context>(
    module: &Module<'context>,
    context: &'context Context,
    builder: &Builder<'context>,
    target: &CodegenTarget,
    runtime_abi: RuntimeAbiVersion,
    report: PointerValue<'context>,
    reporting: ReportConsumption,
) -> Result<(), CodegenFailure> {
    let function = builder
        .get_insert_block()
        .and_then(BasicBlock::get_parent)
        .expect("LLVM report consumption requires an active function");

    let consume = context.append_basic_block(function, "report.consume");
    let finished = context.append_basic_block(function, "report.consumed");

    // An empty report owns nothing, so there is nothing to report.
    let owned = report_slot_has_ownership(context, builder, report)?;

    builder
        .build_conditional_branch(owned, consume, finished)
        .map_err(CodegenFailure::backend_library)?;

    builder.position_at_end(consume);

    let role = RuntimeAbiRole::ReportConsumer;
    let runtime = crate::native::declare_runtime_function(module, context, target, role)?;

    let reporting = context
        .i32_type()
        .const_int(u64::from(reporting == ReportConsumption::Report), false);

    crate::native::invoke_function(
        context,
        builder,
        target,
        &CodegenSymbolKey::Runtime(bray_ir::MirRuntimeReference::new(role, runtime_abi)),
        runtime,
        &[report.into(), reporting.into()],
        "report.consumption",
    )?;

    clear_report_slot(context, builder, report)?;

    builder
        .build_unconditional_branch(finished)
        .map_err(CodegenFailure::backend_library)?;

    builder.position_at_end(finished);

    Ok(())
}

// Primary, provider, incident chain and unused reservation own independent resources. A
// report whose ownership fields are zero is empty, whatever its other header fields hold.
const REPORT_OWNERSHIP_FIELDS: [u32; 4] = [
    bray_runtime_interface::NATIVE_PANIC_REPORT_PRIMARY_PRESENT,
    bray_runtime_interface::NATIVE_PANIC_REPORT_PROVIDER_CALLBACKS,
    bray_runtime_interface::NATIVE_PANIC_REPORT_INCIDENT_COUNT,
    bray_runtime_interface::NATIVE_PANIC_REPORT_RESERVED,
];

/// Leaves a report slot empty without rewriting its non-owning header fields.
pub(crate) fn clear_report_slot<'context>(
    context: &'context Context,
    builder: &Builder<'context>,
    report: PointerValue<'context>,
) -> Result<(), CodegenFailure> {
    let ty = crate::native::panic_report_type(context);

    for index in REPORT_OWNERSHIP_FIELDS {
        let field = builder
            .build_struct_gep(ty, report, index, "report.ownership.clear")
            .map_err(CodegenFailure::backend_library)?;

        let zero = ty
            .get_field_type_at_index(index)
            .expect("report ownership field exists")
            .const_zero();

        builder.build_store(field, zero).map_err(CodegenFailure::backend_library)?;
    }

    Ok(())
}

/// States in every function of a module that the outcome it receives is empty, as every caller leaves it.
///
/// LLVM then drops the check after a call that it inlined and that cannot fail. This prepares a module for link-time
/// optimization, because LLVM removed the statements of the returns at the end of the previous optimization. A module
/// that still has those must not get this one. LLVM would derive them from it and drop them before it inlines the
/// function, although only they hold after a write that could reach the outcome as far as LLVM knows.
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
pub(crate) fn assume_empty_outcome<'context>(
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

/// Leaves a run outcome completed, without payload and with an empty report.
pub(crate) fn clear_outcome_slot<'context>(
    context: &'context Context,
    builder: &Builder<'context>,
    target: &CodegenTarget,
    outcome: PointerValue<'context>,
) -> Result<(), CodegenFailure> {
    let ty = crate::native::run_outcome_type(context, target);

    for index in [0, 1] {
        let field = builder
            .build_struct_gep(ty, outcome, index, "outcome.clear")
            .map_err(CodegenFailure::backend_library)?;

        let zero = ty
            .get_field_type_at_index(index)
            .expect("native outcome field exists")
            .const_zero();

        builder.build_store(field, zero).map_err(CodegenFailure::backend_library)?;
    }

    let report = builder
        .build_struct_gep(ty, outcome, 2, "outcome.report.clear")
        .map_err(CodegenFailure::backend_library)?;

    clear_report_slot(context, builder, report)
}

pub(crate) fn report_slot_has_ownership<'context>(
    context: &'context Context,
    builder: &Builder<'context>,
    report: PointerValue<'context>,
) -> Result<inkwell::values::IntValue<'context>, CodegenFailure> {
    let ty = crate::native::panic_report_type(context);

    report_has_ownership(context, builder, |index| {
        let pointer = builder
            .build_struct_gep(ty, report, index, "report.ownership.field")
            .map_err(CodegenFailure::backend_library)?;

        builder
            .build_load(
                ty.get_field_type_at_index(index).expect("report ownership field exists"),
                pointer,
                "report.ownership",
            )
            .map_err(CodegenFailure::backend_library)
    })
}

pub(crate) fn report_has_ownership<'context>(
    context: &'context Context,
    builder: &Builder<'context>,
    mut field: impl FnMut(u32) -> Result<BasicValueEnum<'context>, CodegenFailure>,
) -> Result<inkwell::values::IntValue<'context>, CodegenFailure> {
    let mut present = context.bool_type().const_zero();

    for index in REPORT_OWNERSHIP_FIELDS {
        let value = field(index)?;

        let owned = match value {
            BasicValueEnum::IntValue(value) => builder.build_int_compare(
                inkwell::IntPredicate::NE,
                value,
                value.get_type().const_zero(),
                "report.owned",
            ),
            BasicValueEnum::PointerValue(value) => builder.build_is_not_null(value, "report.provider.owned"),
            _ => panic!("report ownership fields have established scalar or pointer types"),
        }
        .map_err(CodegenFailure::backend_library)?;

        present = builder
            .build_or(present, owned, "report.has_ownership")
            .map_err(CodegenFailure::backend_library)?;
    }

    Ok(present)
}

pub(crate) fn require_runtime_success<'context>(
    module: &Module<'context>,
    context: &'context Context,
    builder: &Builder<'context>,
    status: BasicValueEnum<'context>,
    name: &str,
) -> Result<(), CodegenFailure> {
    let status = status.into_int_value();

    let function = builder
        .get_insert_block()
        .and_then(BasicBlock::get_parent)
        .expect("runtime status check belongs to a generated function");

    let failed = context.append_basic_block(function, &format!("{name}.failed"));
    let succeeded = context.append_basic_block(function, &format!("{name}.succeeded"));

    let success = builder
        .build_int_compare(
            inkwell::IntPredicate::EQ,
            status,
            status.get_type().const_zero(),
            &format!("{name}.success"),
        )
        .map_err(CodegenFailure::backend_library)?;

    builder
        .build_conditional_branch(success, succeeded, failed)
        .map_err(CodegenFailure::backend_library)?;

    builder.position_at_end(failed);
    crate::native::call_void_intrinsic(module, context, builder, "llvm.trap")?;

    builder.build_unreachable().map_err(CodegenFailure::backend_library)?;

    builder.position_at_end(succeeded);

    Ok(())
}

#[cfg(test)]
mod tests {
    use bray_codegen::CodegenTarget;
    use bray_runtime_interface::RuntimeAbiVersion;
    use bray_target::NativeTarget;
    use inkwell::context::Context;
    use inkwell::memory_buffer::MemoryBuffer;
    use inkwell::module::Module;
    use inkwell::types::BasicTypeEnum;
    use inkwell::values::AnyValue;

    #[test]
    fn report_suppression_passes_both_slots_only_for_owned_incidents() {
        let context = Context::create();
        let report = crate::native::panic_report_type(&context);

        for native in NativeTarget::ALL {
            let target = CodegenTarget::for_native(native);

            let machine = crate::machine::LlvmTargetMachine::create(&target)
                .expect("native report target creates an LLVM machine");

            for owner in [
                None,
                Some(bray_runtime_interface::NATIVE_PANIC_REPORT_PRIMARY_PRESENT),
                Some(bray_runtime_interface::NATIVE_PANIC_REPORT_PROVIDER_CALLBACKS),
                Some(bray_runtime_interface::NATIVE_PANIC_REPORT_INCIDENT_COUNT),
                Some(bray_runtime_interface::NATIVE_PANIC_REPORT_RESERVED),
            ] {
                let module = context.create_module("report.suppression");

                module.set_data_layout(&machine.target_data().get_data_layout());

                let builder = context.create_builder();
                let pointer = context.ptr_type(inkwell::AddressSpace::default());

                let wrapper =
                    module.add_function("wrapper", context.void_type().fn_type(&[pointer.into()], false), None);

                builder.position_at_end(context.append_basic_block(wrapper, "entry"));

                // Non-owning header fields do not make an incident worth transferring.
                let mut incident = builder
                    .build_insert_value(report.const_zero(), context.i32_type().const_int(1, false), 0, "incident")
                    .expect("report source field exists")
                    .into_struct_value();

                if let Some(field) = owner {
                    let owned: inkwell::values::BasicValueEnum<'_> = match report
                        .get_field_type_at_index(field)
                        .expect("ownership field exists")
                    {
                        BasicTypeEnum::IntType(integer) => integer.const_int(1, false).into(),
                        BasicTypeEnum::PointerType(pointer) => crate::native::pointer_integer_type(&context, &target)
                            .const_int(1, false)
                            .const_to_pointer(pointer)
                            .into(),
                        _ => panic!("native ownership fields are scalar values"),
                    };

                    incident = builder
                        .build_insert_value(incident, owned, field, "owner")
                        .expect("report ownership field exists")
                        .into_struct_value();
                }

                let slot = builder
                    .build_alloca(report, "incident.slot")
                    .expect("incident has stack storage");

                builder.build_store(slot, incident).expect("incident slot is writable");

                let retained = wrapper
                    .get_nth_param(0)
                    .expect("wrapper receives the retained report")
                    .into_pointer_value();

                super::suppress_report_slot(
                    &module,
                    &context,
                    &builder,
                    &target,
                    RuntimeAbiVersion::new(1, 0),
                    retained,
                    slot,
                )
                .expect("report suppression lowers");

                builder.build_return(None).expect("wrapper returns");

                module.verify().expect("report suppression is valid LLVM");

                machine
                    .run_passes(&module, "default<O2>")
                    .expect("report suppression optimizes");

                let body = wrapper.print_to_string().to_string();

                assert_eq!(
                    body.contains("@bray_runtime_panic_report_suppression(ptr"),
                    owner.is_some(),
                    "{native:?} {owner:?}: {body}"
                );

                // The retained report is passed in place, never copied through a temporary.
                if owner.is_some() {
                    assert!(
                        body.contains("@bray_runtime_panic_report_suppression(ptr %0,"),
                        "{native:?} {owner:?}: {body}"
                    );
                }
            }
        }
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
        let machine = crate::machine::LlvmTargetMachine::create(&target).expect("native target is supported");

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
