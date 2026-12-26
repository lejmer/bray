use bray_codegen::CodegenFailure;

/// Where the body continues, after the header that the runtime uses.
pub(crate) const FRAME_STATE_FIELD: u32 = 1;
/// Whether the owner of the future takes the `T` out of a completed `T?`. Its offset is the same in every frame.
const FRAME_PRESENT_COMPLETION_FIELD: u32 = 2;
/// Whether cancellation is requested.
pub(crate) const FRAME_CANCELLATION_FIELD: u32 = 3;
/// The completed result.
pub(crate) const FRAME_COMPLETION_FIELD: u32 = 4;

/// Returns the fields before the storages of a frame that completes with `completion`.
pub(super) fn frame_prefix<'context>(
    context: &'context inkwell::context::Context,
    target: &bray_codegen::CodegenTarget,
    completion: inkwell::types::BasicTypeEnum<'context>,
) -> [inkwell::types::BasicTypeEnum<'context>; 5] {
    [
        crate::native::activation::header_type(context, target).into(),
        context.i32_type().into(),
        context.i8_type().into(),
        context.i8_type().into(),
        completion,
    ]
}

/// Returns the address that says whether the owner of the future takes the `T` out of a completed `T?`.
pub(crate) fn present_completion_flag<'context>(
    context: &'context inkwell::context::Context,
    target: &bray_codegen::CodegenTarget,
    builder: &inkwell::builder::Builder<'context>,
    frame: inkwell::values::PointerValue<'context>,
) -> Result<inkwell::values::PointerValue<'context>, CodegenFailure> {
    let [header, state, flag, ..] = frame_prefix(context, target, context.i8_type().into());

    let prefix = context.struct_type(&[header, state, flag], false);

    builder
        .build_struct_gep(prefix, frame, FRAME_PRESENT_COMPLETION_FIELD, "frame.present.flag")
        .map_err(CodegenFailure::backend_library)
}

/// Returns the type of the `T` in the `T?` that `mapping` represents, and its offset.
pub(crate) fn present_completion_value(mapping: &bray_codegen::CodegenTypeMapping) -> (bray_symbols::TypeId, u64) {
    match mapping.kind() {
        bray_codegen::CodegenTypeKind::Aggregate(fields) => {
            let value = fields.last().expect("a nullable type has a value");

            (value.ty(), value.offset_bytes())
        }
        bray_codegen::CodegenTypeKind::Nullable { element, .. } => (*element, 0),
        unexpected => panic!("a frame completes with a nullable value: {unexpected:?}"),
    }
}

pub(crate) fn terminal_state<'context>(
    context: &'context inkwell::context::Context,
    descriptor: &bray_ir::MirFrameDescriptor,
) -> Result<inkwell::values::IntValue<'context>, CodegenFailure> {
    let terminal: u32 = crate::conversion::resource_limit(
        descriptor.states().len(),
        bray_diagnostics::DiagnosticCodegenResource::FrameTerminalState,
    )?;

    Ok(context.i32_type().const_int(u64::from(terminal), false))
}

pub(crate) fn cancellation_requested<'context>(
    context: &'context inkwell::context::Context,
    builder: &inkwell::builder::Builder<'context>,
    context_type: inkwell::types::StructType<'context>,
    storage: inkwell::values::PointerValue<'context>,
) -> Result<inkwell::values::IntValue<'context>, CodegenFailure> {
    let pointer = builder
        .build_struct_gep(context_type, storage, FRAME_CANCELLATION_FIELD, "frame.cancellation.pointer")
        .map_err(CodegenFailure::backend_library)?;

    let requested = builder
        .build_load(context.i8_type(), pointer, "frame.cancellation")
        .map_err(CodegenFailure::backend_library)?
        .into_int_value();

    crate::translation::unit::nonzero_integer(builder, requested, "frame.cancellation.requested")
}
