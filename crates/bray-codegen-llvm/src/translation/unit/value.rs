use super::core::UnitTranslator;
use super::support::{insert_value, integer_constant, llvm, real_width, real_words};
use bray_codegen::{CodegenConstantMapping, CodegenFailure, CodegenTypeBehavior, CodegenTypeKind};
use bray_ir::{MirImmediateValue, MirOperand, MirPlace};
use bray_symbols::{ConstantValueId, ConstantValueKind, RealConstantBits};
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, PointerValue};

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) fn operand(
        &mut self,
        operand: &MirOperand,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        match operand {
            MirOperand::Value(value) => Ok(self
                .values
                .get(value)
                .copied()
                .expect("translated MIR values must be available before use")),
            MirOperand::Immediate { value, ty } => {
                let semantic = *ty;
                let ty = self.types.map(semantic)?;

                let value = match value {
                    MirImmediateValue::Boolean(value) => match ty {
                        BasicTypeEnum::IntType(ty) => {
                            Ok(ty.const_int(u64::from(*value), false).into())
                        }
                        unexpected => panic!(
                            "checked MIR value translation violated an established compiler contract: {unexpected:?}"
                        ),
                    },
                    MirImmediateValue::Unit
                    | MirImmediateValue::NullableAbsent
                    | MirImmediateValue::EmptyPanicReport => Ok(ty.const_zero()),
                }?;

                self.initialize_value(value, semantic, "immediate.value")
            }
            MirOperand::Copy(place) => {
                let value = self.observed_operand(operand)?;

                self.retain_copied_value(value, place.ty())?;

                Ok(value)
            }
            MirOperand::Move(place) => {
                let pointer = self.place(place)?;

                if self.type_mapping(place.ty()).is_some_and(|mapping| {
                    mapping.behavior() == Some(CodegenTypeBehavior::PanicReport)
                }) && !self.moved_reports.contains(place)
                {
                    // Native report slots use an empty value after ownership transfer.
                    self.moved_reports.push(place.clone());
                }

                self.place_value(pointer, place.ty(), "move")
            }
            MirOperand::Constant { value, ty } => self.constant_as(*value, *ty),
            MirOperand::ConstantTerm { term, ty } => {
                let value = self
                    .request
                    .mappings()
                    .constant_term(self.instance.key(), *term)
                    .expect("checked MIR term operand requires a concrete mapping");

                self.constant_as(value, *ty)
            }
        }
    }

    pub(super) fn observed_operand(
        &mut self,
        operand: &MirOperand,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let MirOperand::Copy(place) = operand else {
            return self.operand(operand);
        };

        self.observed_place(place)
    }

    pub(super) fn observed_place(
        &mut self,
        place: &MirPlace,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let pointer = self.place(place)?;

        self.place_value(pointer, place.ty(), "load")
    }

    fn constant_as(
        &mut self,
        value: ConstantValueId,
        representation: bray_symbols::TypeId,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let mapping = self
            .request
            .mappings()
            .constant_with_representation(value, representation)
            .expect("checked MIR value translation requires an established mapping or value");

        let (semantic_type, representation, kind) = owned_constant_parts(mapping);

        self.mapped_constant_as(semantic_type, representation, kind)
    }

    pub(super) fn clear_moved_reports(&mut self) -> Result<(), CodegenFailure> {
        let moved = std::mem::take(&mut self.moved_reports);

        for place in moved {
            let pointer = self.place(&place)?;

            crate::translation::panic::clear_report_slot(
                self.types.context(),
                &self.builder,
                pointer,
            )?;
        }

        Ok(())
    }

    fn retain_copied_value(
        &mut self,
        value: BasicValueEnum<'context>,
        ty: bray_symbols::TypeId,
    ) -> Result<(), CodegenFailure> {
        let mapping = self
            .type_mapping(ty)
            .expect("checked MIR value translation requires an established mapping or value");

        match mapping.behavior() {
            Some(CodegenTypeBehavior::String) => return self.retain_string(value, ty),
            // Native panic headers contain no shared-storage fields to retain.
            Some(CodegenTypeBehavior::PanicReport) => return Ok(()),
            _ => {}
        }

        // Recursive translation changes the insertion block, so retain an owned representation.
        let kind = mapping.kind().clone();

        match kind {
            CodegenTypeKind::Aggregate(fields) => {
                for (index, field) in fields.iter().enumerate() {
                    let field_value = self.aggregate_field_value(value, ty, index)?;

                    self.retain_copied_value(field_value, field.ty())?;
                }
            }
            CodegenTypeKind::Array { element, length } => {
                for index in 0..length {
                    let element_value = self.array_element_value(value, ty, index)?;

                    self.retain_copied_value(element_value, element)?;
                }
            }
            CodegenTypeKind::Union { tag, variants } => {
                if let Some(tag) = tag {
                    self.retain_copied_union(value, ty, tag, &variants)?;
                }
            }
            CodegenTypeKind::Unit
            | CodegenTypeKind::Boolean
            | CodegenTypeKind::SignedInteger(_)
            | CodegenTypeKind::UnsignedInteger(_)
            | CodegenTypeKind::Float(_)
            | CodegenTypeKind::Pointer { .. }
            | CodegenTypeKind::Opaque
            | CodegenTypeKind::UnsizedSlice { .. }
            | CodegenTypeKind::UnsizedTraitView
            | CodegenTypeKind::Callable(_) => {}
        }

        Ok(())
    }

    fn retain_copied_union(
        &mut self,
        value: BasicValueEnum<'context>,
        ty: bray_symbols::TypeId,
        tag: bray_symbols::TypeId,
        variants: &[bray_codegen::CodegenUnionVariantLayout],
    ) -> Result<(), CodegenFailure> {
        let storage = if self.types.is_address_value(ty)? {
            super::support::pointer_value(value).expect("copied union has its storage carrier")
        } else {
            let storage = self.allocate_temporary(value.get_type(), "copy.union")?;

            llvm(self.builder.build_store(storage, value))?;

            storage
        };

        let BasicTypeEnum::IntType(tag_type) = self.types.map(tag)? else {
            panic!("checked MIR value translation violated an established compiler contract");
        };

        let tag =
            llvm(self.builder.build_load(tag_type, storage, "copy.union.tag"))?.into_int_value();

        let done = self
            .types
            .context()
            .append_basic_block(self.function, "copy.union.retained");

        let cases = variants
            .iter()
            .enumerate()
            .map(|(index, variant)| {
                (
                    integer_constant(
                        tag_type,
                        variant
                            .tag()
                            .expect("checked MIR value translation requires an established mapping or value"),
                    ),
                    self.types
                        .context()
                        .append_basic_block(self.function, &format!("copy.union.variant.{index}")),
                )
            })
            .collect::<Vec<_>>();

        llvm(self.builder.build_switch(tag, done, &cases))?;

        for (variant, (_, block)) in variants.iter().zip(&cases) {
            self.builder.position_at_end(*block);

            for field in variant.fields() {
                let field_pointer =
                    self.representation_offset_pointer(storage, field.offset_bytes())?;

                let field_value =
                    self.place_value(field_pointer, field.ty(), "copy.union.field")?;

                self.retain_copied_value(field_value, field.ty())?;
            }

            llvm(self.builder.build_unconditional_branch(done))?;
        }

        self.builder.position_at_end(done);

        Ok(())
    }

    pub(super) fn constant(
        &mut self,
        value: ConstantValueId,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let mapping = self
            .request
            .mappings()
            .constant(value)
            .expect("checked MIR value translation requires an established mapping or value");

        let (semantic_type, representation, kind) = owned_constant_parts(mapping);

        self.mapped_constant_as(semantic_type, representation, kind)
    }

    fn mapped_constant_as(
        &mut self,
        semantic_type: bray_symbols::TypeId,
        representation: bray_symbols::TypeId,
        kind: ConstantValueKind,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let ty = representation;

        match kind {
            ConstantValueKind::Error
            | ConstantValueKind::Borrowed(_)
            | ConstantValueKind::StaticAddress(_) => {
                panic!("checked MIR value translation violated an established compiler contract")
            }
            ConstantValueKind::Boolean(value) => {
                let BasicTypeEnum::IntType(ty) = self.types.map(ty)? else {
                    panic!(
                        "checked MIR value translation violated an established compiler contract"
                    );
                };

                Ok(ty.const_int(u64::from(value), false).into())
            }
            ConstantValueKind::Character(value) => {
                let BasicTypeEnum::IntType(ty) = self.types.map(ty)? else {
                    panic!(
                        "checked MIR value translation violated an established compiler contract"
                    );
                };

                Ok(ty.const_int(u64::from(u32::from(value)), false).into())
            }
            ConstantValueKind::Integer(value) => self.integer_constant(ty, &value),
            ConstantValueKind::Real(bits) => self.real_constant(ty, bits),
            ConstantValueKind::Complex { real, imaginary } => {
                let mut value = self.types.map(ty)?.const_zero();
                let real = self.real_constant_component(real)?;
                let imaginary = self.real_constant_component(imaginary)?;

                value = insert_value(&self.builder, value, real, 0)?;

                let value = insert_value(&self.builder, value, imaginary, 1)?;

                self.initialize_value(value, ty, "constant.complex")
            }
            ConstantValueKind::String(text) => {
                self.string_constant(semantic_type, representation, &text)
            }
            ConstantValueKind::Unit | ConstantValueKind::NullableAbsent => {
                let zero = self.types.map(ty)?.const_zero();

                self.initialize_value(zero, ty, "constant.empty")
            }
            ConstantValueKind::NullablePresent(child) => {
                let child = self.constant(child)?;

                self.construct_nullable_present(ty, child)
            }
            ConstantValueKind::Tuple(children) | ConstantValueKind::Array(children) => {
                self.aggregate_constant(ty, children.iter().copied())
            }
            ConstantValueKind::Product(fields) => {
                let layout = self.aggregate_fields(ty);
                let zero = self.types.map(ty)?.const_zero();
                let mut value = self.initialize_value(zero, ty, "constant.product")?;

                for field in fields.iter() {
                    let field_value = self.constant(field.1)?;

                    let index = layout
                        .iter()
                        .position(|layout| {
                            layout.reference()
                                == Some(bray_ir::MirFieldReference::Struct(field.0))
                        })
                        .expect("constant product field has its checked layout");

                    value = self.insert_aggregate_field(value, &layout, index, field_value)?;
                }

                Ok(value)
            }
            ConstantValueKind::Union { variant, fields } => {
                self.union_constant(ty, variant, &fields)
            }
        }
    }

    pub(super) fn integer_constant(
        &mut self,
        ty: bray_symbols::TypeId,
        value: &bray_symbols::IntegerConstant,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let BasicTypeEnum::IntType(ty) = self.types.map(ty)? else {
            panic!("checked MIR value translation violated an established compiler contract");
        };

        Ok(integer_constant(ty, value).into())
    }

    pub(super) fn real_constant(
        &mut self,
        ty: bray_symbols::TypeId,
        bits: RealConstantBits,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let target = self.types.map(ty)?;

        self.real_bits(target, bits)
    }

    pub(super) fn real_constant_component(
        &mut self,
        bits: RealConstantBits,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let width = real_width(bits);

        let target = match width {
            16 => self.types.context().f16_type().into(),
            32 => self.types.context().f32_type().into(),
            64 => self.types.context().f64_type().into(),
            128 => self.types.context().f128_type().into(),
            unexpected => panic!(
                "checked MIR value translation violated an established compiler contract: {unexpected:?}"
            ),
        };

        self.real_bits(target, bits)
    }

    pub(super) fn real_bits(
        &self,
        target: BasicTypeEnum<'context>,
        bits: RealConstantBits,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let BasicTypeEnum::FloatType(float) = target else {
            panic!("checked MIR value translation violated an established compiler contract");
        };

        let words = real_words(bits);
        let width = float.get_bit_width();

        let integer_type = self
            .types
            .context()
            .custom_width_int_type(
                std::num::NonZeroU32::new(width).unwrap_or(std::num::NonZeroU32::MIN),
            )
            .map_err(CodegenFailure::backend_library)?;

        let integer = integer_type.const_int_arbitrary_precision(&words);

        llvm(self.builder.build_bit_cast(integer, float, "constant.real"))
    }

    pub(super) fn aggregate_constant(
        &mut self,
        ty: bray_symbols::TypeId,
        children: impl IntoIterator<Item = ConstantValueId>,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let fields = self
            .type_mapping(ty)
            .and_then(|mapping| match mapping.kind() {
                // Constant materialization mutates the value cache after this lookup.
                CodegenTypeKind::Aggregate(fields) => Some(fields.clone()),
                CodegenTypeKind::Array { .. } => None,
                _ => None,
            });

        let zero = self.types.map(ty)?.const_zero();
        let mut value = self.initialize_value(zero, ty, "constant.aggregate")?;

        for (index, child) in children.into_iter().enumerate() {
            let child = self.constant(child)?;

            value = match &fields {
                Some(fields) => self.insert_aggregate_field(value, fields, index, child)?,
                None => self.insert_array_element(value, ty, index, child)?,
            };
        }

        Ok(value)
    }

    pub(super) fn construct_nullable_present(
        &mut self,
        ty: bray_symbols::TypeId,
        child: BasicValueEnum<'context>,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let mapped = self.types.map(ty)?;

        if child.get_type() == mapped {
            return Ok(child);
        }

        let fields = self.aggregate_fields(ty);

        let payload = fields
            .len()
            .checked_sub(1)
            .expect("nullable has its payload field");

        if self.types.map(fields[payload].ty())? == mapped {
            return Ok(child);
        }

        let mut value = self.initialize_value(mapped.const_zero(), ty, "nullable.value")?;

        let storage = self.types.is_address_value(ty)?.then(|| {
            super::support::pointer_value(value).expect("nullable value retains its storage")
        });

        if fields.len() > 1 {
            let BasicTypeEnum::IntType(tag_type) = self.types.map(fields[0].ty())? else {
                panic!("nullable tag has its integer representation");
            };

            let tag = tag_type.const_int(1, false).into();

            if let Some(storage) = storage {
                let destination =
                    self.representation_offset_pointer(storage, fields[0].offset_bytes())?;

                self.store_value(destination, tag, fields[0].ty())?;
            } else {
                value = insert_value(
                    &self.builder,
                    value,
                    tag,
                    self.aggregate_value_element(&fields, 0)?,
                )?;
            }
        }

        if let Some(storage) = storage {
            let destination =
                self.representation_offset_pointer(storage, fields[payload].offset_bytes())?;

            self.store_value(destination, child, fields[payload].ty())?;

            Ok(value)
        } else {
            insert_value(
                &self.builder,
                value,
                child,
                self.aggregate_value_element(&fields, payload)?,
            )
        }
    }

    pub(super) fn string_constant(
        &mut self,
        semantic_type: bray_symbols::TypeId,
        representation: bray_symbols::TypeId,
        text: &str,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let bytes = self
            .types
            .context()
            .const_string(text.as_bytes(), false)
            .into();

        let identity = crate::translation::string_constant_name(text);
        let name = format!("{identity}.data");

        let global = crate::translation::publish_string_global(
            self.module,
            self.request.target(),
            &name,
            bytes,
        );

        let mapping = self
            .type_mapping(representation)
            .expect("checked MIR value translation requires an established mapping or value");

        match mapping.kind() {
            CodegenTypeKind::Pointer { .. } => {
                let value = self
                    .string_value_constant(semantic_type, global.as_pointer_value(), text.len())?
                    .into();

                let name = format!("{identity}.value");

                let global = crate::translation::publish_string_global(
                    self.module,
                    self.request.target(),
                    &name,
                    value,
                );

                Ok(global.as_pointer_value().into())
            }
            CodegenTypeKind::Aggregate(fields)
                if fields.len() == 3 && mapping.behavior() == Some(CodegenTypeBehavior::String) =>
            {
                self.string_value_constant(representation, global.as_pointer_value(), text.len())
                    .map(Into::into)
            }
            CodegenTypeKind::Unit
            | CodegenTypeKind::Boolean
            | CodegenTypeKind::SignedInteger(_)
            | CodegenTypeKind::UnsignedInteger(_)
            | CodegenTypeKind::Float(_)
            | CodegenTypeKind::Aggregate(_)
            | CodegenTypeKind::Opaque
            | CodegenTypeKind::Array { .. }
            | CodegenTypeKind::UnsizedSlice { .. }
            | CodegenTypeKind::UnsizedTraitView
            | CodegenTypeKind::Union { .. }
            | CodegenTypeKind::Callable(_) => {
                panic!("checked MIR value translation violated an established compiler contract")
            }
        }
    }

    fn string_value_constant(
        &mut self,
        ty: bray_symbols::TypeId,
        data: PointerValue<'context>,
        length: usize,
    ) -> Result<inkwell::values::StructValue<'context>, CodegenFailure> {
        let mapping = self
            .type_mapping(ty)
            .expect("checked MIR value translation requires an established mapping or value");

        let CodegenTypeKind::Aggregate(fields) = mapping.kind() else {
            panic!("checked MIR value translation violated an established compiler contract");
        };

        if fields.len() != 3 || mapping.behavior() != Some(CodegenTypeBehavior::String) {
            panic!("checked MIR value translation violated an established compiler contract");
        }

        let BasicTypeEnum::StructType(value_type) = self.types.map(ty)? else {
            panic!("checked MIR value translation violated an established compiler contract");
        };

        let mut values = value_type
            .get_field_types()
            .into_iter()
            .map(BasicTypeEnum::const_zero)
            .collect::<Vec<_>>();

        let pointer_index = self.aggregate_value_element(fields, 0)?;
        let length_index = self.aggregate_value_element(fields, 2)?;

        let BasicTypeEnum::IntType(length_type) = self.types.map(fields[2].ty())? else {
            panic!("checked MIR value translation violated an established compiler contract");
        };

        let pointer = values
            .get_mut(pointer_index)
            .expect("checked MIR value translation requires an established mapping or value");

        *pointer = data.into();

        let length_value = values
            .get_mut(length_index)
            .expect("checked MIR value translation requires an established mapping or value");

        *length_value = length_type
            .const_int(
                crate::conversion::resource_limit(length, "constant_array_length")?,
                false,
            )
            .into();

        Ok(value_type.const_named_struct(&values))
    }

    pub(super) fn union_constant(
        &mut self,
        ty: bray_symbols::TypeId,
        variant: bray_symbols::UnionVariantSymbolId,
        fields: &[(bray_symbols::UnionPayloadFieldSymbolId, ConstantValueId)],
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let mapping = self
            .type_mapping(ty)
            .expect("checked MIR value translation requires an established mapping or value");

        let CodegenTypeKind::Union { tag, .. } = mapping.kind() else {
            panic!("checked MIR value translation violated an established compiler contract");
        };

        let variant = mapping
            .kind()
            .union_variant(variant)
            .expect("checked MIR value translation requires an established mapping or value");

        let llvm_type = self.types.map(ty)?;
        let storage = self.allocate_temporary(llvm_type, "constant.union")?;

        // Only the tag and active fields form the initialized union value. Clearing
        // inactive payload storage makes small variants pay for the largest variant.
        self.store_union_tag(storage, *tag, variant.tag())?;

        for field in fields {
            let layout = variant
                .payload_field(field.0)
                .expect("checked MIR value translation requires an established mapping or value");

            let destination = self.representation_offset_pointer(storage, layout.offset_bytes())?;
            let value = self.constant(field.1)?;

            self.store_value(destination, value, layout.ty())?;
        }

        self.place_value(storage, ty, "constant.union.value")
    }

    pub(super) fn representation_offset_pointer(
        &self,
        pointer: PointerValue<'context>,
        offset: u64,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        if offset == 0 {
            return Ok(pointer);
        }

        // These offsets project fields or elements of checked physical storage, never a
        // separate lifetime anchor. Preserve that allocation identity for scalar replacement.
        if let Ok(bytes) = u32::try_from(offset) {
            let byte = self.types.context().i8_type();

            let layout = self
                .types
                .context()
                .struct_type(&[byte.array_type(bytes).into(), byte.into()], true);

            return llvm(
                self.builder
                    .build_struct_gep(layout, pointer, 1, "representation.field"),
            );
        }

        // LLVM's safe array construction API has u32 extents; larger layouts retain
        // the same numerical address without imposing another source layout limit.
        let integer_type = self
            .types
            .context()
            .ptr_sized_int_type(self.types.target_data(), None);

        let address = llvm(
            self.builder
                .build_ptr_to_int(pointer, integer_type, "address"),
        )?;

        let address = llvm(self.builder.build_int_add(
            address,
            integer_type.const_int(offset, false),
            "address.offset",
        ))?;

        llvm(
            self.builder
                .build_int_to_ptr(address, pointer.get_type(), "address.pointer"),
        )
    }

    pub(super) fn operand_type(&self, operand: &MirOperand) -> bray_symbols::TypeId {
        match operand {
            MirOperand::Value(value) => self
                .unit
                .value(*value)
                .map(bray_ir::MirValue::ty)
                .expect("checked MIR operands must reference a value in their unit"),
            MirOperand::Constant { ty, .. }
            | MirOperand::ConstantTerm { ty, .. }
            | MirOperand::Immediate { ty, .. } => *ty,
            MirOperand::Copy(place) | MirOperand::Move(place) => place.ty(),
        }
    }
}

