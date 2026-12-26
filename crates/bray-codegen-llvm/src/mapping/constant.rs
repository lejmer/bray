use bray_codegen::{CodegenFailure, CodegenMappings, CodegenTypeBehavior, CodegenTypeKind};
use inkwell::module::Module;
use inkwell::types::BasicTypeEnum;
use inkwell::values::BasicValueEnum;

use super::{LlvmTypeMappings, pattern_scalar_type};

/// Builds the physical initializer of static storage.
pub(super) fn static_initializer<'context>(
    module: &Module<'context>,
    mapping: &bray_codegen::CodegenStaticStorageMapping,
    mappings: &CodegenMappings,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<BasicValueEnum<'context>, CodegenFailure> {
    physical_constant(
        module,
        Some(mapping),
        mapping.initial_value(),
        mapping.ty(),
        mapping.owner(),
        mappings,
        types,
    )
}

/// Builds the physical initializer of a constant that a callable reads.
pub(crate) fn constant_initializer<'context>(
    module: &Module<'context>,
    value: bray_symbols::ConstantValueId,
    representation: bray_symbols::TypeId,
    owner: &bray_codegen::CodegenInstanceKey,
    mappings: &CodegenMappings,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<BasicValueEnum<'context>, CodegenFailure> {
    physical_constant(module, None, value, representation, owner, mappings, types)
}

