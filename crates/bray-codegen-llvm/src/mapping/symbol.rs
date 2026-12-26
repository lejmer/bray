use bray_codegen::{
    CodegenCallableSignature, CodegenFailure, CodegenIndirectParameterKind, CodegenInstance, CodegenIntegerExtension,
    CodegenLinkage, CodegenMappings, CodegenParameterMapping, CodegenPlacement, CodegenResultMapping,
    CodegenSymbolMapping, CodegenTarget, CodegenValueAttribute,
};
use bray_ir::MirUnitKey;
use bray_symbols::SymbolKind;
use inkwell::GlobalVisibility;
use inkwell::attributes::AttributeLoc;
use inkwell::builder::Builder;
use inkwell::module::{Linkage, Module};
use inkwell::values::{BasicMetadataValueEnum, CallSiteValue, FunctionValue, PointerValue};

use super::LlvmTypeMappings;
use super::attribute::{enum_attribute, type_attribute, value_attribute};

pub(crate) fn declare_symbols<'context, 'mappings>(
    module: &Module<'context>,
    mappings: &'mappings CodegenMappings,
    target: &CodegenTarget,
    types: &mut LlvmTypeMappings<'context, 'mappings>,
) -> Result<(), CodegenFailure> {
    for mapping in mappings.symbols() {
        let placement = mapping.placement_in(mappings.unit());

        let data_type = match mapping.key() {
            bray_codegen::CodegenSymbolKey::CleanupStorage(_) => {
                Some(super::cleanup::descriptor_type(types.context(), target))
            }
            bray_codegen::CodegenSymbolKey::FrameFactory(_) => Some(super::frame::factory_type(types.context())),
            _ => None,
        };

        if let Some(data_type) = data_type {
            let defined = placement.is_some_and(|placement| placement != CodegenPlacement::Copy);

            declare_constant(module, data_type, target, mapping, defined);
            continue;
        }

        declare_symbol(module, mapping, target, placement, types)?;

        declare_native_entry(module, mapping, target, placement, types)?;
    }

    super::static_storage::declare_static_storages(module, mappings, target, types)?;

    Ok(())
}

fn declare_constant<'context>(
    module: &Module<'context>,
    ty: inkwell::types::StructType<'context>,
    target: &CodegenTarget,
    mapping: &CodegenSymbolMapping,
    defined: bool,
) {
    let global = module.add_global(ty, None, mapping.name().as_str());

    global.set_constant(true);
    global.set_visibility(GlobalVisibility::Hidden);

    if defined {
        assert_eq!(
            mapping.linkage(),
            CodegenLinkage::LinkOnce,
            "frame data shares its concrete callable identity"
        );

        global.set_linkage(Linkage::WeakODR);

        crate::comdat::attach_any(module, global, mapping.name().as_str(), target.machine().object_format());
    }
}

fn declare_symbol<'context>(
    module: &Module<'context>,
    mapping: &CodegenSymbolMapping,
    target: &CodegenTarget,
    placement: Option<CodegenPlacement>,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<FunctionValue<'context>, CodegenFailure> {
    let native_type = crate::native::symbol_function_type(types.context(), target, mapping.key());

    let function_type = native_type.unwrap_or(types.function_type(mapping.signature())?);
    let function = module.add_function(mapping.name().as_str(), function_type, None);

    apply_linkage(module, function, mapping, target, placement)?;

    if native_type.is_some() {
        function.set_call_conventions(0);
        apply_native_attributes(function, mapping, target, types)?;
    } else {
        function.set_call_conventions(call_convention(mapping.signature(), target)?);
        apply_signature_attributes(function, mapping, types)?;
        apply_predicate_attributes(function, mapping, types)?;
    }

    Ok(function)
}

/// Returns the address that a callable value for a declared symbol has at run time.
pub(crate) fn callable_address<'context>(
    module: &Module<'context>,
    mappings: &CodegenMappings,
    key: &bray_codegen::CodegenSymbolKey,
) -> inkwell::values::PointerValue<'context> {
    let symbol = mappings
        .symbol(key)
        .unwrap_or_else(|| panic!("a callable value needs the declared symbol {key:?}"));

    if matches!(key, bray_codegen::CodegenSymbolKey::FrameFactory(_)) {
        return module
            .get_global(symbol.name().as_str())
            .unwrap_or_else(|| panic!("an asynchronous callable value needs the factory record {key:?}"))
            .as_pointer_value();
    }

    module
        .get_function(symbol.callable_address_name().as_str())
        .unwrap_or_else(|| panic!("a callable value needs the declared function {key:?}"))
        .as_global_value()
        .as_pointer_value()
}

fn declare_native_entry<'context>(
    module: &Module<'context>,
    mapping: &CodegenSymbolMapping,
    target: &CodegenTarget,
    placement: Option<CodegenPlacement>,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<Option<FunctionValue<'context>>, CodegenFailure> {
    let Some(native_entry) = mapping.native_entry() else {
        return Ok(None);
    };

    let entry_mapping = CodegenSymbolMapping::new(
        mapping.key().clone(),
        native_entry.name().clone(),
        native_entry.linkage(),
        mapping.signature().clone().without_panic_report_context(),
    );

    declare_symbol(module, &entry_mapping, target, placement, types).map(Some)
}

pub(crate) fn apply_instance_optimization_attributes(
    function: FunctionValue<'_>,
    instance: &CodegenInstance,
    types: &LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    if is_static_trait_fulfillment(instance.key().template()) {
        apply_enum_attribute(function, AttributeLoc::Function, "inlinehint", 0, types)?;
    }

    Ok(())
}

