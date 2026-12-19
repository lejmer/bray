use bray_codegen::{CodegenCallableSignature, CodegenInstanceKey, CodegenMappings};
use inkwell::module::Module;
use inkwell::values::{FunctionValue, PointerValue};

pub(super) fn mapped_instance_function<'context, 'mappings>(
    module: &Module<'context>,
    mappings: &'mappings CodegenMappings,
    instance: &CodegenInstanceKey,
) -> (FunctionValue<'context>, &'mappings CodegenCallableSignature) {
    let symbol = mappings
        .instance_symbol(instance)
        .expect("static-storage realization requires an established mapping or value");

    let function = module
        .get_function(symbol.name().as_str())
        .expect("static-storage realization requires an established mapping or value");

    (function, symbol.signature())
}

pub(super) fn static_outcome(callback: FunctionValue<'_>) -> PointerValue<'_> {
    callback
        .get_last_param()
        .and_then(|value| match value {
            inkwell::values::BasicValueEnum::PointerValue(pointer) => Some(pointer),
            _ => None,
        })
        .expect("static callback must carry its outcome pointer")
}
