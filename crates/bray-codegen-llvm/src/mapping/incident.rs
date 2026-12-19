use bray_codegen::CodegenFailure;
use inkwell::AddressSpace;
use inkwell::builder::Builder;
use inkwell::module::Module;
use inkwell::types::StructType;
use inkwell::values::{FunctionValue, PointerValue, StructValue};

use crate::mapping::LlvmTypeMappings;
use crate::native::declare_callback;

fn declare_reporter<'context>(
    module: &Module<'context>,
    types: &LlvmTypeMappings<'context, '_>,
) -> Result<FunctionValue<'context>, CodegenFailure> {
    let name = "__bray_incident_report_identity";

    if let Some(callback) = module.get_function(name) {
        return Ok(callback);
    }

    let context = types.context();
    let usize = crate::native::pointer_integer_type(context, types.target());

    let callback = declare_callback(
        module,
        name,
        "incident.report",
        context.i32_type().fn_type(
            &[
                usize.into(),
                context.ptr_type(AddressSpace::default()).into(),
            ],
            false,
        ),
        types.target(),
    );

    let builder = context.create_builder();

    let entry = callback.get_first_basic_block().expect("incident reporter has an entry block");

    builder.position_at_end(entry);

    let outcome = callback
        .get_nth_param(1)
        .expect("incident reporter receives its outcome")
        .into_pointer_value();

    builder
        .build_store(outcome, crate::native::run_outcome_type(context, types.target()).const_zero())
        .map_err(CodegenFailure::backend_library)?;

    // Source reports the descriptor identity. No checked value formatter is selected.
    builder
        .build_return(Some(&context.i32_type().const_zero()))
        .map_err(CodegenFailure::backend_library)?;

    Ok(callback)
}

/// Returns the native record that describes one reported failure to the runtime. The runtime reads the failure at
/// `payload` and leaves it to the caller.
pub(crate) fn record_value<'context>(
    module: &Module<'context>,
    builder: &Builder<'context>,
    identity: [u8; 32],
    source: StructValue<'context>,
    payload: PointerValue<'context>,
    types: &LlvmTypeMappings<'context, '_>,
) -> Result<StructValue<'context>, CodegenFailure> {
    let context = types.context();
    let usize = crate::native::pointer_integer_type(context, types.target());

    let address = builder
        .build_ptr_to_int(payload, usize, "incident.address")
        .map_err(CodegenFailure::backend_library)?;

    let report = declare_reporter(module, types)?;

    let fields: [inkwell::values::BasicValueEnum<'context>; 4] = [
        address.into(),
        crate::native::identity_value(context, identity).into(),
        source.into(),
        report.as_global_value().as_pointer_value().into(),
    ];

    let mut incident = record_type(context, usize).const_zero();

    for (index, field) in fields.into_iter().enumerate() {
        incident = builder
            .build_insert_value(
                incident,
                field,
                u32::try_from(index).expect("incident field ordinal fits its native record"),
                "incident.field",
            )
            .map_err(CodegenFailure::backend_library)?
            .into_struct_value();
    }

    Ok(incident)
}

fn record_type<'context>(
    context: &'context inkwell::context::Context,
    usize: inkwell::types::IntType<'context>,
) -> StructType<'context> {
    context.struct_type(
        &[
            usize.into(),
            context.i8_type().array_type(32).into(),
            crate::native::source_anchor_type(context).into(),
            context.ptr_type(AddressSpace::default()).into(),
        ],
        false,
    )
}