/// States that a predicate returns and only reads the storage that it observes. Its callers often live in another
/// module, where the body is not visible before the final link.
fn apply_predicate_attributes(
    function: FunctionValue<'_>,
    mapping: &CodegenSymbolMapping,
    types: &LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    let bray_codegen::CodegenSymbolKey::Instance(instance) = mapping.key() else {
        return Ok(());
    };

    if !matches!(instance.template(), MirUnitKey::Predicate(_)) {
        return Ok(());
    }

    apply_enum_attribute(function, AttributeLoc::Function, "willreturn", 0, types)?;

    let outcome = usize::from(mapping.signature().has_panic_report_context());
    let observed = function.get_type().get_param_types().len() - outcome;

    for (index, parameter) in (0_u32..).zip(function.get_param_iter().take(observed)) {
        if parameter.is_pointer_value() {
            apply_enum_attribute(function, AttributeLoc::Param(index), "readonly", 0, types)?;
            apply_enum_attribute(function, AttributeLoc::Param(index), "captures", 0, types)?;
        }
    }

    Ok(())
}

fn is_static_trait_fulfillment(template: &MirUnitKey) -> bool {
    match template {
        MirUnitKey::Bound(key) => key.declared_owner().kind() == SymbolKind::TraitCallableFulfillment,
        MirUnitKey::ImportedExecutable(key) => key.owner().kind() == SymbolKind::TraitCallableFulfillment,
        MirUnitKey::ExecutableHost(_)
        | MirUnitKey::GeneratedLifecycle(_)
        | MirUnitKey::CompilerProvidedCallable(_)
        | MirUnitKey::ExternalCallable(_)
        | MirUnitKey::Predicate(_)
        | MirUnitKey::ExternalRuntimeDefault(_) => false,
    }
}

pub(crate) fn project_fallbacks<'context>(
    module: &Module<'context>,
    mappings: &CodegenMappings,
    target: &CodegenTarget,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<(), CodegenFailure> {
    if target.machine().object_format() != bray_target::ObjectFormat::Coff {
        return Ok(());
    }

    for mapping in mappings.symbols() {
        if mapping.linkage() != CodegenLinkage::Fallback || !mapping.defines_in(mappings.unit()) {
            continue;
        }

        let function = module.get_function(mapping.name().as_str()).unwrap_or_else(|| {
            panic!(
                "translated fallback {} must have its declared function",
                mapping.name().as_str()
            )
        });

        let implementation = format!("__bray_fallback.{}", mapping.name().as_str());

        function.as_global_value().set_name(&implementation);

        crate::comdat::attach_any(
            module,
            function.as_global_value(),
            &implementation,
            target.machine().object_format(),
        );

        // Calls and addresses must resolve through the public provider even within this unit.
        // COFF weak externals suppress lazy archive searches, so use a deferred alternate name.
        let declaration = declare_symbol(module, mapping, target, None, types)?;

        function.replace_all_uses_with(declaration);

        let native_target = bray_target::NativeTarget::for_identity(target.identity())
            .expect("COFF fallback requires a supported native target");

        let option = format!(
            "/alternatename:{}={}",
            native_target.object_symbol_name(mapping.name().as_str()),
            native_target.object_symbol_name(&implementation)
        );

        let context = module.get_context();
        let metadata = context.metadata_node(&[context.metadata_string(&option).into()]);

        module
            .add_global_metadata("llvm.linker.options", &metadata)
            .expect("fallback alternate name must be valid LLVM metadata");
    }

    Ok(())
}

fn apply_native_attributes(
    function: FunctionValue<'_>,
    mapping: &CodegenSymbolMapping,
    target: &CodegenTarget,
    types: &LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    if let bray_codegen::CodegenSymbolKey::Runtime(reference) = mapping.key() {
        for (location, attribute) in crate::native::runtime_attributes(types.context(), target, reference.role())? {
            function.add_attribute(location, attribute);
        }

        return Ok(());
    }

    Ok(())
}

fn apply_linkage(
    module: &Module<'_>,
    function: FunctionValue<'_>,
    mapping: &CodegenSymbolMapping,
    target: &CodegenTarget,
    placement: Option<CodegenPlacement>,
) -> Result<(), CodegenFailure> {
    let linkage = match (mapping.linkage(), placement) {
        // The unit that emits the definition decides about its section and its merging.
        (_, Some(CodegenPlacement::Copy)) => Linkage::AvailableExternally,
        // LLVM can drop the definition once it has inlined every call.
        (_, Some(CodegenPlacement::Local)) => Linkage::Internal,
        (CodegenLinkage::Weak | CodegenLinkage::Fallback | CodegenLinkage::LinkOnce, None) => Linkage::External,
        (CodegenLinkage::Private, _) => Linkage::Private,
        (CodegenLinkage::Internal, _) => Linkage::External,
        (CodegenLinkage::External | CodegenLinkage::Import | CodegenLinkage::Export, _) => Linkage::External,
        (CodegenLinkage::Weak | CodegenLinkage::Fallback, Some(CodegenPlacement::Shared)) => Linkage::WeakAny,
        (CodegenLinkage::LinkOnce, Some(CodegenPlacement::Shared)) => Linkage::WeakODR,
        (CodegenLinkage::Common, _) => panic!(
            "function linkage mapping receives no common linkage, which no realization produces: symbol {} on target {:?}",
            mapping.name().as_str(),
            target.triple()
        ),
    };

    function.set_linkage(linkage);

    if linkage == Linkage::Internal {
        return Ok(());
    }

    if linkage == Linkage::WeakODR {
        crate::comdat::attach_any(
            module,
            function.as_global_value(),
            mapping.name().as_str(),
            target.machine().object_format(),
        );
    }

    if matches!(mapping.linkage(), CodegenLinkage::Internal | CodegenLinkage::LinkOnce) {
        function.as_global_value().set_visibility(GlobalVisibility::Hidden);
    }

    Ok(())
}

