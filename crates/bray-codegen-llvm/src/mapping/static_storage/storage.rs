use bray_codegen::{
    CodegenFailure, CodegenMappings, CodegenProductHostMapping, CodegenResultMapping, CodegenStaticStorageMapping,
    CodegenTarget,
};
use inkwell::module::{Linkage, Module};
use inkwell::types::{BasicTypeEnum, PointerType};
use inkwell::values::{BasicValueEnum, FunctionValue, GlobalValue, PointerValue};
use inkwell::{GlobalVisibility, IntPredicate};

use super::super::LlvmTypeMappings;
use super::boundary::{mapped_instance_function, static_outcome};
use super::constant::static_initializer;
use super::host::{
    StaticLifecycleCallbacks, declare_product_descriptor, declare_product_host, declare_static_host_entry,
    declare_thread_static_registration,
};

pub(in crate::mapping) fn declare_static_storages<'context, 'mappings>(
    module: &Module<'context>,
    mappings: &'mappings CodegenMappings,
    target: &CodegenTarget,
    types: &mut LlvmTypeMappings<'context, 'mappings>,
) -> Result<(), CodegenFailure> {
    let product_host = mappings.product_host();

    if let Some(product_host) = product_host {
        declare_product_descriptor(module, product_host, types)?;
    }

    for mapping in mappings.static_storages() {
        types.select_instance(mapping.owner());

        if !mapping.defines_storage() {
            declare_static_import(module, mapping, types)?;
            continue;
        }

        let initializer = static_initializer(module, mapping, mappings, types)?;

        let alignment = mappings
            .instance_ty(mapping.owner(), mapping.ty())
            .and_then(bray_codegen::CodegenTypeMapping::layout)
            .and_then(|layout| u32::try_from(layout.alignment().get()).ok())
            .expect("static-storage realization requires an established mapping or value");

        let global = declare_static_global(module, mapping, target, initializer, alignment);

        let attachment = declare_static_attachment(module, mapping, types)?;

        let callbacks = declare_static_lifecycle_callbacks(
            module,
            mappings,
            mapping,
            global.as_pointer_value(),
            attachment.map(GlobalValue::as_pointer_value),
            initializer,
            types,
        )?;

        let accessor = declare_static_accessor(
            module,
            mapping,
            global.as_pointer_value(),
            attachment.map(GlobalValue::as_pointer_value),
            initializer,
            callbacks,
            product_host,
            types,
        )?;

        let host_mapping = product_host.and_then(|host| {
            host.statics()
                .iter()
                .find(|entry| entry.host_symbol().as_str() == mapping.host_name())
        });

        if let Some(host_mapping) = host_mapping {
            declare_static_host_entry(
                module,
                mapping,
                host_mapping,
                global.as_pointer_value(),
                accessor,
                callbacks,
                types,
            )?;
        }
    }

    if let Some(product_host) = product_host {
        declare_product_host(module, product_host, mappings, types)?;
    }

    Ok(())
}

fn declare_static_import<'context>(
    module: &Module<'context>,
    mapping: &CodegenStaticStorageMapping,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<(), CodegenFailure> {
    if mapping.native_binding().is_some() {
        let storage = physical_static_global(module, mapping.symbol().as_str(), types.map(mapping.ty())?.const_zero());

        storage.set_linkage(Linkage::External);

        if mapping.instance().duration() == bray_symbols::StaticStorageDuration::ExactThread {
            storage.set_thread_local(true);
        }
    }

    let pointer = pointer_type(types)?;
    let name = mapping.accessor_name();

    let accessor = module
        .get_function(&name)
        .unwrap_or_else(|| module.add_function(&name, pointer.fn_type(&[], false), None));

    accessor.as_global_value().set_visibility(GlobalVisibility::Hidden);

    Ok(())
}

fn declare_static_global<'context>(
    module: &Module<'context>,
    mapping: &CodegenStaticStorageMapping,
    target: &CodegenTarget,
    initializer: BasicValueEnum<'context>,
    alignment: u32,
) -> GlobalValue<'context> {
    let name = mapping.symbol().as_str();

    let global = physical_static_global(module, name, initializer);

    global.set_initializer(&initializer);
    global.set_alignment(alignment);

    if let Some(binding) = mapping.native_binding() {
        global.set_linkage(native_static_definition_linkage(binding));
        global.set_visibility(GlobalVisibility::Default);
    } else {
        global.set_linkage(Linkage::WeakODR);
        global.set_visibility(GlobalVisibility::Hidden);
    }

    if mapping.instance().duration() == bray_symbols::StaticStorageDuration::ExactThread {
        global.set_thread_local(true);
    }

    if mapping.native_binding().is_none() {
        crate::comdat::attach(module, global, name, target.machine().object_format());
    }

    global
}

