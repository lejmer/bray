use bray_codegen::{CodegenFailure, CodegenInstance, CodegenRequest};
use bray_runtime_interface::RuntimeAbiRole;
use inkwell::{AddressSpace, builder::Builder, module::Module, values::PointerValue};

use super::layout::FrameLayout;
use crate::mapping::LlvmTypeMappings;

pub(super) fn claim<'context>(
    module: &Module<'context>,
    request: CodegenRequest<'_>,
    instance: &CodegenInstance,
    layout: &FrameLayout<'context>,
    activation: PointerValue<'context>,
    builder: &Builder<'context>,
    types: &LlvmTypeMappings<'context, '_>,
) -> Result<PointerValue<'context>, CodegenFailure> {
    let context = types.context();
    let context_type = layout.context_type();
    let word = crate::native::pointer_integer_type(context, request.target());
    let claim_type = context.struct_type(&[word.into(), word.into()], false);
    let claim = crate::translation::allocate_temporary(context, builder, claim_type, "frame.claim")?;

    let descriptor = crate::mapping::cleanup::storage_descriptor(module, request.mappings(), instance.key());

    let role = RuntimeAbiRole::FrameClaim;
    let function = crate::native::declare_runtime_function(module, context, request.target(), role)?;

    builder
        .build_call(function, &[descriptor.as_pointer_value().into(), claim.into()], "")
        .map_err(CodegenFailure::backend_library)?;

    let claim = builder
        .build_load(claim_type, claim, "frame.claimed")
        .map_err(CodegenFailure::backend_library)?
        .into_struct_value();

    let address = builder
        .build_extract_value(claim, 0, "frame.address")
        .map_err(CodegenFailure::backend_library)?
        .into_int_value();

    let record = builder
        .build_extract_value(claim, 1, "frame.record")
        .map_err(CodegenFailure::backend_library)?
        .into_int_value();

    let storage = builder
        .build_int_to_ptr(address, context.ptr_type(AddressSpace::default()), "frame.storage")
        .map_err(CodegenFailure::backend_library)?;

    // A first-class zero store of the fields makes instruction selection expand every
    // padded one. Over-aligned members make that expansion crash the backend.
    let target_data = types.target_data();

    let offset = |field| {
        target_data
            .offset_of_element(&context_type, field)
            .expect("a frame layout names its own fields")
    };

    for (first, end) in layout.cleared() {
        let start = offset(first);
        let end = end.map_or_else(|| target_data.get_abi_size(&context_type), offset);

        let destination = builder
            .build_struct_gep(context_type, storage, first, "frame.cleared")
            .map_err(CodegenFailure::backend_library)?;

        // The alignment of the frame holds at its start, and at an offset only as far as the offset keeps it.
        let frame_alignment = target_data.get_abi_alignment(&context_type);
        let alignment = 1 << u64::from(frame_alignment).trailing_zeros().min(start.trailing_zeros());

        builder
            .build_memset(
                destination,
                alignment,
                context.i8_type().const_zero(),
                context.i64_type().const_int(end - start, false),
            )
            .map_err(CodegenFailure::backend_library)?;
    }

    // The header starts the frame, and its descriptor starts the header.
    builder
        .build_store(storage, activation)
        .map_err(CodegenFailure::backend_library)?;

    let header_type = crate::native::activation::header_type(context, request.target());

    // The same bundle admits frame bytes and one primary report before capture
    // transfer. Keep the claimed record with its inactive owner through dispatch.
    let outgoing_field = crate::native::activation::HEADER_OUTGOING_FIELD;

    let outgoing = builder
        .build_struct_gep(header_type, storage, outgoing_field, "frame.outgoing")
        .map_err(CodegenFailure::backend_library)?;

    let records_type = header_type
        .get_field_type_at_index(outgoing_field)
        .expect("activation header owns its outgoing records")
        .into_struct_type();

    for (field, value) in [record, record, record.get_type().const_int(1, false)].into_iter().enumerate() {
        let destination = builder
            .build_struct_gep(
                records_type,
                outgoing,
                u32::try_from(field).expect("report records have three fields"),
                "frame.outgoing.field",
            )
            .map_err(CodegenFailure::backend_library)?;

        builder
            .build_store(destination, value)
            .map_err(CodegenFailure::backend_library)?;
    }

    Ok(storage)
}
