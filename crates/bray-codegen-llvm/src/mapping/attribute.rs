use bray_codegen::{CodegenFailure, CodegenValueAttribute};
use inkwell::attributes::Attribute;
use inkwell::context::Context;
use inkwell::types::AnyType;

use super::LlvmTypeMappings;

pub(crate) fn enum_attribute(name: &str, value: u64, context: &Context) -> Result<Attribute, CodegenFailure> {
    let kind = attribute_kind(name)?;

    Ok(context.create_enum_attribute(kind, value))
}

pub(crate) fn read_only_memory_attribute(context: &Context) -> Result<Attribute, CodegenFailure> {
    // LLVM 22 encodes Ref in two bits for each of its six memory locations.
    enum_attribute("memory", 0b01_01_01_01_01_01, context)
}

pub(crate) fn type_attribute(
    name: &str,
    pointee: bray_symbols::TypeId,
    types: &mut LlvmTypeMappings<'_, '_>,
) -> Result<Attribute, CodegenFailure> {
    let kind = attribute_kind(name)?;

    let pointee = types.map(pointee)?.as_any_type_enum();

    Ok(types.context().create_type_attribute(kind, pointee))
}

fn attribute_kind(name: &str) -> Result<u32, CodegenFailure> {
    let kind = Attribute::get_named_enum_kind_id(name);

    assert_ne!(kind, 0, "the linked LLVM must define the enum attribute {name:?}");

    Ok(kind)
}

pub(crate) fn value_attribute(
    attribute: CodegenValueAttribute,
    context: &Context,
) -> Result<Attribute, CodegenFailure> {
    let (name, value) = match attribute {
        CodegenValueAttribute::InRegister => ("inreg", 0),
        CodegenValueAttribute::NoAlias => ("noalias", 0),
        CodegenValueAttribute::NonNull => ("nonnull", 0),
        CodegenValueAttribute::NoUndef => ("noundef", 0),
        CodegenValueAttribute::StackAlignment16 => ("alignstack", 16),
        CodegenValueAttribute::ReadOnly => ("readonly", 0),
        CodegenValueAttribute::Aligned(bytes) => ("align", bytes.get()),
        CodegenValueAttribute::Dereferenceable(bytes) => ("dereferenceable", bytes.get()),
    };

    enum_attribute(name, value, context)
}