fn physical_constant<'context>(
    module: &Module<'context>,
    storage: Option<&bray_codegen::CodegenStaticStorageMapping>,
    value: bray_symbols::ConstantValueId,
    representation: bray_symbols::TypeId,
    owner: &bray_codegen::CodegenInstanceKey,
    mappings: &CodegenMappings,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<BasicValueEnum<'context>, CodegenFailure> {
    let constant = mappings
        .constant(value)
        .unwrap_or_else(|| panic!("constant realization for {owner:?} references unmapped constant {value:?}"));

    let ty = types.map(representation)?;

    match constant.data().kind() {
        bray_symbols::ConstantValueKind::Borrowed(_) | bray_symbols::ConstantValueKind::Place { .. } => {
            panic!("constant observation reached constant realization")
        }
        bray_symbols::ConstantValueKind::Callable(_) => {
            let symbol = mappings
                .constant_callable(owner, value)
                .unwrap_or_else(|| panic!("the callable value {value:?} in {owner:?} needs a function"));

            Ok(super::callable_address(module, mappings, symbol).into())
        }
        bray_symbols::ConstantValueKind::Boolean(value) => {
            let BasicTypeEnum::IntType(integer) = ty else {
                panic!(
                    "boolean constant {value:?} for {owner:?} uses representation {representation:?} mapped to {ty:?}"
                );
            };

            Ok(integer.const_int(u64::from(*value), false).into())
        }
        bray_symbols::ConstantValueKind::Character(value) => {
            let BasicTypeEnum::IntType(integer) = ty else {
                panic!(
                    "character constant {value:?} for {owner:?} uses representation {representation:?} mapped to {ty:?}"
                );
            };

            Ok(integer.const_int(u64::from(u32::from(*value)), false).into())
        }
        bray_symbols::ConstantValueKind::Integer(value) => {
            let BasicTypeEnum::IntType(integer) = ty else {
                panic!(
                    "integer constant {value:?} for {owner:?} uses representation {representation:?} mapped to {ty:?}"
                );
            };

            Ok(crate::translation::integer_constant(integer, value).into())
        }
        bray_symbols::ConstantValueKind::Real(bits) => real_constant(types, *bits),
        bray_symbols::ConstantValueKind::Complex { real, imaginary } => {
            let width = u64::from(crate::translation::real_width(*real)) / 8;

            let values = [
                (0, width, real_constant(types, *real)?),
                (width, width, real_constant(types, *imaginary)?),
            ];

            physical_aggregate(types, width.saturating_mul(2), values)
        }
        bray_symbols::ConstantValueKind::String(text) => {
            string_constant(module, constant.data().ty(), representation, text, owner, mappings, types)
        }
        bray_symbols::ConstantValueKind::StaticAddress(_) => {
            let relocation = storage
                .and_then(|storage| storage.relocation(value))
                .expect("a static address must belong to static storage that relocates it");

            let target = if let Some(target) = module.get_global(relocation.symbol().as_str()) {
                target
            } else {
                let target = module.add_global(types.context().i8_type(), None, relocation.symbol().as_str());

                target.set_linkage(inkwell::module::Linkage::External);
                target.set_visibility(inkwell::GlobalVisibility::Hidden);

                if relocation.instance().duration() == bray_symbols::StaticStorageDuration::ExactThread {
                    target.set_thread_local(true);
                }

                target
            };

            Ok(target.as_pointer_value().into())
        }
        bray_symbols::ConstantValueKind::Unit | bray_symbols::ConstantValueKind::NullPointer => Ok(ty.const_zero()),
        bray_symbols::ConstantValueKind::NullableAbsent => {
            let mapping = type_mapping(owner, representation, mappings);

            let CodegenTypeKind::Nullable { absent, .. } = mapping.kind() else {
                return Ok(ty.const_zero());
            };

            let BasicTypeEnum::IntType(scalar) = pattern_scalar_type(types.context(), *absent) else {
                // An absent pointer is null.
                return Ok(ty.const_zero());
            };

            let state = scalar.const_int(absent.value(), false);

            if ty == scalar.into() {
                return Ok(state.into());
            }

            let size = u64::from(scalar.get_bit_width().div_ceil(8));

            physical_aggregate(
                types,
                layout_size(owner, representation, mappings),
                [(absent.offset_bytes(), size, state.into())],
            )
        }
        bray_symbols::ConstantValueKind::NullablePresent(child) => {
            let child = mappings
                .constant(*child)
                .expect("constant realization requires an established mapping or value");

            let child_value =
                physical_constant(module, storage, child.value(), child.representation(), owner, mappings, types)?;

            if let CodegenTypeKind::Nullable { .. } = type_mapping(owner, representation, mappings).kind() {
                return Ok(child_value);
            }

            let fields = aggregate_fields(owner, representation, mappings);

            let payload = fields
                .last()
                .expect("constant realization requires an established mapping or value");

            let total = layout_size(owner, representation, mappings);

            let tag = fields
                .first()
                .expect("constant realization requires an established mapping or value");

            let BasicTypeEnum::IntType(tag_type) = types.map(tag.ty())? else {
                panic!("constant realization violated an established compiler contract");
            };

            physical_aggregate(
                types,
                total,
                [
                    (
                        tag.offset_bytes(),
                        layout_size(owner, tag.ty(), mappings),
                        tag_type.const_int(1, false).into(),
                    ),
                    (payload.offset_bytes(), layout_size(owner, payload.ty(), mappings), child_value),
                ],
            )
        }
        bray_symbols::ConstantValueKind::Tuple(children) => {
            positional_aggregate(module, storage, representation, owner, children, mappings, types)
        }
        bray_symbols::ConstantValueKind::Array(children) => {
            array(module, storage, representation, owner, children, mappings, types)
        }
        bray_symbols::ConstantValueKind::Product(fields) => {
            if fields.is_empty() {
                return Ok(ty.const_zero());
            }

            let layout = aggregate_fields(owner, representation, mappings);
            let total = layout_size(owner, representation, mappings);
            let mut values = Vec::with_capacity(fields.len());

            for field in fields.iter() {
                let field_layout = layout
                    .iter()
                    .find(|layout| layout.reference() == Some(bray_ir::MirFieldReference::Struct(field.0)))
                    .expect("constant realization requires an established mapping or value");

                let child = mappings
                    .constant(field.1)
                    .expect("constant realization requires an established mapping or value");

                let value =
                    physical_constant(module, storage, child.value(), child.representation(), owner, mappings, types)?;

                values.push((
                    field_layout.offset_bytes(),
                    layout_size(owner, field_layout.ty(), mappings),
                    value,
                ));
            }

            physical_aggregate(types, total, values)
        }
        bray_symbols::ConstantValueKind::Union { variant, fields } => {
            union(module, storage, representation, owner, *variant, fields, mappings, types)
        }
        bray_symbols::ConstantValueKind::Error => {
            panic!("constant realization violated an established compiler contract")
        }
    }
}

fn string_constant<'context>(
    module: &Module<'context>,
    semantic_type: bray_symbols::TypeId,
    representation: bray_symbols::TypeId,
    text: &str,
    owner: &bray_codegen::CodegenInstanceKey,
    mappings: &CodegenMappings,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<BasicValueEnum<'context>, CodegenFailure> {
    let bytes = types.context().const_string(text.as_bytes(), false).into();
    let identity = crate::translation::string_constant_name(text);

    let data = crate::translation::publish_string_global(module, mappings.target(), &format!("{identity}.data"), bytes);

    let mapping = type_mapping(owner, representation, mappings);

    match mapping.kind() {
        CodegenTypeKind::Pointer { .. } => {
            let value = string_value(
                semantic_type,
                data.as_pointer_value().into(),
                text.len(),
                owner,
                mappings,
                types,
            )?;

            let global = crate::translation::publish_string_global(
                module,
                mappings.target(),
                &format!("{identity}.value"),
                value,
            );

            Ok(global.as_pointer_value().into())
        }
        CodegenTypeKind::Aggregate(fields)
            if fields.len() == 3 && mapping.behavior() == Some(CodegenTypeBehavior::String) =>
        {
            string_value(
                representation,
                data.as_pointer_value().into(),
                text.len(),
                owner,
                mappings,
                types,
            )
        }
        unexpected => panic!("constant realization violated an established compiler contract: {unexpected:?}"),
    }
}