fn physical_static_global<'context>(
    module: &Module<'context>,
    name: &str,
    initializer: BasicValueEnum<'context>,
) -> GlobalValue<'context> {
    match module.get_global(name) {
        Some(existing)
            if BasicTypeEnum::try_from(existing.get_value_type())
                .expect("static global must have a basic value type")
                != initializer.get_type() =>
        {
            existing.set_name("");

            let physical = module.add_global(initializer.get_type(), None, name);

            existing.as_pointer_value().replace_all_uses_with(physical.as_pointer_value());

            physical
        }
        Some(existing) => existing,
        None => module.add_global(initializer.get_type(), None, name),
    }
}

const fn native_static_definition_linkage(binding: bray_symbols::NativeSymbolBinding) -> Linkage {
    match binding {
        bray_symbols::NativeSymbolBinding::Strong => Linkage::External,
        bray_symbols::NativeSymbolBinding::Weak => Linkage::WeakAny,
    }
}

fn declare_static_attachment<'context>(
    module: &Module<'context>,
    mapping: &CodegenStaticStorageMapping,
    types: &LlvmTypeMappings<'context, '_>,
) -> Result<Option<GlobalValue<'context>>, CodegenFailure> {
    if mapping.instance().duration() != bray_symbols::StaticStorageDuration::ExactThread {
        return Ok(None);
    }

    let name = mapping.attachment_name();
    let context = types.context();

    let attachment = module.get_global(&name).unwrap_or_else(|| {
        let attachment = module.add_global(context.i64_type(), None, &name);

        attachment.set_initializer(&context.i64_type().const_zero());
        attachment.set_linkage(Linkage::WeakODR);
        attachment.set_visibility(GlobalVisibility::Hidden);
        attachment.set_thread_local(true);

        crate::comdat::attach(module, attachment, &name, types.target().machine().object_format());

        attachment
    });

    Ok(Some(attachment))
}