fn owned_constant_parts(
    mapping: &CodegenConstantMapping,
) -> (
    bray_symbols::TypeId,
    bray_symbols::TypeId,
    ConstantValueKind,
) {
    // Recursive materialization mutably borrows the translator, so release its request mapping
    // borrow by taking one owned payload at this narrow code generation boundary.
    (
        mapping.semantic_type(),
        mapping.representation(),
        mapping.data().kind().clone(),
    )
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU16, NonZeroU32, NonZeroU64};

    use bray_codegen::test_support::{
        codegen_request_for_unit, codegen_request_for_unit_with_debug_information, codegen_target,
    };
    use bray_codegen::{
        CodeGenerator, CodegenCallableSignature, CodegenConstantMapping, CodegenDebugLocation,
        CodegenFieldLayout, CodegenLinkage, CodegenMappings, CodegenResultMapping, CodegenSourceFile,
        CodegenSymbolKey, CodegenSymbolMapping, CodegenTarget, CodegenTypeBehavior, CodegenTypeKind,
        CodegenTypeMapping, CodegenUnionVariantLayout, CodegenUnit, DebugInformationMode,
        TargetAddressSpaceKind,
    };
    use bray_ir::{
        MirBlockKind, MirImmediateValue, MirNullableQuery, MirNullableQueryKind, MirOperand,
        MirOperationKind, MirPlace, MirSourceAnchor, MirStorageKind, MirStoreKind, MirTargetContract,
        MirTerminatorKind, MirUnitBuilder, MirUnitKind, reconstruct_reachable,
    };
    use bray_runtime_interface::{BinarySymbolName, RuntimeAbiVersion};
    use bray_symbols::testing::intern_type;
    use bray_symbols::{
        CallableAbi, ConstantValueData, ConstantValueKind, IntegerConstant, SemanticValueStore,
        SymbolId, TypeData, TypeId, UnionVariantSymbolId,
    };
    use bray_target::{NativeTarget, TargetLayoutContract, TargetValueLayout};
    use inkwell::context::Context;

    use super::super::super::super::backend::LlvmCodeGenerator;
    use crate::translation::string_constant_name;

    #[derive(Clone, Copy)]
    struct CompositeTypes {
        byte: TypeId,
        pointer: TypeId,
        usize: TypeId,
        boolean: TypeId,
        tag: TypeId,
        string: TypeId,
        string_borrow: TypeId,
        nullable: TypeId,
        nullable_borrow: TypeId,
        tuple: TypeId,
        union: TypeId,
    }

    #[test]
    fn copied_composites_recursively_retain_only_active_string_payloads() {
        let backend = LlvmCodeGenerator::try_new()
            .unwrap_or_else(|error| panic!("LLVM backend must initialize: {error:?}"));

        let fixture = copied_composite_fixture(&backend, false);
        let context = Context::create();

        let (_, module) = backend
            .prepare_module(fixture.request(), &context)
            .unwrap_or_else(|error| panic!("composite copy must generate: {error:?}"))
            .unwrap_or_else(|| panic!("composite copy generation must not be cancelled"));

        let ir = module.print_to_string().to_string();

        assert_eq!(ir.matches("atomicrmw add").count(), 4, "{ir}");
        assert!(ir.contains("switch i8 %copy.union.tag"), "{ir}");
        assert!(ir.contains("copy.union.variant.0"), "{ir}");
        assert!(ir.contains("copy.union.variant.1"), "{ir}");
        assert!(module.verify().is_ok(), "{ir}");
    }

    #[test]
    fn structural_pattern_tests_do_not_retain_observed_payloads() {
        let backend =
            LlvmCodeGenerator::try_new().expect("fixture llvm code generator must be valid");

        let fixture = copied_composite_fixture(&backend, true);
        let context = Context::create();

        let (_, module) = backend
            .prepare_module(fixture.request(), &context)
            .expect("fixture `prepare_module` call must succeed")
            .expect("successful fixture query must contain its expected result");

        let ir = module.print_to_string().to_string();

        assert_eq!(ir.matches("atomicrmw add").count(), 4, "{ir}");
        assert!(ir.contains("pattern.union.active"), "{ir}");
        assert!(module.verify().is_ok(), "{ir}");
    }

    #[test]
    fn borrowed_nullable_queries_load_only_the_state_field() {
        let backend = LlvmCodeGenerator::try_new()
            .unwrap_or_else(|error| panic!("LLVM backend must initialize: {error:?}"));

        let fixture = borrowed_nullable_query_fixture(&backend);
        let context = Context::create();

        let (_, module) = backend
            .prepare_module(fixture.request(), &context)
            .unwrap_or_else(|error| panic!("nullable query must generate: {error:?}"))
            .unwrap_or_else(|| panic!("nullable query generation must not be cancelled"));

        let ir = module.print_to_string().to_string();

        assert!(ir.contains("nullable.state.address"), "{ir}");
        assert!(ir.contains("load i1, ptr %nullable.state.address"), "{ir}");
        assert!(!ir.contains("nullable.query.value"), "{ir}");
        assert!(module.verify().is_ok(), "{ir}");
    }

    #[test]
    fn same_immutable_text_content_has_one_identity_across_modules() {
        let backend = LlvmCodeGenerator::try_new()
            .unwrap_or_else(|error| panic!("LLVM backend must initialize: {error:?}"));

        let first = immutable_text_literal_ir(&backend, "canonical text", false);
        let second = immutable_text_literal_ir(&backend, "canonical text", false);
        let name = string_constant_name("canonical text");

        assert_eq!(first.matches(&name).count(), 4, "{first}");
        assert_eq!(second.matches(&name).count(), 4, "{second}");

        assert!(
            first.contains("linkonce_odr unnamed_addr constant [14 x i8] c\"canonical text\""),
            "{first}"
        );

        assert!(first.contains("comdat any"), "{first}");

        assert!(!first.contains("atomicrmw"), "{first}");
        assert!(!first.contains("bray_runtime_memory_allocate"), "{first}");
    }

    #[test]
    fn different_immutable_text_content_stays_distinct_across_modules() {
        let backend = LlvmCodeGenerator::try_new()
            .unwrap_or_else(|error| panic!("LLVM backend must initialize: {error:?}"));

        let first = immutable_text_literal_ir(&backend, "canonical text", false);
        let second = immutable_text_literal_ir(&backend, "different text", false);
        let first_name = string_constant_name("canonical text");
        let second_name = string_constant_name("different text");

        assert_ne!(first_name, second_name);
        assert!(first.contains(&first_name), "{first}");
        assert!(!first.contains(&second_name), "{first}");
        assert!(second.contains(&second_name), "{second}");
        assert!(!second.contains(&first_name), "{second}");
    }

    #[test]
    fn borrowed_immutable_text_points_to_a_static_read_only_value() {
        let backend = LlvmCodeGenerator::try_new()
            .unwrap_or_else(|error| panic!("LLVM backend must initialize: {error:?}"));

        let ir = immutable_text_literal_ir(&backend, "borrowed text", true);
        let name = string_constant_name("borrowed text");

        assert!(
            ir.contains(&format!(
                "@{name}.data = linkonce_odr unnamed_addr constant"
            )),
            "{ir}"
        );

        assert!(
            ir.contains(&format!(
                "@{name}.value = linkonce_odr unnamed_addr constant %bray.type."
            )),
            "{ir}"
        );

        assert!(ir.contains("ptr null, i64 13"), "{ir}");
        assert!(ir.contains(&format!("store ptr @{name}.value")), "{ir}");
    }

    #[test]
    fn immutable_text_comdat_selection_matches_the_object_format() {
        let backend = LlvmCodeGenerator::try_new()
            .unwrap_or_else(|error| panic!("LLVM backend must initialize: {error:?}"));

        let elf = immutable_text_literal_ir_for_target(
            &backend,
            "format-specific text",
            true,
            NativeTarget::X86_64LinuxGnu,
        );

        let coff = immutable_text_literal_ir_for_target(
            &backend,
            "format-specific text",
            true,
            NativeTarget::X86_64WindowsMsvc,
        );

        let mach_o = immutable_text_literal_ir_for_target(
            &backend,
            "format-specific text",
            true,
            NativeTarget::X86_64MacOs,
        );

        assert!(elf.contains("comdat any"), "{elf}");
        assert!(coff.contains("comdat exactmatch"), "{coff}");
        assert!(!mach_o.contains("comdat"), "{mach_o}");
    }

    fn immutable_text_literal_ir(
        backend: &LlvmCodeGenerator,
        text: &'static str,
        borrowed: bool,
    ) -> String {
        immutable_text_literal_ir_with_target(backend, text, borrowed, codegen_target())
    }

    fn immutable_text_literal_ir_for_target(
        backend: &LlvmCodeGenerator,
        text: &'static str,
        borrowed: bool,
        target: NativeTarget,
    ) -> String {
        immutable_text_literal_ir_with_target(
            backend,
            text,
            borrowed,
            CodegenTarget::for_native(target),
        )
    }

    fn immutable_text_literal_ir_with_target(
        backend: &LlvmCodeGenerator,
        text: &'static str,
        borrowed: bool,
        target: CodegenTarget,
    ) -> String {
        let fixture = immutable_text_literal_fixture(backend, text, borrowed, target);
        let context = Context::create();

        let (_, module) = backend
            .prepare_module(fixture.request(), &context)
            .unwrap_or_else(|error| panic!("text literal must generate: {error:?}"))
            .unwrap_or_else(|| panic!("text literal generation must not be cancelled"));

        let ir = module.print_to_string().to_string();

        assert!(ir.contains("!dbg"), "{ir}");
        assert!(ir.contains("composite-copy.bray"), "{ir}");
        assert!(module.verify().is_ok(), "{ir}");

        ir
    }

    fn immutable_text_literal_fixture(
        backend: &LlvmCodeGenerator,
        text: &'static str,
        borrowed: bool,
        target: CodegenTarget,
    ) -> bray_codegen::test_support::CodegenRequestFixture {
        let store = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("semantic store must initialize: {error:?}"));

        let types = composite_types_in(&store);
        let data = ConstantValueData::new(types.string, ConstantValueKind::string(text));

        let literal = store
            .intern_constant_value(data.clone())
            .unwrap_or_else(|error| panic!("text literal must intern: {error:?}"));

        let bound = bray_testing::test_bound_unit(396);
        let source = MirSourceAnchor::from(bound.key().source());

        let mut builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            MirTargetContract::new(target.profile().clone(), RuntimeAbiVersion::new(1, 0)),
        );

        let entry = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .unwrap_or_else(|error| panic!("literal test block must build: {error:?}"));

        let representations = if borrowed {
            [types.string, types.string_borrow]
        } else {
            [types.string, types.string]
        };

        for literal_type in representations {
            let storage = builder
                .push_storage(source.clone(), MirStorageKind::Local, literal_type)
                .unwrap_or_else(|error| panic!("literal storage must build: {error:?}"));

            builder
                .push_operation(
                    entry,
                    source.clone(),
                    MirOperationKind::Store {
                        kind: MirStoreKind::Initialize,
                        destination: MirPlace::new(storage, [], literal_type),
                        value: MirOperand::Constant {
                            value: literal,
                            ty: literal_type,
                        },
                    },
                    None,
                )
                .unwrap_or_else(|error| panic!("literal store must build: {error:?}"));
        }

        builder.set_terminator(
            entry,
            source.clone(),
            MirTerminatorKind::Return {
                value: None,
                report: None,
            },
        );

        let (mir, _) = reconstruct_reachable(
            bray_mir_construction::MirConstructionCapability::obtain(),
            &builder.finish(entry),
        )
            .unwrap_or_else(|error| panic!("literal test MIR must reconstruct: {error:?}"));

        let unit = CodegenUnit::try_new(
            bray_codegen::CodegenPartitionPolicy::NATIVE_BALANCED,
            bray_codegen::test_support::codegen_partition_compatibility(),
            [mir],
            bray_testing::test_mir_content_identity,
        )
        .unwrap_or_else(|error| panic!("literal test codegen unit must validate: {error:?}"));

        let constant_mappings = if borrowed {
            vec![
                CodegenConstantMapping::new(literal, data.clone()),
                CodegenConstantMapping::with_representation(literal, data, types.string_borrow),
            ]
        } else {
            vec![CodegenConstantMapping::new(literal, data)]
        };

        let mappings = composite_mappings(&unit, &target, types, source, constant_mappings);

        codegen_request_for_unit_with_debug_information(
            unit,
            target,
            mappings,
            backend.identity().clone(),
            DebugInformationMode::LineTables,
        )
    }

    fn copied_composite_fixture(
        backend: &LlvmCodeGenerator,
        test_patterns: bool,
    ) -> bray_codegen::test_support::CodegenRequestFixture {
        let target = codegen_target();
        let types = composite_types();
        let bound = bray_testing::test_bound_unit(292);
        let source = MirSourceAnchor::from(bound.key().source());

        let mut builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            MirTargetContract::new(target.profile().clone(), RuntimeAbiVersion::new(1, 0)),
        );

        let entry = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .unwrap_or_else(|error| panic!("copy test block must build: {error:?}"));

        let mut current = entry;

        for ty in [types.nullable, types.tuple, types.union] {
            let source_storage = builder
                .push_storage(source.clone(), MirStorageKind::Local, ty)
                .unwrap_or_else(|error| panic!("copy source storage must build: {error:?}"));

            let destination_storage = builder
                .push_storage(source.clone(), MirStorageKind::Local, ty)
                .unwrap_or_else(|error| panic!("copy destination storage must build: {error:?}"));

            builder
                .push_operation(
                    current,
                    source.clone(),
                    MirOperationKind::Store {
                        kind: MirStoreKind::Initialize,
                        destination: MirPlace::new(source_storage, [], ty),
                        value: MirOperand::Immediate {
                            value: MirImmediateValue::NullableAbsent,
                            ty,
                        },
                    },
                    None,
                )
                .unwrap_or_else(|error| panic!("copy source must initialize: {error:?}"));

            builder
                .push_operation(
                    current,
                    source.clone(),
                    MirOperationKind::Store {
                        kind: MirStoreKind::Initialize,
                        destination: MirPlace::new(destination_storage, [], ty),
                        value: MirOperand::Copy(MirPlace::new(source_storage, [], ty)),
                    },
                    None,
                )
                .unwrap_or_else(|error| panic!("composite copy must build: {error:?}"));

            if test_patterns && ty != types.tuple {
                let next = builder
                    .push_block(source.clone(), MirBlockKind::Ordinary)
                    .expect("fixture block must fit its identity space");

                let predicate = if ty == types.nullable {
                    bray_ir::MirPatternPredicate::NullablePresent
                } else {
                    bray_ir::MirPatternPredicate::ActiveUnionVariant(
                        UnionVariantSymbolId::from_symbol_id(SymbolId::new(1)),
                    )
                };

                builder.set_terminator(
                    current,
                    source.clone(),
                    MirTerminatorKind::PatternBranch {
                        subject: MirOperand::Copy(MirPlace::new(source_storage, [], ty)),
                        predicate,
                        matched: bray_ir::MirEdge::new(next, []),
                        unmatched: bray_ir::MirEdge::new(next, []),
                    },
                );

                current = next;
            }
        }

        builder.set_terminator(
            current,
            source.clone(),
            MirTerminatorKind::Return {
                value: None,
                report: None,
            },
        );

        let mir = builder.finish(entry);

        let unit = CodegenUnit::try_new(
            bray_codegen::CodegenPartitionPolicy::NATIVE_BALANCED,
            bray_codegen::test_support::codegen_partition_compatibility(),
            [mir],
            bray_testing::test_mir_content_identity,
        )
        .unwrap_or_else(|error| panic!("copy test codegen unit must validate: {error:?}"));

        let mappings = composite_mappings(&unit, &target, types, source, Vec::new());

        codegen_request_for_unit(unit, target, mappings, backend.identity().clone())
    }

    fn borrowed_nullable_query_fixture(
        backend: &LlvmCodeGenerator,
    ) -> bray_codegen::test_support::CodegenRequestFixture {
        let target = codegen_target();
        let types = composite_types();
        let bound = bray_testing::test_bound_unit(293);
        let source = MirSourceAnchor::from(bound.key().source());

        let mut builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            MirTargetContract::new(target.profile().clone(), RuntimeAbiVersion::new(1, 0)),
        );

        let entry = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .unwrap_or_else(|error| panic!("nullable query block must build: {error:?}"));

        let storage = builder
            .push_storage(source.clone(), MirStorageKind::Local, types.nullable)
            .unwrap_or_else(|error| panic!("nullable query storage must build: {error:?}"));

        let place = MirPlace::new(storage, [], types.nullable);

        builder
            .push_operation(
                entry,
                source.clone(),
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: place.clone(),
                    value: MirOperand::Immediate {
                        value: MirImmediateValue::NullableAbsent,
                        ty: types.nullable,
                    },
                },
                None,
            )
            .unwrap_or_else(|error| panic!("nullable query storage must initialize: {error:?}"));

        let borrowed = builder
            .push_operation(
                entry,
                source.clone(),
                MirOperationKind::Borrow {
                    kind: bray_symbols::BorrowKind::Shared,
                    place,
                },
                Some(types.nullable_borrow),
            )
            .unwrap_or_else(|error| panic!("nullable query borrow must build: {error:?}"))
            .result()
            .unwrap_or_else(|| panic!("nullable query borrow must produce a value"));

        builder
            .push_operation(
                entry,
                source.clone(),
                MirOperationKind::NullableQuery(MirNullableQuery::new(
                    MirNullableQueryKind::IsAbsent,
                    MirOperand::Value(borrowed),
                    types.nullable_borrow,
                    types.nullable,
                    types.boolean,
                )),
                Some(types.boolean),
            )
            .unwrap_or_else(|error| panic!("nullable query must build: {error:?}"));

        builder.set_terminator(
            entry,
            source.clone(),
            MirTerminatorKind::Return {
                value: None,
                report: None,
            },
        );

        let mir = builder.finish(entry);

        let unit = CodegenUnit::try_new(
            bray_codegen::CodegenPartitionPolicy::NATIVE_BALANCED,
            bray_codegen::test_support::codegen_partition_compatibility(),
            [mir],
            bray_testing::test_mir_content_identity,
        )
        .unwrap_or_else(|error| panic!("nullable query codegen unit must validate: {error:?}"));

        let mappings = composite_mappings(&unit, &target, types, source, Vec::new());

        codegen_request_for_unit(unit, target, mappings, backend.identity().clone())
    }

    fn composite_types() -> CompositeTypes {
        let store = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("semantic store must initialize: {error:?}"));

        composite_types_in(&store)
    }

    fn composite_types_in(store: &SemanticValueStore) -> CompositeTypes {
        let byte = intern_type(store, TypeData::Error);
        let pointer = intern_type(store, TypeData::tuple([byte]));
        let usize = intern_type(store, TypeData::tuple([pointer]));
        let boolean = intern_type(store, TypeData::tuple([usize]));
        let tag = intern_type(store, TypeData::tuple([boolean]));
        let string = intern_type(store, TypeData::tuple([tag]));

        let string_borrow = intern_type(
            store,
            TypeData::Borrow {
                kind: bray_symbols::BorrowKind::Shared,
                target: string,
            },
        );

        let nullable = intern_type(store, TypeData::Nullable(string));

        let nullable_borrow = intern_type(
            store,
            TypeData::Borrow {
                kind: bray_symbols::BorrowKind::Shared,
                target: nullable,
            },
        );

        let tuple = intern_type(store, TypeData::tuple([string, string]));
        let union = intern_type(store, TypeData::tuple([nullable, tuple]));

        CompositeTypes {
            byte,
            pointer,
            usize,
            boolean,
            tag,
            string,
            string_borrow,
            nullable,
            nullable_borrow,
            tuple,
            union,
        }
    }

    fn composite_mappings(
        unit: &CodegenUnit,
        target: &CodegenTarget,
        types: CompositeTypes,
        source: MirSourceAnchor,
        constants: Vec<CodegenConstantMapping>,
    ) -> CodegenMappings {
        let align1 = NonZeroU64::MIN;
        let align8 = NonZeroU64::new(8).unwrap_or(NonZeroU64::MIN);
        let width8 = NonZeroU16::new(8).unwrap_or(NonZeroU16::MIN);
        let width64 = NonZeroU16::new(64).unwrap_or(NonZeroU16::MIN);

        let layout = |size, alignment| {
            TargetValueLayout::new(size, alignment, TargetLayoutContract::Default)
        };

        let present = UnionVariantSymbolId::from_symbol_id(SymbolId::new(1));
        let absent = UnionVariantSymbolId::from_symbol_id(SymbolId::new(2));

        let type_mappings = [
            CodegenTypeMapping::new(
                types.byte,
                layout(1, align1),
                CodegenTypeKind::UnsignedInteger(width8),
            ),
            CodegenTypeMapping::new(
                types.pointer,
                layout(8, align8),
                CodegenTypeKind::Pointer {
                    target: types.byte,
                    address_space: TargetAddressSpaceKind::Default,
                },
            ),
            CodegenTypeMapping::new(
                types.usize,
                layout(8, align8),
                CodegenTypeKind::UnsignedInteger(width64),
            ),
            CodegenTypeMapping::new(types.boolean, layout(1, align1), CodegenTypeKind::Boolean),
            CodegenTypeMapping::new(
                types.tag,
                layout(1, align1),
                CodegenTypeKind::UnsignedInteger(width8),
            ),
            CodegenTypeMapping::new(
                types.string,
                layout(24, align8),
                CodegenTypeKind::aggregate([
                    CodegenFieldLayout::new(None, types.pointer, 0),
                    CodegenFieldLayout::new(None, types.pointer, 8),
                    CodegenFieldLayout::new(None, types.usize, 16),
                ]),
            )
            .with_behavior(Some(CodegenTypeBehavior::String)),
            CodegenTypeMapping::new(
                types.string_borrow,
                layout(8, align8),
                CodegenTypeKind::Pointer {
                    target: types.string,
                    address_space: TargetAddressSpaceKind::Default,
                },
            ),
            CodegenTypeMapping::new(
                types.nullable,
                layout(32, align8),
                CodegenTypeKind::aggregate([
                    CodegenFieldLayout::new(None, types.boolean, 0),
                    CodegenFieldLayout::new(None, types.string, 8),
                ]),
            ),
            CodegenTypeMapping::new(
                types.nullable_borrow,
                layout(8, align8),
                CodegenTypeKind::Pointer {
                    target: types.nullable,
                    address_space: TargetAddressSpaceKind::Default,
                },
            ),
            CodegenTypeMapping::new(
                types.tuple,
                layout(48, align8),
                CodegenTypeKind::aggregate([
                    CodegenFieldLayout::new(None, types.string, 0),
                    CodegenFieldLayout::new(None, types.string, 24),
                ]),
            ),
            CodegenTypeMapping::new(
                types.union,
                layout(32, align8),
                CodegenTypeKind::union(
                    types.tag,
                    [
                        CodegenUnionVariantLayout::new(
                            present,
                            IntegerConstant::from_u64(0),
                            [CodegenFieldLayout::new(None, types.string, 8)],
                        ),
                        CodegenUnionVariantLayout::new(absent, IntegerConstant::from_u64(1), []),
                    ],
                ),
            ),
        ];

        let instance = unit
            .instances()
            .first()
            .unwrap_or_else(|| panic!("copy test unit must contain one instance"));

        let name = BinarySymbolName::try_new("bray_composite_copy_test")
            .unwrap_or_else(|| panic!("copy test symbol must be valid"));

        let symbol = CodegenSymbolMapping::new(
            CodegenSymbolKey::Instance(instance.key().clone()),
            name,
            CodegenLinkage::Internal,
            CodegenCallableSignature::new([], CodegenResultMapping::Void, CallableAbi::Bray, false),
        );

        let file = CodegenSourceFile::try_new("composite-copy.bray")
            .unwrap_or_else(|| panic!("copy test source file must be valid"));

        let debug = CodegenDebugLocation::new(source, file, NonZeroU32::MIN, NonZeroU32::MIN);

        CodegenMappings::new(
            unit,
            target,
            type_mappings,
            [],
            [symbol],
            constants,
            [],
            [],
            [],
            [],
            [],
            [],
            [debug],
        )
    }
}