fn string_value<'context>(
    representation: bray_symbols::TypeId,
    data: BasicValueEnum<'context>,
    length: usize,
    owner: &bray_codegen::CodegenInstanceKey,
    mappings: &CodegenMappings,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<BasicValueEnum<'context>, CodegenFailure> {
    let fields = aggregate_fields(owner, representation, mappings);

    let pointer = fields
        .first()
        .expect("constant realization requires an established mapping or value");

    let length_field = fields
        .get(2)
        .expect("constant realization requires an established mapping or value");

    let BasicTypeEnum::IntType(length_type) = types.map(length_field.ty())? else {
        panic!("constant realization violated an established compiler contract");
    };

    let length =
        crate::conversion::resource_limit(length, bray_diagnostics::DiagnosticCodegenResource::StaticArrayLength)?;

    physical_aggregate(
        types,
        layout_size(owner, representation, mappings),
        [
            (pointer.offset_bytes(), layout_size(owner, pointer.ty(), mappings), data),
            (
                length_field.offset_bytes(),
                layout_size(owner, length_field.ty(), mappings),
                length_type.const_int(length, false).into(),
            ),
        ],
    )
}

fn positional_aggregate<'context>(
    module: &Module<'context>,
    storage: Option<&bray_codegen::CodegenStaticStorageMapping>,
    representation: bray_symbols::TypeId,
    owner: &bray_codegen::CodegenInstanceKey,
    children: &[bray_symbols::ConstantValueId],
    mappings: &CodegenMappings,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<BasicValueEnum<'context>, CodegenFailure> {
    let fields = aggregate_fields(owner, representation, mappings);
    let total = layout_size(owner, representation, mappings);
    let mut values = Vec::with_capacity(children.len());

    for (index, child) in children.iter().enumerate() {
        let field = fields
            .get(index)
            .expect("constant realization requires an established mapping or value");

        let child = mappings
            .constant(*child)
            .expect("constant realization requires an established mapping or value");

        let value = physical_constant(module, storage, child.value(), child.representation(), owner, mappings, types)?;

        values.push((field.offset_bytes(), layout_size(owner, field.ty(), mappings), value));
    }

    physical_aggregate(types, total, values)
}

fn array<'context>(
    module: &Module<'context>,
    storage: Option<&bray_codegen::CodegenStaticStorageMapping>,
    representation: bray_symbols::TypeId,
    owner: &bray_codegen::CodegenInstanceKey,
    children: &[bray_symbols::ConstantValueId],
    mappings: &CodegenMappings,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<BasicValueEnum<'context>, CodegenFailure> {
    let mapping = type_mapping(owner, representation, mappings);

    let CodegenTypeKind::Array { length, .. } = mapping.kind() else {
        panic!("constant realization violated an established compiler contract");
    };

    let total = layout_size(owner, representation, mappings);
    let stride = total.checked_div(*length).unwrap_or(0);
    let mut values = Vec::with_capacity(children.len());

    for (index, child) in children.iter().enumerate() {
        let child = mappings
            .constant(*child)
            .expect("constant realization requires an established mapping or value");

        let value = physical_constant(module, storage, child.value(), child.representation(), owner, mappings, types)?;

        let index: u64 =
            crate::conversion::resource_limit(index, bray_diagnostics::DiagnosticCodegenResource::StaticArrayIndex)?;

        values.push((index.saturating_mul(stride), stride, value));
    }

    physical_aggregate(types, total, values)
}

