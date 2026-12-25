use crate::mapping::LlvmTypeMappings;
use crate::native::frame_operation_function;
use bray_codegen::{CodegenFailure, CodegenInstance, CodegenRequest, CodegenSymbolKey};
use bray_runtime_abi::NativeFrameExit;
use bray_runtime_interface::ProtectedFrameOperation;
use inkwell::module::Module;
use inkwell::types::StructType;
use inkwell::values::BasicValueEnum;

use super::core::integer_pointer;

pub(super) fn translate_action_callbacks<'context>(
    module: &Module<'context>,
    request: CodegenRequest<'_>,
    instance: &CodegenInstance,
    context_type: StructType<'context>,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<(), CodegenFailure> {
    translate_failure_cleanup(module, request, instance, context_type, types)?;

    translate_completion_move(module, request, instance, context_type, types)?;
    super::storage::translate_destruction(module, request, instance, context_type, types)?;

    Ok(())
}

fn translate_failure_cleanup<'context>(
    module: &Module<'context>,
    request: CodegenRequest<'_>,
    instance: &CodegenInstance,
    context_type: StructType<'context>,
    types: &LlvmTypeMappings<'context, '_>,
) -> Result<(), CodegenFailure> {
    let builder = types.context().create_builder();

    let resolve = frame_operation_function(module, request, instance, ProtectedFrameOperation::LifecycleResolution);

    let block = types.context().append_basic_block(resolve, "frame.failure.resolve");

    let cleanup = types.context().append_basic_block(resolve, "frame.failure.cleanup");

    let done = types.context().append_basic_block(resolve, "frame.failure.done");

    builder.position_at_end(block);

    let exit = resolve
        .get_nth_param(2)
        .and_then(|value| match value {
            BasicValueEnum::IntValue(value) => Some(value),
            _ => None,
        })
        .expect("protected-frame translation requires an established mapping or value");

    let descriptor = instance.mir().frame_descriptor().expect("source frame has its descriptor");

    if let Some(entry) = descriptor.synchronous_disposal() {
        let ordinary = types.context().append_basic_block(resolve, "frame.failure.ordinary");
        let disposal = types.context().append_basic_block(resolve, "frame.disposal");

        let disposing = builder
            .build_int_compare(
                inkwell::IntPredicate::EQ,
                exit,
                exit.get_type()
                    .const_int(u64::from(NativeFrameExit::SYNCHRONOUS_DISPOSAL.code()), false),
                "frame.disposing",
            )
            .map_err(CodegenFailure::backend_library)?;

        builder
            .build_conditional_branch(disposing, disposal, ordinary)
            .map_err(CodegenFailure::backend_library)?;

        builder.position_at_end(disposal);

        let context = integer_pointer(&builder, resolve, 1, types)?;

        let state = builder
            .build_struct_gep(context_type, context, 0, "frame.disposal.state")
            .map_err(CodegenFailure::backend_library)?;

        builder
            .build_store(state, types.context().i32_type().const_int(u64::from(entry.raw()), false))
            .map_err(CodegenFailure::backend_library)?;

        invoke_cleanup_entry(
            module,
            request,
            instance,
            types,
            &builder,
            resolve,
            ProtectedFrameOperation::Resume,
        )?;

        builder
            .build_unconditional_branch(done)
            .map_err(CodegenFailure::backend_library)?;

        builder.position_at_end(ordinary);
    }

    let failed = builder
        .build_int_compare(
            inkwell::IntPredicate::EQ,
            exit,
            exit.get_type()
                .const_int(u64::from(NativeFrameExit::RUNTIME_FAILURE.code()), false),
            "frame.runtime.failed",
        )
        .map_err(CodegenFailure::backend_library)?;

    let inactive = builder
        .build_int_compare(
            inkwell::IntPredicate::EQ,
            exit,
            exit.get_type()
                .const_int(u64::from(NativeFrameExit::SYNCHRONOUS_DISPOSAL.code()), false),
            "frame.inactive.disposal",
        )
        .map_err(CodegenFailure::backend_library)?;

    let failed = builder
        .build_or(failed, inactive, "frame.abandoned")
        .map_err(CodegenFailure::backend_library)?;

    let context = integer_pointer(&builder, resolve, 1, types)?;

    let state = builder
        .build_struct_gep(context_type, context, 0, "frame.cleanup.state")
        .map_err(CodegenFailure::backend_library)?;

    let state = builder
        .build_load(types.context().i32_type(), state, "frame.cleanup.current")
        .map_err(CodegenFailure::backend_library)?
        .into_int_value();

    let terminal = super::support::terminal_state(
        types.context(),
        instance.mir().frame_descriptor().expect("protected frame has its description"),
    )?;

    let pending = builder
        .build_int_compare(inkwell::IntPredicate::NE, state, terminal, "frame.cleanup.pending")
        .map_err(CodegenFailure::backend_library)?;

    let failed = builder
        .build_and(failed, pending, "frame.cleanup.required")
        .map_err(CodegenFailure::backend_library)?;

    builder
        .build_conditional_branch(failed, cleanup, done)
        .map_err(CodegenFailure::backend_library)?;

    builder.position_at_end(cleanup);

    // Abandonment resolves initialized state without entering an inactive body.
    // The selected cancellation entry also preserves a suspended cleanup result.
    invoke_cleanup_entry(
        module,
        request,
        instance,
        types,
        &builder,
        resolve,
        ProtectedFrameOperation::CancellationEntry,
    )?;

    builder
        .build_unconditional_branch(done)
        .map_err(CodegenFailure::backend_library)?;

    builder.position_at_end(done);

    builder.build_return(None).map_err(CodegenFailure::backend_library)?;

    Ok(())
}