#[expect(
    clippy::too_many_arguments,
    reason = "the accessor receives every paired native storage and callback explicitly"
)]
fn declare_static_accessor<'context>(
    module: &Module<'context>,
    mapping: &CodegenStaticStorageMapping,
    storage: PointerValue<'context>,
    attachment: Option<PointerValue<'context>>,
    initializer: BasicValueEnum<'context>,
    callbacks: StaticLifecycleCallbacks<'context>,
    product_host: Option<&CodegenProductHostMapping>,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<FunctionValue<'context>, CodegenFailure> {
    let accessor_name = mapping.accessor_name();

    let pointer = pointer_type(types)?;

    let accessor = module
        .get_function(&accessor_name)
        .unwrap_or_else(|| module.add_function(&accessor_name, pointer.fn_type(&[], false), None));

    if accessor.count_basic_blocks() != 0 {
        return Ok(accessor);
    }

    accessor.set_linkage(Linkage::WeakODR);

    accessor.as_global_value().set_visibility(GlobalVisibility::Hidden);

    crate::comdat::attach_any(
        module,
        accessor.as_global_value(),
        &accessor_name,
        types.target().machine().object_format(),
    );

    let context = types.context();
    let builder = context.create_builder();
    let entry = context.append_basic_block(accessor, "static.access");

    builder.position_at_end(entry);

    if let Some(attachment) = attachment {
        let product_host = product_host.expect("static-storage realization requires an established mapping or value");

        // Storage without cleanup is only reinitialized for each new attachment. It has
        // nothing for the attachment to finalize, so it never enrolls for cleanup.
        let registration = mapping
            .has_lifecycle()
            .then(|| declare_thread_static_registration(module, product_host, mapping, callbacks, pointer, types))
            .transpose()?;

        let descriptor = module
            .get_global(product_host.descriptor_symbol().as_str())
            .expect("static-storage realization requires an established mapping or value");

        let identity = crate::native::declare_runtime_function(
            module,
            context,
            types.target(),
            bray_runtime_interface::RuntimeAbiRole::ThreadAttachmentIdentity,
        )?;

        let current = builder
            .build_call(identity, &[descriptor.as_pointer_value().into()], "static.attachment.current")
            .map_err(CodegenFailure::backend_library)?
            .try_as_basic_value()
            .basic()
            .expect("static-storage realization requires an established mapping or value")
            .into_int_value();

        let previous = builder
            .build_load(context.i64_type(), attachment, "static.attachment.previous")
            .map_err(CodegenFailure::backend_library)?
            .into_int_value();

        let changed = builder
            .build_int_compare(IntPredicate::NE, current, previous, "static.attachment.changed")
            .map_err(CodegenFailure::backend_library)?;

        let cleaning = builder
            .build_int_compare(
                IntPredicate::EQ,
                previous,
                context.i64_type().const_all_ones(),
                "static.attachment.cleaning",
            )
            .map_err(CodegenFailure::backend_library)?;

        let available = builder
            .build_int_compare(
                IntPredicate::NE,
                current,
                context.i64_type().const_zero(),
                "static.attachment.attached",
            )
            .map_err(CodegenFailure::backend_library)?;

        let not_cleaning = builder
            .build_not(cleaning, "static.attachment.not_cleaning")
            .map_err(CodegenFailure::backend_library)?;

        let available = builder
            .build_and(available, not_cleaning, "static.attachment.available")
            .map_err(CodegenFailure::backend_library)?;

        let decision = context.append_basic_block(accessor, "static.attachment.decision");
        let initialize_block = context.append_basic_block(accessor, "static.attachment.initialize");
        let ready = context.append_basic_block(accessor, "static.attachment.ready");
        let unavailable = context.append_basic_block(accessor, "static.attachment.unavailable");

        builder
            .build_conditional_branch(available, decision, unavailable)
            .map_err(CodegenFailure::backend_library)?;

        builder.position_at_end(decision);

        builder
            .build_conditional_branch(changed, initialize_block, ready)
            .map_err(CodegenFailure::backend_library)?;

        builder.position_at_end(initialize_block);

        builder
            .build_store(storage, initializer)
            .map_err(CodegenFailure::backend_library)?;

        if let Some(registration) = registration {
            let register = crate::native::declare_runtime_function(
                module,
                context,
                types.target(),
                bray_runtime_interface::RuntimeAbiRole::ThreadStaticCleanupRegistration,
            )?;

            let status = builder
                .build_call(register, &[registration.as_pointer_value().into()], "static.register")
                .map_err(CodegenFailure::backend_library)?
                .try_as_basic_value()
                .basic()
                .expect("static-storage realization requires an established mapping or value")
                .into_int_value();

            let registered = builder
                .build_int_compare(IntPredicate::EQ, status, context.i32_type().const_zero(), "static.registered")
                .map_err(CodegenFailure::backend_library)?;

            let registered_block = context.append_basic_block(accessor, "static.attachment.registered");

            builder
                .build_conditional_branch(registered, registered_block, unavailable)
                .map_err(CodegenFailure::backend_library)?;

            builder.position_at_end(registered_block);
        }

        builder
            .build_store(attachment, current)
            .map_err(CodegenFailure::backend_library)?;

        builder
            .build_unconditional_branch(ready)
            .map_err(CodegenFailure::backend_library)?;

        builder.position_at_end(ready);

        builder.build_return(Some(&storage)).map_err(CodegenFailure::backend_library)?;

        builder.position_at_end(unavailable);

        builder
            .build_return(Some(&pointer.const_null()))
            .map_err(CodegenFailure::backend_library)?;

        return Ok(accessor);
    }

    builder.build_return(Some(&storage)).map_err(CodegenFailure::backend_library)?;

    Ok(accessor)
}

