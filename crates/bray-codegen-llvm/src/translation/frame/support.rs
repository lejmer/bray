use bray_codegen::CodegenFailure;
use bray_ir::MirStorageId;

/// Whether the owner of the future takes the `T` out of a completed `T?`. Its offset is the same in every frame.
const FRAME_PRESENT_COMPLETION_FIELD: u32 = 1;
/// The completed result.
pub(crate) const FRAME_COMPLETION_FIELD: u32 = 2;
/// Whether cancellation is requested.
pub(crate) const FRAME_CANCELLATION_FIELD: u32 = 3;
/// The first of the fields that hold the storages of the body.
const FRAME_STORAGE_FIELD: u32 = 4;

/// Returns the state that each kind of lifecycle resolution enters to end the captures of a frame whose body never runs.
///
/// Frames without `capture_cleanup` have nothing to end. Disposal without an entry of its own enters cancellation.
pub(super) fn capture_exits(
    descriptor: &bray_ir::MirFrameDescriptor,
) -> impl Iterator<Item = (u64, bray_ir::MirFrameStateId)> {
    const COMPOSED_QUIESCENCE: u64 = 4;
    const DESTRUCTION: u64 = 5;
    const DISPOSAL: u64 = 6;
    const QUIESCENCE: u64 = 7;

    descriptor.capture_cleanup().into_iter().flat_map(|cleanup| {
        let synchronous = cleanup.synchronous();

        [
            Some((COMPOSED_QUIESCENCE, cleanup.quiescence())),
            Some((DESTRUCTION, cleanup.destruction())),
            Some((
                QUIESCENCE,
                synchronous.map_or(cleanup.quiescence(), |(quiescence, _)| quiescence),
            )),
            synchronous.map(|(_, disposal)| (DISPOSAL, disposal)),
        ]
        .into_iter()
        .flatten()
    })
}

/// Returns the fields before the storages of a frame that completes with `completion`.
pub(super) fn frame_prefix<'context>(
    context: &'context inkwell::context::Context,
    completion: inkwell::types::BasicTypeEnum<'context>,
) -> [inkwell::types::BasicTypeEnum<'context>; 4] {
    [
        context.i32_type().into(),
        context.i8_type().into(),
        completion,
        context.i8_type().into(),
    ]
}

/// Returns the address that says whether the owner of the future takes the `T` out of a completed `T?`.
pub(crate) fn present_completion_flag<'context>(
    context: &'context inkwell::context::Context,
    builder: &inkwell::builder::Builder<'context>,
    frame: inkwell::values::PointerValue<'context>,
) -> Result<inkwell::values::PointerValue<'context>, CodegenFailure> {
    let prefix = context.struct_type(&[context.i32_type().into(), context.i8_type().into()], false);

    builder
        .build_struct_gep(prefix, frame, FRAME_PRESENT_COMPLETION_FIELD, "frame.present.flag")
        .map_err(CodegenFailure::backend_library)
}

/// Returns the type of the `T` in the `T?` that `mapping` represents, and its offset.
///
/// The value comes last in a `T?`. A nullable pointer has no parts, its present state is the pointer itself.
pub(crate) fn present_completion_value(
    mapping: &bray_codegen::CodegenTypeMapping,
    result_type: bray_symbols::TypeId,
) -> (bray_symbols::TypeId, u64) {
    match mapping.kind() {
        bray_codegen::CodegenTypeKind::Aggregate(fields) => {
            let value = fields.last().expect("a nullable type has a value");

            (value.ty(), value.offset_bytes())
        }
        _ => (result_type, 0),
    }
}

pub(crate) fn frame_storage_field_index(storage: MirStorageId) -> Result<u32, CodegenFailure> {
    storage.slot().checked_add(FRAME_STORAGE_FIELD).ok_or_else(|| {
        CodegenFailure::resource_limit(
            bray_diagnostics::DiagnosticCodegenResource::FrameStorageFieldIndex,
            u128::from(storage.slot()) + u128::from(FRAME_STORAGE_FIELD),
        )
    })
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
