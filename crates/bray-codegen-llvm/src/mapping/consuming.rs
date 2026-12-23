use bray_codegen::{CodegenFailure, CodegenMappings, CodegenParameterMapping, CodegenResultMapping, CodegenSymbolKey};
use inkwell::AddressSpace;
use inkwell::module::{Linkage, Module};
use inkwell::values::{BasicMetadataValueEnum, BasicValue, PointerValue, UnnamedAddress};

/// Returns the table entry of a method that takes its value out of a trait view. The entry gets the address of the value,
/// because a call through a view doesn't know its type, and gives the method the value itself.
pub(crate) fn consuming_entry<'context>(
    module: &Module<'context>,
    mappings: &CodegenMappings,
    method: &CodegenSymbolKey,
    types: &mut super::LlvmTypeMappings<'context, '_>,
) -> Result<PointerValue<'context>, CodegenFailure> {
    let CodegenSymbolKey::FrameFactory(instance) = method else {
        return consuming_adapter(module, mappings, method, types);
    };

    // An async method is a record that names its constructor, so only the constructor differs here.
    let constructor = CodegenSymbolKey::Instance(instance.clone());
    let constructor = consuming_adapter(module, mappings, &constructor, types)?;
    let descriptor = super::cleanup::storage_descriptor(module, mappings, instance).as_pointer_value();

    let factory = super::frame::factory_type(types.context());
    let record = module.add_global(factory, None, "view.consume.factory");

    record.set_linkage(Linkage::Private);
    record.set_constant(true);
    record.set_unnamed_address(UnnamedAddress::Global);
    record.set_initializer(&factory.const_named_struct(&[constructor.into(), descriptor.into()]));

    Ok(record.as_pointer_value())
}

fn consuming_adapter<'context>(
    module: &Module<'context>,
    mappings: &CodegenMappings,
    method: &CodegenSymbolKey,
    types: &mut super::LlvmTypeMappings<'context, '_>,
) -> Result<PointerValue<'context>, CodegenFailure> {
    let symbol = mappings.symbol(method).expect("a view entry has its selected symbol");
    let name = format!("{}.view.consume", symbol.name().as_str());

    if let Some(adapter) = module.get_function(&name) {
        return Ok(adapter.as_global_value().as_pointer_value());
    }

    let method = module
        .get_function(symbol.callable_address_name().as_str())
        .expect("a selected view entry is declared");

    let signature = if symbol.native_entry().is_some() {
        symbol.signature().clone().without_panic_report_context()
    } else {
        symbol.signature().clone()
    };

    let receiver = signature.parameters().first().expect("a consuming method has a receiver");
    let receiver_start = usize::from(matches!(signature.result(), CodegenResultMapping::Indirect { .. }));
    let receiver_end = receiver_start + receiver.machine_value_count();

    let context = types.context();
    let pointer = context.ptr_type(AddressSpace::default());
    let method_type = method.get_type();
    let mut parameters = method_type.get_param_types();

    let receiver_types = parameters
        .splice(receiver_start..receiver_end, [pointer.into()])
        .collect::<Vec<_>>();

    let adapter_type = match method_type.get_return_type() {
        Some(result) => inkwell::types::BasicType::fn_type(&result, &parameters, method_type.is_var_arg()),
        None => context.void_type().fn_type(&parameters, method_type.is_var_arg()),
    };

    let adapter = module.add_function(&name, adapter_type, Some(Linkage::Internal));

    adapter.set_call_conventions(method.get_call_conventions());

    let builder = context.create_builder();

    builder.position_at_end(context.append_basic_block(adapter, "view.consume"));

    let mut inputs = adapter.get_param_iter().map(BasicMetadataValueEnum::from).collect::<Vec<_>>();
    let value = inputs[receiver_start].into_pointer_value();

    let received = match receiver {
        CodegenParameterMapping::Ignore => Vec::new(),
        CodegenParameterMapping::Indirect { .. } => vec![value.into()],
        CodegenParameterMapping::Direct { coercion, .. } => {
            let offsets = match coercion {
                Some(coercion) => coercion.pieces().iter().map(|piece| piece.offset_bytes).collect(),
                None => vec![0],
            };

            offsets
                .into_iter()
                .zip(receiver_types)
                .map(|(offset, ty)| {
                    let offset = context.i64_type().const_int(offset, false);
                    let address = crate::pointer::build_offset_pointer(context, &builder, value, offset, "view.piece")?;
                    let ty = inkwell::types::BasicTypeEnum::try_from(ty).expect("a parameter has a basic type");
                    let loaded = builder.build_load(ty, address, "view.value")?;

                    // A piece can start or end within a field, so it promises no alignment of its own.
                    if coercion.is_some() {
                        loaded
                            .as_instruction_value()
                            .expect("a load is an instruction")
                            .set_alignment(1)
                            .unwrap_or_else(|report| panic!("a piece load accepts byte alignment: {report}"));
                    }

                    Ok(loaded.into())
                })
                .collect::<Result<Vec<_>, inkwell::builder::BuilderError>>()
                .map_err(CodegenFailure::backend_library)?
        }
    };

    inputs.splice(receiver_start..=receiver_start, received);

    let call = builder
        .build_call(method, &inputs, "")
        .map_err(CodegenFailure::backend_library)?;

    call.set_call_convention(method.get_call_conventions());
    super::apply_signature_call_attributes(call, &signature, types)?;

    match call.try_as_basic_value().basic() {
        Some(result) => builder.build_return(Some(&result)),
        None => builder.build_return(None),
    }
    .map_err(CodegenFailure::backend_library)?;

    Ok(adapter.as_global_value().as_pointer_value())
}