fn declare_static_lifecycle_callbacks<'context>(
    module: &Module<'context>,
    mappings: &CodegenMappings,
    mapping: &CodegenStaticStorageMapping,
    storage: PointerValue<'context>,
    attachment: Option<PointerValue<'context>>,
    initializer: BasicValueEnum<'context>,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<StaticLifecycleCallbacks<'context>, CodegenFailure> {
    let prepare = declare_static_prepare(module, mapping, attachment, types)?;

    let admission = super::admission::declare(module, mapping, types)?;

    let finalize = declare_static_finalize(module, mappings, mapping, storage, types)?;

    let destroy = declare_static_lifecycle_phase(
        module,
        mappings,
        mapping.destroy(),
        &mapping.destroy_name(),
        "static.destroy",
        storage,
        types,
    )?;

    let detach = declare_static_detach(module, mapping, storage, attachment, initializer, types)?;

    Ok(StaticLifecycleCallbacks { prepare, admission, finalize, destroy, detach })
}

fn declare_static_prepare<'context>(
    module: &Module<'context>,
    mapping: &CodegenStaticStorageMapping,
    attachment: Option<PointerValue<'context>>,
    types: &LlvmTypeMappings<'context, '_>,
) -> Result<FunctionValue<'context>, CodegenFailure> {
    let name = mapping.prepare_name();

    if let Some(prepare) = module.get_function(&name) {
        return Ok(prepare);
    }

    let context = types.context();
    let prepare = declare_static_callback(module, &name, "static.prepare", types);
    let builder = context.create_builder();

    let entry = prepare
        .get_first_basic_block()
        .expect("static-storage realization requires an established mapping or value");

    builder.position_at_end(entry);

    if let Some(attachment) = attachment {
        builder
            .build_store(attachment, context.i64_type().const_all_ones())
            .map_err(CodegenFailure::backend_library)?;
    }

    builder.build_return(None).map_err(CodegenFailure::backend_library)?;

    Ok(prepare)
}

/// A static's type is disposable, so its finalizer runs synchronously and returns no error.
/// A panic leaves its report in the outcome.
fn declare_static_finalize<'context>(
    module: &Module<'context>,
    mappings: &CodegenMappings,
    mapping: &CodegenStaticStorageMapping,
    storage: PointerValue<'context>,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<FunctionValue<'context>, CodegenFailure> {
    let name = mapping.finalize_name();

    if let Some(callback) = module.get_function(&name) {
        return Ok(callback);
    }

    let callback = crate::native::declare_callback(
        module,
        &name,
        "static.finalize",
        types.context().void_type().fn_type(&[pointer_type(types)?.into()], false),
        types.target(),
    );

    let builder = types.context().create_builder();

    let entry = callback
        .get_first_basic_block()
        .expect("static-storage realization requires an established mapping or value");

    builder.position_at_end(entry);

    if let Some(instance) = mapping.finalize() {
        let (function, signature) = mapped_instance_function(module, mappings, instance);

        assert!(
            matches!(signature.result(), CodegenResultMapping::Void),
            "the finalizer of disposable static {:?} must return unit",
            mapping.instance()
        );

        crate::mapping::invoke_with_outcome(
            &builder,
            function,
            signature,
            &[storage.into()],
            static_outcome(callback),
            "",
            types,
        )?;
    }

    builder.build_return(None).map_err(CodegenFailure::backend_library)?;

    Ok(callback)
}

fn declare_static_lifecycle_phase<'context>(
    module: &Module<'context>,
    mappings: &CodegenMappings,
    instance: Option<&bray_codegen::CodegenInstanceKey>,
    name: &str,
    block_name: &str,
    storage: PointerValue<'context>,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<FunctionValue<'context>, CodegenFailure> {
    if let Some(callback) = module.get_function(name) {
        return Ok(callback);
    }

    let callback = crate::native::declare_callback(
        module,
        name,
        block_name,
        types.context().void_type().fn_type(
            &[
                types.context().i32_type().into(),
                pointer_type(types)?.into(),
            ],
            false,
        ),
        types.target(),
    );

    let builder = types.context().create_builder();

    let entry = callback
        .get_first_basic_block()
        .expect("static-storage realization requires an established mapping or value");

    builder.position_at_end(entry);

    let abandoned = callback
        .get_first_param()
        .expect("static destruction receives its abandonment argument")
        .into_int_value();

    let abandoned = builder
        .build_int_compare(
            inkwell::IntPredicate::NE,
            abandoned,
            types.context().i32_type().const_zero(),
            "static.abandoned",
        )
        .map_err(CodegenFailure::backend_library)?;

    if let Some(instance) = instance {
        let (function, signature) = mapped_instance_function(module, mappings, instance);

        let collection = crate::mapping::cleanup::begin_collection(module, &builder, static_outcome(callback), types)?;

        crate::mapping::invoke_with_outcome(
            &builder,
            function,
            signature,
            &[
                storage.into(),
                abandoned.into(),
                collection[0].into(),
                collection[1].into(),
            ],
            static_outcome(callback),
            "",
            types,
        )?;

        crate::mapping::cleanup::publish_collection(module, &builder, collection[0], types)?;
    }

    builder.build_return(None).map_err(CodegenFailure::backend_library)?;

    Ok(callback)
}

