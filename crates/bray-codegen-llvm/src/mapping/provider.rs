use bray_codegen::CodegenFailure;
use inkwell::values::IntValue;
use inkwell::{builder::Builder, module::Module};

use super::LlvmTypeMappings;

/// Archives resolve this reference to the final consumer's descriptor at link time.
/// Known resident final images need neither a root nor a descriptor lookup.
pub(crate) fn key<'context>(
    module: &Module<'context>,
    builder: &Builder<'context>,
    types: &LlvmTypeMappings<'context, '_>,
) -> Result<IntValue<'context>, CodegenFailure> {
    let usize = crate::native::pointer_integer_type(types.context(), types.target());

    let Some(host) = types.mappings().product_host() else {
        return Ok(usize.const_zero());
    };

    if !host.requires_provider_reference() {
        return Ok(usize.const_zero());
    }

    let descriptor = module
        .get_global(host.descriptor_symbol().as_str())
        .expect("provider-dependent code requires its final-consumer descriptor");

    builder
        .build_ptr_to_int(descriptor.as_pointer_value(), usize, "provider.descriptor")
        .map_err(CodegenFailure::backend_library)
}