fn apply_signature_attributes(
    function: FunctionValue<'_>,
    mapping: &CodegenSymbolMapping,
    types: &mut LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    let signature = mapping.signature();
    let mut parameter_index = 0_u32;

    match signature.result() {
        CodegenResultMapping::Void => {}
        CodegenResultMapping::Direct { extension, attributes, .. } => {
            apply_extension(function, AttributeLoc::Return, *extension, types)?;
            apply_value_attributes(function, AttributeLoc::Return, attributes, types)?;
        }
        CodegenResultMapping::Indirect { pointee, alignment, attributes, .. } => {
            for attribute in result_storage_attributes(signature, *pointee, types)? {
                function.add_attribute(AttributeLoc::Param(0), attribute);
            }

            apply_alignment(function, AttributeLoc::Param(0), alignment.get(), types)?;
            apply_value_attributes(function, AttributeLoc::Param(0), attributes, types)?;

            parameter_index = 1;
        }
    }

    for parameter in signature.parameters() {
        let location = AttributeLoc::Param(parameter_index);

        match parameter {
            CodegenParameterMapping::Ignore => continue,
            CodegenParameterMapping::Direct { extension, attributes, .. } => {
                apply_extension(function, location, *extension, types)?;
                apply_value_attributes(function, location, attributes, types)?;
            }
            CodegenParameterMapping::Indirect { pointee, kind, alignment, attributes, .. } => {
                if *kind == CodegenIndirectParameterKind::ByValue {
                    apply_type_attribute(function, location, "byval", *pointee, types)?;
                }

                apply_alignment(function, location, alignment.get(), types)?;
                apply_value_attributes(function, location, attributes, types)?;
            }
        }

        let count: u32 = crate::conversion::resource_limit(
            parameter.machine_value_count(),
            bray_diagnostics::DiagnosticCodegenResource::AbiParameterCount,
        )?;

        parameter_index = parameter_index.checked_add(count).ok_or_else(|| {
            CodegenFailure::resource_limit(
                bray_diagnostics::DiagnosticCodegenResource::AbiParameterCount,
                u128::from(parameter_index) + u128::from(count),
            )
        })?;
    }

    if signature.has_panic_report_context() {
        // The caller owns this hidden destination independently of semantic arguments/results. The callee keeps no
        // pointer to it, so stores to other memory leave it unchanged.
        apply_enum_attribute(function, AttributeLoc::Param(parameter_index), "noalias", 0, types)?;
        apply_enum_attribute(function, AttributeLoc::Param(parameter_index), "captures", 0, types)?;
    }

    Ok(())
}

/// Describes the storage that a caller provides for an indirect result.
///
/// The convention of the platform can require the callee to return the address of that storage, which keeps a function
/// from ending in a jump to the function that produces its result. Bray's own convention has no such rule, so its
/// storage is an ordinary pointer with the same guarantees.
fn result_storage_attributes(
    signature: &CodegenCallableSignature,
    pointee: bray_symbols::TypeId,
    types: &mut LlvmTypeMappings<'_, '_>,
) -> Result<Vec<inkwell::attributes::Attribute>, CodegenFailure> {
    if signature.abi() != bray_symbols::CallableAbi::Bray {
        return Ok(vec![type_attribute("sret", pointee, types)?]);
    }

    let mapped = types.map(pointee)?;
    let size = types.target_data().get_store_size(&mapped);

    Ok(vec![
        enum_attribute("dereferenceable", size, types.context())?,
        enum_attribute("writable", 0, types.context())?,
        enum_attribute("dead_on_unwind", 0, types.context())?,
    ])
}

pub(crate) fn apply_signature_call_attributes(
    call: CallSiteValue<'_>,
    signature: &bray_codegen::CodegenCallableSignature,
    types: &mut LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    let mut parameter_index = 0_u32;

    match signature.result() {
        CodegenResultMapping::Void => {}
        CodegenResultMapping::Direct { extension, attributes, .. } => {
            apply_call_extension(call, AttributeLoc::Return, *extension, types)?;
            apply_call_value_attributes(call, AttributeLoc::Return, attributes, types)?;
        }
        CodegenResultMapping::Indirect { pointee, alignment, attributes, .. } => {
            for attribute in result_storage_attributes(signature, *pointee, types)? {
                call.add_attribute(AttributeLoc::Param(0), attribute);
            }

            apply_call_alignment(call, AttributeLoc::Param(0), alignment.get(), types)?;
            apply_call_value_attributes(call, AttributeLoc::Param(0), attributes, types)?;

            parameter_index = 1;
        }
    }

    for parameter in signature.parameters() {
        let location = AttributeLoc::Param(parameter_index);

        match parameter {
            CodegenParameterMapping::Ignore => continue,
            CodegenParameterMapping::Direct { extension, attributes, .. } => {
                apply_call_extension(call, location, *extension, types)?;
                apply_call_value_attributes(call, location, attributes, types)?;
            }
            CodegenParameterMapping::Indirect { pointee, kind, alignment, attributes, .. } => {
                if *kind == CodegenIndirectParameterKind::ByValue {
                    apply_call_type_attribute(call, location, "byval", *pointee, types)?;
                }

                apply_call_alignment(call, location, alignment.get(), types)?;
                apply_call_value_attributes(call, location, attributes, types)?;
            }
        }

        let count: u32 = crate::conversion::resource_limit(
            parameter.machine_value_count(),
            bray_diagnostics::DiagnosticCodegenResource::AbiParameterCount,
        )?;

        parameter_index = parameter_index.checked_add(count).ok_or_else(|| {
            CodegenFailure::resource_limit(
                bray_diagnostics::DiagnosticCodegenResource::AbiParameterCount,
                u128::from(parameter_index) + u128::from(count),
            )
        })?;
    }

    if signature.has_panic_report_context() {
        apply_call_enum_attribute(call, AttributeLoc::Param(parameter_index), "noalias", 0, types)?;
        apply_call_enum_attribute(call, AttributeLoc::Param(parameter_index), "captures", 0, types)?;
    }

    Ok(())
}

fn apply_call_extension(
    call: CallSiteValue<'_>,
    location: AttributeLoc,
    extension: Option<CodegenIntegerExtension>,
    types: &LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    let name = match extension {
        Some(CodegenIntegerExtension::Sign) => "signext",
        Some(CodegenIntegerExtension::Zero) => "zeroext",
        None => return Ok(()),
    };

    apply_call_enum_attribute(call, location, name, 0, types)
}