#[expect(
    clippy::too_many_arguments,
    reason = "union constants join selected payload, owner, storage, type mappings, and LLVM module"
)]
fn union<'context>(
    module: &Module<'context>,
    storage: Option<&bray_codegen::CodegenStaticStorageMapping>,
    representation: bray_symbols::TypeId,
    owner: &bray_codegen::CodegenInstanceKey,
    selected: bray_symbols::UnionVariantSymbolId,
    fields: &[(bray_symbols::UnionPayloadFieldSymbolId, bray_symbols::ConstantValueId)],
    mappings: &CodegenMappings,
    types: &mut LlvmTypeMappings<'context, '_>,
) -> Result<BasicValueEnum<'context>, CodegenFailure> {
    let mapping = type_mapping(owner, representation, mappings);

    let CodegenTypeKind::Union { tag, .. } = mapping.kind() else {
        panic!("constant realization violated an established compiler contract");
    };

    let variant = mapping
        .kind()
        .union_variant(selected)
        .expect("constant realization requires an established mapping or value");

    let mut values = Vec::new();

    if let (Some(tag), Some(value)) = (*tag, variant.tag()) {
        let BasicTypeEnum::IntType(tag_type) = types.map(tag)? else {
            panic!("constant realization violated an established compiler contract");
        };

        values.push((
            0,
            layout_size(owner, tag, mappings),
            crate::translation::integer_constant(tag_type, value).into(),
        ));
    }

    for field in fields {
        let layout = variant
            .payload_field(field.0)
            .expect("constant realization requires an established mapping or value");

        let child = mappings
            .constant(field.1)
            .expect("constant realization requires an established mapping or value");

        let value = physical_constant(module, storage, child.value(), child.representation(), owner, mappings, types)?;

        values.push((layout.offset_bytes(), layout_size(owner, layout.ty(), mappings), value));
    }

    physical_aggregate(types, layout_size(owner, representation, mappings), values)
}

fn real_constant<'context>(
    types: &LlvmTypeMappings<'context, '_>,
    bits: bray_symbols::RealConstantBits,
) -> Result<BasicValueEnum<'context>, CodegenFailure> {
    let width = crate::translation::real_width(bits);

    let integer = types
        .context()
        .custom_width_int_type(std::num::NonZeroU32::new(width).unwrap_or(std::num::NonZeroU32::MIN))
        .map_err(CodegenFailure::backend_library)?;

    Ok(integer
        .const_int_arbitrary_precision(&crate::translation::real_words(bits))
        .into())
}

fn physical_aggregate<'context>(
    types: &LlvmTypeMappings<'context, '_>,
    total: u64,
    values: impl IntoIterator<Item = (u64, u64, BasicValueEnum<'context>)>,
) -> Result<BasicValueEnum<'context>, CodegenFailure> {
    let mut values = values.into_iter().collect::<Vec<_>>();

    values.sort_unstable_by_key(|(offset, _, _)| *offset);

    let mut element_types = Vec::new();
    let mut element_values = Vec::new();
    let mut current = 0_u64;

    for (offset, size, value) in values {
        if offset < current || offset.saturating_add(size) > total {
            panic!("constant realization violated an established compiler contract");
        }

        push_padding(types, offset - current, &mut element_types, &mut element_values)?;

        element_types.push(value.get_type());
        element_values.push(value);
        current = offset.saturating_add(size);
    }

    push_padding(types, total - current, &mut element_types, &mut element_values)?;

    let aggregate = types.context().struct_type(&element_types, true);

    Ok(aggregate.const_named_struct(&element_values).into())
}

fn push_padding<'context>(
    types: &LlvmTypeMappings<'context, '_>,
    size: u64,
    element_types: &mut Vec<BasicTypeEnum<'context>>,
    element_values: &mut Vec<BasicValueEnum<'context>>,
) -> Result<(), CodegenFailure> {
    if size == 0 {
        return Ok(());
    }

    let size = crate::conversion::resource_limit(size, bray_diagnostics::DiagnosticCodegenResource::StaticPaddingSize)?;
    let padding = types.context().i8_type().array_type(size);

    element_types.push(padding.into());
    element_values.push(padding.const_zero().into());

    Ok(())
}

fn aggregate_fields<'mappings>(
    owner: &bray_codegen::CodegenInstanceKey,
    ty: bray_symbols::TypeId,
    mappings: &'mappings CodegenMappings,
) -> &'mappings [bray_codegen::CodegenFieldLayout] {
    let mapping = type_mapping(owner, ty, mappings);

    let CodegenTypeKind::Aggregate(fields) = mapping.kind() else {
        panic!(
            "constant type {ty:?} for {owner:?} must map to an aggregate, got {:?}",
            mapping.kind()
        );
    };

    fields
}

fn layout_size(owner: &bray_codegen::CodegenInstanceKey, ty: bray_symbols::TypeId, mappings: &CodegenMappings) -> u64 {
    type_mapping(owner, ty, mappings)
        .layout()
        .map(|layout| layout.size())
        .expect("constant type must have a layout")
}

fn type_mapping<'mappings>(
    owner: &bray_codegen::CodegenInstanceKey,
    ty: bray_symbols::TypeId,
    mappings: &'mappings CodegenMappings,
) -> &'mappings bray_codegen::CodegenTypeMapping {
    mappings
        .instance_ty(owner, ty)
        .unwrap_or_else(|| panic!("constant realization requires a type mapping for {owner:?} and {ty:?}"))
}