fn translate_completion_move<'context>(
    module: &Module<'context>,
    request: CodegenRequest<'_>,
    instance: &CodegenInstance,
    context_type: StructType<'context>,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<(), CodegenFailure> {
    let function = frame_operation_function(module, request, instance, ProtectedFrameOperation::CompletionMove);

    let descriptor = instance
        .mir()
        .frame_descriptor()
        .expect("protected-frame translation requires an established mapping or value");

    let builder = types.context().create_builder();

    let block = types.context().append_basic_block(function, "frame.completion.move");

    builder.position_at_end(block);

    let context = integer_pointer(&builder, function, 0, types)?;
    let destination = integer_pointer(&builder, function, 1, types)?;

    let source = builder
        .build_struct_gep(
            context_type,
            context,
            super::support::FRAME_COMPLETION_FIELD,
            "frame.completion",
        )
        .map_err(CodegenFailure::backend_library)?;

    let result_type = descriptor.result_type();

    if descriptor.has_optional_result() {
        translate_optional_completion_move(
            request,
            instance,
            &builder,
            function,
            context,
            source,
            destination,
            result_type,
            types,
        )?;
    } else {
        let completion = builder
            .build_load(types.map(result_type)?, source, "frame.completion.value")
            .map_err(CodegenFailure::backend_library)?;

        builder
            .build_store(destination, completion)
            .map_err(CodegenFailure::backend_library)?;
    }

    let state = builder
        .build_struct_gep(context_type, context, 0, "frame.consumed.state")
        .map_err(CodegenFailure::backend_library)?;

    let terminal = super::support::terminal_state(types.context(), descriptor)?;

    builder.build_store(state, terminal).map_err(CodegenFailure::backend_library)?;

    builder.build_return(None).map_err(CodegenFailure::backend_library)?;

    Ok(())
}

/// Moves the completed `T?` at `source`, or only its `T` if the owner of the future knows that the value is present.
#[expect(
    clippy::too_many_arguments,
    reason = "a move needs the builder, both addresses, the frame and the mappings of its result type"
)]
fn translate_optional_completion_move<'context>(
    request: CodegenRequest<'_>,
    instance: &CodegenInstance,
    builder: &inkwell::builder::Builder<'context>,
    function: inkwell::values::FunctionValue<'context>,
    frame: inkwell::values::PointerValue<'context>,
    source: inkwell::values::PointerValue<'context>,
    destination: inkwell::values::PointerValue<'context>,
    result_type: bray_symbols::TypeId,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<(), CodegenFailure> {
    let context = types.context();

    let mapping = request
        .mappings()
        .instance_ty(instance.key(), result_type)
        .expect("a frame retains the representation of its result type");

    let (payload_type, offset) = super::support::present_completion_value(mapping, result_type);

    let present = context.append_basic_block(function, "frame.completion.present");
    let optional = context.append_basic_block(function, "frame.completion.optional");
    let moved = context.append_basic_block(function, "frame.completion.moved");

    let flag = super::support::present_completion_flag(context, builder, frame)?;

    let flag = builder
        .build_load(context.i8_type(), flag, "frame.present")
        .map_err(CodegenFailure::backend_library)?
        .into_int_value();

    let takes_present = crate::translation::unit::nonzero_integer(builder, flag, "frame.takes_present")?;

    builder
        .build_conditional_branch(takes_present, present, optional)
        .map_err(CodegenFailure::backend_library)?;

    for (block, ty, offset) in [(present, payload_type, offset), (optional, result_type, 0)] {
        builder.position_at_end(block);

        let offset = context.i64_type().const_int(offset, false);

        let source = crate::pointer::build_offset_pointer(context, builder, source, offset, "frame.completion.value")
            .map_err(CodegenFailure::backend_library)?;

        let value = builder
            .build_load(types.map(ty)?, source, "frame.completion.moved.value")
            .map_err(CodegenFailure::backend_library)?;

        builder
            .build_store(destination, value)
            .map_err(CodegenFailure::backend_library)?;

        builder
            .build_unconditional_branch(moved)
            .map_err(CodegenFailure::backend_library)?;
    }

    builder.position_at_end(moved);

    Ok(())
}

fn invoke_cleanup_entry<'context>(
    module: &Module<'context>,
    request: CodegenRequest<'_>,
    instance: &CodegenInstance,
    types: &LlvmTypeMappings<'context, '_>,
    builder: &inkwell::builder::Builder<'context>,
    resolve: inkwell::values::FunctionValue<'context>,
    operation: ProtectedFrameOperation,
) -> Result<(), CodegenFailure> {
    let function = frame_operation_function(module, request, instance, operation);

    let context = resolve.get_nth_param(1).expect("resolution retains its frame context");

    let frame = instance
        .protected_frame_identity()
        .expect("resolution retains its frame identity");

    let outcome = crate::native::invoke_function(
        types.context(),
        builder,
        request.target(),
        &CodegenSymbolKey::ProtectedFrame { frame, operation },
        function,
        &[context.into()],
        "frame.cleanup",
    )?
    .expect("frame cleanup publishes its progress");

    let destination = resolve
        .get_first_param()
        .expect("resolution retains its progress destination")
        .into_pointer_value();

    builder
        .build_store(destination, outcome)
        .map_err(CodegenFailure::backend_library)?;

    Ok(())
}