fn apply_call_value_attributes(
    call: CallSiteValue<'_>,
    location: AttributeLoc,
    attributes: &[CodegenValueAttribute],
    types: &LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    for attribute in attributes {
        call.add_attribute(location, value_attribute(*attribute, types.context())?);
    }

    Ok(())
}

fn apply_call_alignment(
    call: CallSiteValue<'_>,
    location: AttributeLoc,
    alignment: u64,
    types: &LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    apply_call_enum_attribute(call, location, "align", alignment, types)
}

fn apply_call_enum_attribute(
    call: CallSiteValue<'_>,
    location: AttributeLoc,
    name: &str,
    value: u64,
    types: &LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    call.add_attribute(location, enum_attribute(name, value, types.context())?);

    Ok(())
}

fn apply_call_type_attribute(
    call: CallSiteValue<'_>,
    location: AttributeLoc,
    name: &str,
    pointee: bray_symbols::TypeId,
    types: &mut LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    call.add_attribute(location, type_attribute(name, pointee, types)?);

    Ok(())
}

fn apply_extension(
    function: FunctionValue<'_>,
    location: AttributeLoc,
    extension: Option<CodegenIntegerExtension>,
    types: &LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    let name = match extension {
        Some(CodegenIntegerExtension::Sign) => "signext",
        Some(CodegenIntegerExtension::Zero) => "zeroext",
        None => return Ok(()),
    };

    apply_enum_attribute(function, location, name, 0, types)
}

fn apply_value_attributes(
    function: FunctionValue<'_>,
    location: AttributeLoc,
    attributes: &[CodegenValueAttribute],
    types: &LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    for attribute in attributes {
        function.add_attribute(location, value_attribute(*attribute, types.context())?);
    }

    Ok(())
}

fn apply_alignment(
    function: FunctionValue<'_>,
    location: AttributeLoc,
    alignment: u64,
    types: &LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    apply_enum_attribute(function, location, "align", alignment, types)
}

fn apply_enum_attribute(
    function: FunctionValue<'_>,
    location: AttributeLoc,
    name: &str,
    value: u64,
    types: &LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    function.add_attribute(location, enum_attribute(name, value, types.context())?);

    Ok(())
}

fn apply_type_attribute(
    function: FunctionValue<'_>,
    location: AttributeLoc,
    name: &str,
    pointee: bray_symbols::TypeId,
    types: &mut LlvmTypeMappings<'_, '_>,
) -> Result<(), CodegenFailure> {
    function.add_attribute(location, type_attribute(name, pointee, types)?);

    Ok(())
}

pub(crate) fn call_convention(
    signature: &bray_codegen::CodegenCallableSignature,
    target: &CodegenTarget,
) -> Result<u32, CodegenFailure> {
    let Some(convention) = target.abi().convention(signature.abi()) else {
        panic!(
            "native target {:?} must map callable ABI {:?} to a calling convention",
            target.triple(),
            signature.abi()
        );
    };

    match convention.as_str() {
        "bray-x86_64" | "c" | "ccc" => Ok(0),
        "sysv64" => Ok(78),
        "win64" => Ok(79),
        name => panic!(
            "native target {:?} must name an LLVM calling convention for callable ABI {:?}, found {name:?}",
            target.triple(),
            signature.abi()
        ),
    }
}