fn declare_static_detach<'context>(
    module: &Module<'context>,
    mapping: &CodegenStaticStorageMapping,
    storage: PointerValue<'context>,
    attachment: Option<PointerValue<'context>>,
    initializer: BasicValueEnum<'context>,
    types: &LlvmTypeMappings<'context, '_>,
) -> Result<FunctionValue<'context>, CodegenFailure> {
    let name = mapping.detach_name();

    if let Some(detach) = module.get_function(&name) {
        return Ok(detach);
    }

    let context = types.context();
    let detach = declare_static_callback(module, &name, "static.detach", types);
    let builder = context.create_builder();

    let entry = detach
        .get_first_basic_block()
        .expect("static-storage realization requires an established mapping or value");

    builder.position_at_end(entry);

    if let Some(attachment) = attachment {
        builder
            .build_store(storage, initializer)
            .map_err(CodegenFailure::backend_library)?;

        builder
            .build_store(attachment, context.i64_type().const_zero())
            .map_err(CodegenFailure::backend_library)?;
    } else if mapping.finalize().is_some() || mapping.destroy().is_some() {
        builder
            .build_store(storage, initializer.get_type().const_zero())
            .map_err(CodegenFailure::backend_library)?;
    }

    builder.build_return(None).map_err(CodegenFailure::backend_library)?;

    Ok(detach)
}

fn declare_static_callback<'context>(
    module: &Module<'context>,
    name: &str,
    block_name: &str,
    types: &LlvmTypeMappings<'context, '_>,
) -> FunctionValue<'context> {
    crate::native::declare_callback(
        module,
        name,
        block_name,
        types.context().void_type().fn_type(&[], false),
        types.target(),
    )
}

pub(super) fn pointer_type<'context>(
    types: &LlvmTypeMappings<'context, '_>,
) -> Result<PointerType<'context>, CodegenFailure> {
    let BasicTypeEnum::PointerType(pointer) = types.default_pointer_type()? else {
        panic!("static-storage realization violated an established compiler contract");
    };

    Ok(pointer)
}

#[cfg(test)]
mod tests {
    use bray_symbols::NativeSymbolBinding;
    use inkwell::context::Context;
    use inkwell::module::Linkage;

    use super::{native_static_definition_linkage, physical_static_global};

    #[test]
    fn replacing_static_placeholder_preserves_later_native_symbol_names() {
        let context = Context::create();
        let module = context.create_module("static-placeholder");
        let placeholder = module.add_global(context.i8_type(), None, "counter");
        let reference = module.add_global(context.ptr_type(Default::default()), None, "reference");

        reference.set_initializer(&placeholder.as_pointer_value());

        let ty = context.struct_type(&[context.i64_type().into()], true);
        let initializer = ty.const_named_struct(&[context.i64_type().const_int(7, false).into()]);
        let physical = physical_static_global(&module, "counter", initializer.into());

        physical.set_initializer(&initializer);

        let exported = module.add_global(context.i64_type(), None, "counter.unresolved");

        exported.set_initializer(&context.i64_type().const_int(9, false));

        assert_eq!(
            exported.get_name().to_str().expect("fixture path must contain UTF-8"),
            "counter.unresolved"
        );

        assert_eq!(
            reference
                .get_initializer()
                .expect("fixture `get_initializer` call must succeed")
                .into_pointer_value(),
            physical.as_pointer_value()
        );

        assert!(module.verify().is_ok());
    }

    #[test]
    fn native_static_definitions_preserve_the_selected_binding_strength() {
        assert_eq!(native_static_definition_linkage(NativeSymbolBinding::Strong), Linkage::External);

        assert_eq!(native_static_definition_linkage(NativeSymbolBinding::Weak), Linkage::WeakAny);
    }
}
