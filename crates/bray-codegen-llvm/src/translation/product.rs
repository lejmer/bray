use bray_codegen::{CodegenFailure, CodegenRequest};
use bray_runtime_abi::NativeProductHostOperation;
use bray_runtime_interface::RuntimeAbiRole;
use inkwell::{
    builder::Builder,
    context::Context,
    module::Module,
    values::{BasicValueEnum, IntValue},
};

/// Invoke the already formed product descriptor's admission or closure operation.
pub(crate) fn control<'context>(
    context: &'context Context,
    module: &Module<'context>,
    request: CodegenRequest<'_>,
    builder: &Builder<'context>,
    operation: NativeProductHostOperation,
) -> Result<Option<BasicValueEnum<'context>>, CodegenFailure> {
    let host = request
        .mappings()
        .product_host()
        .expect("product control requires the selected product host mapping");

    if !host.requires_control() {
        return Ok(None);
    }

    let descriptor = module
        .get_global(host.descriptor_symbol().as_str())
        .expect("product control requires the emitted descriptor");

    Ok(Some(
        crate::native::invoke_product_control(
            context,
            module,
            builder,
            request.target(),
            descriptor.as_pointer_value(),
            context.i32_type().const_int(u64::from(operation.code()), false),
        )?
        .into(),
    ))
}

/// Admits the statics of a program that forms no host, or cleans them when `close` is set.
///
/// The result is zero on success.
pub(crate) fn unattached_statics<'context>(
    context: &'context Context,
    module: &Module<'context>,
    request: CodegenRequest<'_>,
    builder: &Builder<'context>,
    close: bool,
) -> Result<IntValue<'context>, CodegenFailure> {
    let host = request
        .mappings()
        .product_host()
        .expect("static control requires the selected product host mapping");

    let descriptor = module
        .get_global(host.descriptor_symbol().as_str())
        .expect("static control requires the emitted descriptor");

    let runtime = crate::native::declare_runtime_function(
        module,
        context,
        request.target(),
        RuntimeAbiRole::UnattachedStaticControl,
    )?;

    let usize = crate::native::pointer_integer_type(context, request.target());

    let key = builder
        .build_ptr_to_int(descriptor.as_pointer_value(), usize, "product.key")
        .map_err(CodegenFailure::backend_library)?;

    let close = context.i32_type().const_int(u64::from(close), false);

    Ok(builder
        .build_call(runtime, &[key.into(), close.into()], "product.statics.status")
        .map_err(CodegenFailure::backend_library)?
        .try_as_basic_value()
        .basic()
        .expect("static control returns its status")
        .into_int_value())
}

/// Records the process state with which a program starts.
///
/// Native threads can still be in exported functions when the entry returns, so the record lives as long as the process.
/// A loaded image records in its product control, because it has no entry of its own.
pub(crate) fn start_record<'context>(
    context: &'context Context,
    module: &Module<'context>,
    request: CodegenRequest<'_>,
    builder: &Builder<'context>,
) -> Result<(), CodegenFailure> {
    if !request
        .mappings()
        .product_host()
        .is_some_and(bray_codegen::CodegenProductHostMapping::records_start)
    {
        return Ok(());
    }

    let runtime =
        crate::native::declare_runtime_function(module, context, request.target(), RuntimeAbiRole::ProcessStartState)?;

    let record = context.i32_type().const_zero();

    // The first operation that needs a missing record reports it.
    builder
        .build_call(runtime, &[record.into()], "product.start")
        .map_err(CodegenFailure::backend_library)?;

    Ok(())
}