pub(crate) fn invoke_with_outcome<'context>(
    builder: &Builder<'context>,
    function: FunctionValue<'context>,
    signature: &CodegenCallableSignature,
    semantic_arguments: &[BasicMetadataValueEnum<'context>],
    outcome: PointerValue<'context>,
    name: &str,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<CallSiteValue<'context>, CodegenFailure> {
    let mut arguments = semantic_arguments.to_vec();

    if signature.has_panic_report_context() {
        arguments.push(outcome.into());
    }

    let call = builder
        .build_call(function, &arguments, name)
        .map_err(CodegenFailure::backend_library)?;

    call.set_call_convention(function.get_call_conventions());
    apply_signature_call_attributes(call, signature, types)?;

    Ok(call)
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU16, NonZeroU64};

    use bray_bound_tree::BoundUnitKey;
    use bray_codegen::test_support::codegen_request;
    use bray_codegen::{
        CodegenCallableSignature, CodegenIndirectParameterKind, CodegenInstance, CodegenIntegerExtension,
        CodegenLinkage, CodegenMappings, CodegenNativeEntryMapping, CodegenParameterMapping, CodegenPlacement,
        CodegenResultMapping, CodegenSymbolMapping, CodegenTarget, CodegenTypeKind, CodegenTypeMapping,
        CodegenValueAttribute, TargetAddressSpaceKind,
    };
    use bray_ir::{
        MirBlockKind, MirExecutableTemplateId, MirFrameDescriptor, MirFrameState, MirFrameStateId,
        MirImportedExecutableKey, MirSourceAnchor, MirTerminatorKind, MirUnitBuilder, MirUnitId, MirUnitKey,
        MirUnitKind,
    };
    use bray_runtime_interface::{
        BinarySymbolName, ProtectedAsyncFrameId, ProtectedFrameAbiVersions, RuntimeAbiVersion,
    };
    use bray_symbols::testing::{intern_type, source_function_key};
    use bray_symbols::{
        CallableAbi, SemanticValueStore, SymbolId, SymbolKey, SymbolKind, TraitCallableFulfillmentSymbolId, TypeData,
    };
    use bray_target::{NativeTarget, TargetLayoutContract, TargetValueLayout};
    use inkwell::DLLStorageClass;
    use inkwell::attributes::AttributeLoc;
    use inkwell::context::Context;
    use inkwell::module::Linkage;

    use super::{
        apply_instance_optimization_attributes, apply_linkage, declare_native_entry, declare_symbols,
        is_static_trait_fulfillment,
    };
    use crate::machine::LlvmTargetMachine;
    use crate::mapping::LlvmTypeMappings;

    #[test]
    fn mapped_runtime_declarations_use_native_byte_extension() {
        let fixture = codegen_request();
        let request = fixture.request();
        let context = Context::create();
        let module = context.create_module("mapped.runtime");
        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);

        let machine =
            LlvmTargetMachine::create(&target).expect("fixture `LlvmTargetMachine::create` call must succeed");

        let target_data = machine.target_data();
        let mut types = LlvmTypeMappings::new(&context, request.mappings(), &target, &target_data);
        let role = bray_runtime_interface::RuntimeAbiRole::CurrentRunCancellationObservation;

        let mapping = CodegenSymbolMapping::new(
            bray_codegen::CodegenSymbolKey::Runtime(bray_ir::MirRuntimeReference::new(
                role,
                RuntimeAbiVersion::new(1, 0),
            )),
            BinarySymbolName::try_new(role.native_symbol().expect("fixture runtime role must have a native symbol"))
                .expect("fixture binary symbol name must be valid"),
            CodegenLinkage::Import,
            request.mappings().symbols()[0].signature().clone(),
        );

        let function = super::declare_symbol(&module, &mapping, &target, None, &mut types)
            .expect("fixture `super::declare_symbol` call must succeed");

        let zero_extend = inkwell::attributes::Attribute::get_named_enum_kind_id("zeroext");

        assert!(function.get_enum_attribute(AttributeLoc::Return, zero_extend).is_some());

        module.verify().expect("fixture `verify` call must succeed");
    }

    #[test]
    fn weak_linkage_is_emitted_only_by_the_defining_unit() {
        let fixture = codegen_request();
        let request = fixture.request();
        let mapping = &request.mappings().symbols()[0];

        let weak = CodegenSymbolMapping::new(
            mapping.key().clone(),
            mapping.name().clone(),
            CodegenLinkage::Weak,
            mapping.signature().clone(),
        );

        let context = Context::create();
        let module = context.create_module("weak");

        let function = module.add_function(weak.name().as_str(), context.void_type().fn_type(&[], false), None);

        assert_eq!(
            apply_linkage(&module, function, &weak, request.target(), Some(CodegenPlacement::Shared)),
            Ok(())
        );

        assert_eq!(function.get_linkage(), Linkage::WeakAny);

        assert_eq!(function.as_global_value().get_dll_storage_class(), DLLStorageClass::Default);

        let reference_module = context.create_module("weak-reference");

        let reference =
            reference_module.add_function(weak.name().as_str(), context.void_type().fn_type(&[], false), None);

        assert_eq!(
            apply_linkage(&reference_module, reference, &weak, request.target(), None),
            Ok(())
        );

        assert_eq!(reference.get_linkage(), Linkage::External);
    }

    #[test]
    fn referenced_callbacks_declare_their_native_entry() {
        let fixture = codegen_request();
        let request = fixture.request();
        let mapping = &request.mappings().symbols()[0];

        let entry = BinarySymbolName::try_new("native_callback")
            .unwrap_or_else(|| panic!("callback symbol name must validate"));

        let callback = CodegenSymbolMapping::new(
            mapping.key().clone(),
            mapping.name().clone(),
            CodegenLinkage::LinkOnce,
            mapping.signature().clone(),
        )
        .with_native_entry(CodegenNativeEntryMapping::new(entry.clone(), CodegenLinkage::Export));

        let Ok(machine) = LlvmTargetMachine::create(request.target()) else {
            panic!("test target must construct an LLVM machine");
        };

        let target_data = machine.target_data();
        let context = Context::create();
        let module = context.create_module("callback-reference");

        let mut types = LlvmTypeMappings::new(&context, request.mappings(), request.target(), &target_data);

        let declaration = declare_native_entry(&module, &callback, request.target(), None, &mut types)
            .unwrap_or_else(|error| panic!("callback entry must declare: {error:?}"))
            .unwrap_or_else(|| panic!("callback entry must exist"));

        assert_eq!(declaration.get_name().to_str(), Ok(entry.as_str()));
        assert_eq!(declaration.get_linkage(), Linkage::External);
        assert_eq!(declaration.count_basic_blocks(), 0);
    }

    #[test]
    fn coff_fallback_definitions_do_not_claim_odr_equivalence() {
        let fixture = codegen_request();
        let mapping = &fixture.request().mappings().symbols()[0];

        let fallback = CodegenSymbolMapping::new(
            mapping.key().clone(),
            mapping.name().clone(),
            CodegenLinkage::Fallback,
            mapping.signature().clone(),
        );

        let target = CodegenTarget::for_native(NativeTarget::X86_64WindowsMsvc);
        let context = Context::create();
        let module = context.create_module("coff-fallback");

        let function = module.add_function(fallback.name().as_str(), context.void_type().fn_type(&[], false), None);

        assert_eq!(
            apply_linkage(&module, function, &fallback, &target, Some(CodegenPlacement::Shared)),
            Ok(())
        );

        assert_eq!(function.get_linkage(), Linkage::WeakAny);
        assert!(!module.print_to_string().to_string().contains("comdat"));
    }

    #[test]
    fn fallback_calls_and_addresses_remain_replaceable_on_every_native_target() {
        for target in NativeTarget::ALL {
            let fixture = bray_codegen::test_support::codegen_request_for_target_and_backend(
                target,
                codegen_request().request().backend().clone(),
            );

            let request = fixture.request();
            let original = &request.mappings().symbols()[0];

            let fallback = CodegenSymbolMapping::new(
                original.key().clone(),
                original.name().clone(),
                CodegenLinkage::Fallback,
                original.signature().clone(),
            );

            let mappings = bray_codegen::CodegenMappings::new(
                request.unit(),
                request.target(),
                request.mappings().types().iter().cloned(),
                request.mappings().instance_types().iter().cloned(),
                [fallback],
                request.mappings().constants().iter().cloned(),
                request.mappings().constant_terms().iter().cloned(),
                request.mappings().callables().iter().cloned(),
                request.mappings().operations().iter().cloned(),
                request.mappings().static_storages().iter().cloned(),
                request.mappings().native_storages().iter().cloned(),
                request.mappings().terminators().iter().cloned(),
                request.mappings().debug_locations().iter().cloned(),
            );

            let context = Context::create();
            let module = context.create_module("fallback-references");

            let machine = LlvmTargetMachine::create(request.target())
                .expect("fixture `LlvmTargetMachine::create` call must succeed");

            let target_data = machine.target_data();

            let mut types = LlvmTypeMappings::new(&context, &mappings, request.target(), &target_data);

            let function_type = context.void_type().fn_type(&[], false);
            let function = module.add_function(original.name().as_str(), function_type, None);
            let body = context.append_basic_block(function, "body");
            let caller = module.add_function("caller", function_type, None);
            let caller_body = context.append_basic_block(caller, "caller.body");
            let builder = context.create_builder();

            super::apply_linkage(
                &module,
                function,
                &mappings.symbols()[0],
                request.target(),
                Some(CodegenPlacement::Shared),
            )
            .expect("fixture `apply_linkage` call must succeed");

            builder.position_at_end(body);

            builder.build_return(None).expect("fixture `build_return` call must succeed");

            builder.position_at_end(caller_body);

            builder
                .build_call(function, &[], "")
                .expect("fixture `build_call` call must succeed");

            builder.build_return(None).expect("fixture `build_return` call must succeed");

            let address = module.add_global(function.as_global_value().as_pointer_value().get_type(), None, "address");

            address.set_initializer(&function.as_global_value().as_pointer_value());

            super::project_fallbacks(&module, &mappings, request.target(), &mut types)
                .expect("fixture `super::project_fallbacks` call must succeed");

            let public = module
                .get_function(original.name().as_str())
                .expect("fixture `get_function` call must succeed");

            let coff = target.object_format() == bray_target::ObjectFormat::Coff;
            let text = module.print_to_string().to_string();

            assert_eq!(public.count_basic_blocks(), u32::from(!coff));

            assert_eq!(
                address.get_initializer(),
                Some(public.as_global_value().as_pointer_value().into())
            );

            assert_eq!(text.contains("/alternatename:"), coff);
            assert!(text.contains(&format!("call void @{}()", original.name().as_str())));

            if coff {
                let implementation = module
                    .get_function(&format!("__bray_fallback.{}", original.name().as_str()))
                    .expect("fixture `get_function` call must succeed");

                assert_eq!(implementation.count_basic_blocks(), 1);
                assert_eq!(implementation.get_linkage(), Linkage::WeakAny);
                assert!(text.contains("comdat any"));
                assert!(!text.contains("comdat exactmatch"));
            } else {
                assert_eq!(public.get_linkage(), Linkage::WeakAny);
            }
        }
    }

    #[test]
    fn link_once_definitions_use_supported_comdat_linkage() {
        let fixture = codegen_request();
        let mapping = &fixture.request().mappings().symbols()[0];

        let link_once = CodegenSymbolMapping::new(
            mapping.key().clone(),
            mapping.name().clone(),
            CodegenLinkage::LinkOnce,
            mapping.signature().clone(),
        );

        for native_target in NativeTarget::ALL {
            let target = CodegenTarget::for_native(native_target);
            let context = Context::create();
            let module = context.create_module("link-once");

            let function =
                module.add_function(link_once.name().as_str(), context.void_type().fn_type(&[], false), None);

            assert_eq!(
                apply_linkage(&module, function, &link_once, &target, Some(CodegenPlacement::Shared)),
                Ok(())
            );

            assert_eq!(function.get_linkage(), Linkage::WeakODR);

            assert_eq!(
                module.print_to_string().to_string().contains("comdat any"),
                matches!(
                    native_target.object_format(),
                    bray_target::ObjectFormat::Coff | bray_target::ObjectFormat::Elf
                )
            );
        }
    }

    #[test]
    fn deduplicated_symbols_remain_available_to_other_codegen_units() {
        let fixture = codegen_request();
        let request = fixture.request();
        let mapping = &request.mappings().symbols()[0];

        let link_once = CodegenSymbolMapping::new(
            mapping.key().clone(),
            mapping.name().clone(),
            CodegenLinkage::LinkOnce,
            mapping.signature().clone(),
        );

        let context = Context::create();
        let module = context.create_module("link-once");

        let function = module.add_function(link_once.name().as_str(), context.void_type().fn_type(&[], false), None);

        assert_eq!(
            apply_linkage(&module, function, &link_once, request.target(), Some(CodegenPlacement::Shared)),
            Ok(())
        );

        assert_eq!(function.get_linkage(), Linkage::WeakODR);

        assert_eq!(function.as_global_value().get_visibility(), inkwell::GlobalVisibility::Hidden);
    }

    #[test]
    fn local_definitions_and_copies_never_reach_another_unit() {
        let fixture = codegen_request();
        let request = fixture.request();
        let mapping = &request.mappings().symbols()[0];

        let link_once = CodegenSymbolMapping::new(
            mapping.key().clone(),
            mapping.name().clone(),
            CodegenLinkage::LinkOnce,
            mapping.signature().clone(),
        );

        for (placement, linkage) in [
            (CodegenPlacement::Local, Linkage::Internal),
            (CodegenPlacement::Copy, Linkage::AvailableExternally),
        ] {
            let context = Context::create();
            let module = context.create_module("placement");

            let function =
                module.add_function(link_once.name().as_str(), context.void_type().fn_type(&[], false), None);

            assert_eq!(
                apply_linkage(&module, function, &link_once, request.target(), Some(placement)),
                Ok(())
            );

            assert_eq!(function.get_linkage(), linkage);
            assert!(function.as_global_value().get_comdat().is_none());
        }
    }

    #[test]
    fn coff_export_definitions_leave_image_exports_to_the_link_plan() {
        let fixture = codegen_request();
        let mapping = &fixture.request().mappings().symbols()[0];

        let exported = CodegenSymbolMapping::new(
            mapping.key().clone(),
            mapping.name().clone(),
            CodegenLinkage::Export,
            mapping.signature().clone(),
        );

        let context = Context::create();
        let module = context.create_module("coff-library-export");

        let function = module.add_function(exported.name().as_str(), context.void_type().fn_type(&[], false), None);

        let target = CodegenTarget::for_native(NativeTarget::X86_64WindowsMsvc);

        apply_linkage(&module, function, &exported, &target, Some(CodegenPlacement::Shared))
            .expect("fixture `apply_linkage` call must succeed");

        assert_eq!(function.get_linkage(), Linkage::External);

        assert_eq!(function.as_global_value().get_dll_storage_class(), DLLStorageClass::Default);
    }

    #[test]
    fn coff_imports_remain_ordinary_external_references() {
        let fixture = codegen_request();
        let mapping = &fixture.request().mappings().symbols()[0];

        let imported = CodegenSymbolMapping::new(
            mapping.key().clone(),
            mapping.name().clone(),
            CodegenLinkage::Import,
            mapping.signature().clone(),
        );

        let context = Context::create();
        let module = context.create_module("coff-import");

        let function = module.add_function(imported.name().as_str(), context.void_type().fn_type(&[], false), None);

        let target = CodegenTarget::for_native(NativeTarget::X86_64WindowsMsvc);

        assert_eq!(apply_linkage(&module, function, &imported, &target, None), Ok(()));

        assert_eq!(function.as_global_value().get_dll_storage_class(), DLLStorageClass::Default);
    }

    #[test]
    fn local_trait_fulfillments_are_static_dispatch_candidates() {
        let template = source_template(SymbolKind::TraitCallableFulfillment);

        assert!(is_static_trait_fulfillment(&template));
    }

    #[test]
    fn imported_trait_fulfillments_are_inlining_candidates() {
        let owner = TraitCallableFulfillmentSymbolId::from_symbol_id(SymbolId::new(7));

        let template =
            MirUnitKey::ImportedExecutable(MirImportedExecutableKey::new(owner.into(), MirExecutableTemplateId::ROOT));

        assert!(is_static_trait_fulfillment(&template));
    }

    #[test]
    fn ordinary_functions_keep_the_target_inlining_policy() {
        let template = source_template(SymbolKind::Function);

        assert!(!is_static_trait_fulfillment(&template));
    }

    #[test]
    fn protected_trait_fulfillments_receive_inline_hints() {
        let fixture = codegen_request();
        let request = fixture.request();

        let Ok(machine) = LlvmTargetMachine::create(request.target()) else {
            panic!("test target must construct an LLVM machine");
        };

        let target_data = machine.target_data();
        let context = Context::create();
        let module = context.create_module("instance-attributes");

        let types = LlvmTypeMappings::new(&context, request.mappings(), request.target(), &target_data);

        let fulfillment = protected_trait_fulfillment_instance();

        let fulfillment_function =
            module.add_function("trait_fulfillment", context.void_type().fn_type(&[], false), None);

        assert_eq!(
            apply_instance_optimization_attributes(fulfillment_function, &fulfillment, &types),
            Ok(())
        );

        let ordinary = CodegenInstance::non_generic(bray_testing::test_mir_unit(8));

        let ordinary_function = module.add_function("ordinary", context.void_type().fn_type(&[], false), None);

        assert_eq!(
            apply_instance_optimization_attributes(ordinary_function, &ordinary, &types),
            Ok(())
        );

        let inline_hint = inkwell::attributes::Attribute::get_named_enum_kind_id("inlinehint");

        assert!(
            fulfillment_function
                .get_enum_attribute(AttributeLoc::Function, inline_hint)
                .is_some()
        );

        assert!(
            ordinary_function
                .get_enum_attribute(AttributeLoc::Function, inline_hint)
                .is_none()
        );
    }

    #[test]
    fn declarations_apply_target_classified_pass_modes_and_attributes() {
        let fixture = codegen_request();
        let request = fixture.request();
        let mappings = request.mappings();

        let Ok(store) = SemanticValueStore::try_new() else {
            panic!("test semantic value store must be available");
        };

        let scalar = intern_type(&store, TypeData::Error);
        let pointer = intern_type(&store, TypeData::Slice(scalar));
        let four = NonZeroU64::new(4).unwrap_or(NonZeroU64::MIN);
        let eight = NonZeroU64::new(8).unwrap_or(NonZeroU64::MIN);
        let width = NonZeroU16::new(32).unwrap_or(NonZeroU16::MIN);

        let types = [
            CodegenTypeMapping::new(scalar, layout(4, four), CodegenTypeKind::SignedInteger(width)),
            CodegenTypeMapping::new(
                pointer,
                layout(8, eight),
                CodegenTypeKind::Pointer {
                    target: scalar,
                    address_space: TargetAddressSpaceKind::Default,
                },
            ),
        ];

        let signature = CodegenCallableSignature::new(
            [
                CodegenParameterMapping::Ignore,
                CodegenParameterMapping::direct(
                    scalar,
                    Some(CodegenIntegerExtension::Sign),
                    [
                        CodegenValueAttribute::NoUndef,
                        CodegenValueAttribute::StackAlignment16,
                    ],
                ),
                CodegenParameterMapping::indirect(
                    pointer,
                    scalar,
                    CodegenIndirectParameterKind::ByValue,
                    four,
                    [
                        CodegenValueAttribute::NonNull,
                        CodegenValueAttribute::ReadOnly,
                        CodegenValueAttribute::Aligned(eight),
                        CodegenValueAttribute::Dereferenceable(four),
                    ],
                ),
            ],
            CodegenResultMapping::indirect(pointer, scalar, four, [CodegenValueAttribute::NoAlias]),
            CallableAbi::C,
            true,
        );

        let symbols = mappings.symbols().iter().map(|mapping| {
            CodegenSymbolMapping::new(
                mapping.key().clone(),
                mapping.name().clone(),
                mapping.linkage(),
                signature.clone(),
            )
        });

        let mappings = CodegenMappings::new(
            request.unit(),
            request.target(),
            mappings.types().iter().cloned().chain(types),
            mappings.instance_types().iter().cloned(),
            symbols,
            mappings.constants().iter().cloned(),
            mappings.constant_terms().iter().cloned(),
            mappings.callables().iter().cloned(),
            mappings.operations().iter().cloned(),
            mappings.static_storages().iter().cloned(),
            mappings.native_storages().iter().cloned(),
            mappings.terminators().iter().cloned(),
            mappings.debug_locations().iter().cloned(),
        );

        let Ok(machine) = LlvmTargetMachine::create(request.target()) else {
            panic!("test target must construct an LLVM machine");
        };

        let target_data = machine.target_data();
        let context = Context::create();
        let module = context.create_module("attributes");
        let mut types = LlvmTypeMappings::new(&context, &mappings, request.target(), &target_data);

        assert_eq!(declare_symbols(&module, &mappings, request.target(), &mut types), Ok(()));

        let declaration = module.print_to_string().to_string();

        assert!(declaration.contains("sret(i32)"));
        assert!(declaration.contains("signext"));
        assert!(declaration.contains("alignstack(16)"));
        assert!(declaration.contains("byval(i32)"));
        assert!(declaration.contains("..."));

        let mapping = &mappings.symbols()[0];

        let protected = CodegenSymbolMapping::new(
            mapping.key().clone(),
            mapping.name().clone(),
            mapping.linkage(),
            signature.clone().with_panic_report_context(),
        );

        let function = super::declare_symbol(&module, &protected, request.target(), None, &mut types)
            .expect("fixture `super::declare_symbol` call must succeed");

        assert_eq!(function.count_params(), 4);

        for (name, value) in [("readonly", 0), ("align", 8), ("dereferenceable", 4)] {
            let attribute = function
                .get_enum_attribute(
                    AttributeLoc::Param(2),
                    inkwell::attributes::Attribute::get_named_enum_kind_id(name),
                )
                .unwrap_or_else(|| panic!("the parameter carries {name}"));

            assert_eq!(attribute.get_enum_value(), value, "{name}");
        }

        let exclusive = ["noalias", "captures"].map(inkwell::attributes::Attribute::get_named_enum_kind_id);

        for attribute in exclusive {
            assert!(function.get_enum_attribute(AttributeLoc::Param(3), attribute).is_some());
            assert!(function.get_enum_attribute(AttributeLoc::Param(2), attribute).is_none());
        }

        let caller = module.add_function("caller", function.get_type(), None);
        let builder = context.create_builder();

        builder.position_at_end(context.append_basic_block(caller, "entry"));

        let arguments: Vec<_> = caller.get_param_iter().map(Into::into).collect();

        let call = builder
            .build_call(function, &arguments, "")
            .expect("fixture `build_call` call must succeed");

        super::apply_signature_call_attributes(call, protected.signature(), &mut types)
            .expect("fixture `super::apply_signature_call_attributes` call must succeed");

        for attribute in exclusive {
            assert!(call.get_enum_attribute(AttributeLoc::Param(3), attribute).is_some());
        }

        builder.build_return(None).expect("fixture `build_return` call must succeed");

        module.verify().expect("fixture `verify` call must succeed");

        // Only Bray's own convention leaves a function free to end in a jump to the one that produces its result.
        let internal = CodegenSymbolMapping::new(
            mapping.key().clone(),
            mapping.name().clone(),
            mapping.linkage(),
            CodegenCallableSignature::new([], signature.result().clone(), CallableAbi::Bray, false),
        );

        let function = super::declare_symbol(&module, &internal, request.target(), None, &mut types)
            .expect("fixture `super::declare_symbol` call must succeed");

        let declaration = inkwell::values::AnyValue::print_to_string(&function).to_string();

        assert!(!declaration.contains("sret"));
        assert!(declaration.contains("dereferenceable(4)"));
        assert!(declaration.contains("noalias"));
    }

    fn layout(size: u64, alignment: NonZeroU64) -> TargetValueLayout {
        TargetValueLayout::new(size, alignment, TargetLayoutContract::Default)
    }

    fn source_template(kind: SymbolKind) -> MirUnitKey {
        let source_function = source_function_key();

        let Some(declaration) = source_function.source_declaration_id() else {
            panic!("test source function must retain its declaration identity");
        };

        let Some(owner) = SymbolKey::source_declaration(source_function, kind, declaration) else {
            panic!("test callable owner kind must support source declarations");
        };

        let source = bray_testing::test_bound_unit(0).key().source();

        let Some(key) = BoundUnitKey::callable_body(owner, source) else {
            panic!("test callable owner must admit a body");
        };

        MirUnitKey::Bound(key)
    }

    fn protected_trait_fulfillment_instance() -> CodegenInstance {
        let frame = ProtectedAsyncFrameId::new([7; 32]);
        let owner = TraitCallableFulfillmentSymbolId::from_symbol_id(SymbolId::new(9));
        let key = MirImportedExecutableKey::new(owner.into(), MirExecutableTemplateId::ROOT);

        let mut builder = MirUnitBuilder::for_imported_executable(
            bray_mir_construction::MirConstructionCapability::obtain(),
            MirUnitId::new(9),
            key,
            MirUnitKind::ProtectedAsyncFrame(frame),
            bray_testing::test_mir_target(),
        );

        let source = MirSourceAnchor::imported_executable(key);

        let Ok(entry) = builder.push_block(source.clone(), MirBlockKind::Ordinary) else {
            panic!("test protected-frame block must validate");
        };

        builder.set_terminator(entry, source, MirTerminatorKind::Return { value: None });

        let state = MirFrameState::new(MirFrameStateId::new(0), entry, bray_ir::MirFrameRetention::new(entry, []));

        let version = RuntimeAbiVersion::new(1, 0);

        let Ok(descriptor) = MirFrameDescriptor::new(
            frame,
            version,
            ProtectedFrameAbiVersions::uniform(version),
            bray_testing::test_mir_type(),
            None,
            [state],
        ) else {
            panic!("test protected-frame descriptor must validate");
        };

        builder.set_frame_descriptor(descriptor);

        let unit = builder.finish(entry);

        CodegenInstance::non_generic(unit)
    }
}
