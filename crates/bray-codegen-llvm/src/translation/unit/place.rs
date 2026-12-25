use super::core::UnitTranslator;
use super::packed::PlacePointer;
use super::support::{insert_value, int_value, llvm, pointer_value};
use bray_codegen::{CodegenFailure, CodegenFieldLayout, CodegenTypeKind};
use bray_ir::{MirBlockId, MirOperand, MirOperation, MirPlace, MirProjectionKind, MirStorageId, MirValueId};
use inkwell::basic_block::BasicBlock;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, PointerValue};

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) fn place(&mut self, place: &MirPlace) -> Result<PointerValue<'context>, CodegenFailure> {
        Ok(self.located_place(place)?.pointer)
    }

    pub(super) fn located_place(&mut self, place: &MirPlace) -> Result<PlacePointer<'context>, CodegenFailure> {
        let mut located = PlacePointer::aligned(self.storage(place.storage())?);

        let mut source_type = self
            .unit
            .storage(place.storage())
            .map(bray_ir::MirStorage::ty)
            .expect("checked MIR place translation requires an established mapping or value");

        for (index, projection) in place.projections().iter().enumerate() {
            assert_eq!(
                projection.source_type(),
                source_type,
                "checked MIR projection must start at its storage type: unit={:?}, place={place:?}",
                self.unit.key(),
            );

            located = self.project_place(located, source_type, projection)?;

            if index == 0 && self.packed_pointers.contains(&place.storage()) {
                located.packed = true;
            }

            source_type = projection.result_type();
        }

        assert_eq!(
            source_type,
            place.ty(),
            "checked MIR projections must reach the selected place type: unit={:?}, place={place:?}",
            self.unit.key(),
        );

        Ok(located)
    }

    fn project_place(
        &mut self,
        source: PlacePointer<'context>,
        source_type: bray_symbols::TypeId,
        projection: &bray_ir::MirProjection,
    ) -> Result<PlacePointer<'context>, CodegenFailure> {
        // Projection can translate index operands after releasing the immutable mapping borrow.
        let kind = self
            .type_mapping(source_type)
            .map(|mapping| mapping.kind().clone())
            .expect("checked MIR place translation requires an established mapping or value");

        let pointer = source.pointer;

        // Keep this exhaustive so every place projection requires an explicit translation.
        let projected = match projection.kind() {
            MirProjectionKind::Dereference
                if self.type_mapping(projection.result_type()).is_some_and(|mapping| {
                    matches!(
                        mapping.kind(),
                        CodegenTypeKind::UnsizedSlice { .. } | CodegenTypeKind::UnsizedTraitView
                    )
                }) =>
            {
                pointer
            }
            MirProjectionKind::Dereference => {
                let ty = self.types.map(source_type)?;

                let target = pointer_value(self.load(source, ty, "dereference")?)
                    .expect("dereferencing a represented pointer must produce a pointer value");

                return Ok(PlacePointer::aligned(target));
            }
            MirProjectionKind::Field(_)
            | MirProjectionKind::TupleField(_)
            | MirProjectionKind::ElementFromStart(_)
            | MirProjectionKind::ElementFromEnd(_)
                if let CodegenTypeKind::Aggregate(fields) = &kind =>
            {
                return self.part_place(source, projected_field(fields, projection.kind()));
            }
            MirProjectionKind::ElementFromStart(index) => {
                self.sequence_element_pointer(pointer, source_type, &kind, *index, false)?
            }
            MirProjectionKind::ElementFromEnd(index) => {
                self.sequence_element_pointer(pointer, source_type, &kind, *index, true)?
            }
            MirProjectionKind::Index(index) => {
                let index = self.operand(index)?;

                self.index_pointer(pointer, source_type, &kind, index)?
            }
            MirProjectionKind::Slice { start, end } => self.slice_pointer(
                pointer,
                source_type,
                projection.result_type(),
                &kind,
                start.as_ref(),
                end.as_ref(),
            )?,
            MirProjectionKind::Variant(variant) => self.union_variant_pointer(pointer, &kind, *variant)?,
            MirProjectionKind::ActiveUnionPayloadField { variant, field } => {
                let field = kind
                    .union_variant(*variant)
                    .and_then(|layout| layout.payload_field(*field))
                    .expect("checked MIR place translation requires an established mapping or value");

                return self.part_place(source, field);
            }
            MirProjectionKind::ActiveUnionPayloadElement { variant, ordinal } => {
                let field = kind
                    .union_variant(*variant)
                    .and_then(|layout| layout.payload_element(*ordinal))
                    .expect("checked MIR place translation requires an established mapping or value");

                return self.part_place(source, field);
            }
            MirProjectionKind::NullableValue => return self.nullable_value_place(source, source_type, &kind),
            MirProjectionKind::OwnedStorage => pointer,
            MirProjectionKind::OwnedTarget => {
                panic!("owned target {projection:?} is named only by an addressed place, never by a translated place")
            }
            MirProjectionKind::Field(_) | MirProjectionKind::TupleField(_) => {
                panic!(
                    "field projection {projection:?} requires aggregate representation, got {kind:?} for {source_type:?}"
                )
            }
        };

        Ok(source.part(projected))
    }

    fn part_place(
        &self,
        source: PlacePointer<'context>,
        field: &CodegenFieldLayout,
    ) -> Result<PlacePointer<'context>, CodegenFailure> {
        let part = self.field_place(source.pointer, field)?;

        Ok(PlacePointer { packed: source.packed || part.packed, ..part })
    }

    fn sequence_element_pointer(
        &mut self,
        pointer: PointerValue<'context>,
        source_type: bray_symbols::TypeId,
        kind: &CodegenTypeKind,
        ordinal: u32,
        from_end: bool,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let integer = self.types.context().ptr_sized_int_type(self.types.target_data(), None);

        let ordinal = u64::from(ordinal);

        let (pointer, element, index) = match kind {
            CodegenTypeKind::Array { element, length } => {
                // A check that always fails comes before the access if the program selects an element that isn't there.
                let index = if from_end {
                    length
                        .checked_sub(ordinal + 1)
                        .unwrap_or_else(|| panic!("a pattern selects element {ordinal} of {length} from the end"))
                } else {
                    ordinal
                };

                (pointer, *element, integer.const_int(index, false))
            }
            CodegenTypeKind::UnsizedSlice { element } => {
                let (data, length) = self.unsized_slice_parts(pointer, source_type)?;

                let index = if from_end {
                    llvm(self.builder.build_int_sub(
                        length,
                        integer.const_int(ordinal + 1, false),
                        "slice.suffix.index",
                    ))?
                } else {
                    integer.const_int(ordinal, false)
                };

                (data, *element, index)
            }
            unexpected => {
                panic!("checked sequence projection requires an array or slice, got {unexpected:?}")
            }
        };

        self.dynamic_offset_pointer(pointer, index, self.mapped_type_size(element))
    }

    pub(super) fn index_pointer(
        &mut self,
        pointer: PointerValue<'context>,
        source_type: bray_symbols::TypeId,
        kind: &CodegenTypeKind,
        index: BasicValueEnum<'context>,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let index = int_value(index).expect("checked MIR place translation requires an established mapping or value");

        match kind {
            CodegenTypeKind::Array { element, .. } => {
                let stride = self.mapped_type_size(*element);

                self.dynamic_offset_pointer(pointer, index, stride)
            }
            CodegenTypeKind::UnsizedSlice { element } => {
                let (data, _) = self.unsized_slice_parts(pointer, source_type)?;

                let stride = self.mapped_type_size(*element);

                self.dynamic_offset_pointer(data, index, stride)
            }
            CodegenTypeKind::Aggregate(fields) => {
                let (data, _) = self.slice_parts(pointer, source_type, fields)?;

                let element = self
                    .type_mapping(fields[0].ty())
                    .and_then(|mapping| match mapping.kind() {
                        CodegenTypeKind::Pointer { target, .. } => Some(*target),
                        _ => None,
                    })
                    .expect("checked MIR place translation requires an established mapping or value");

                let stride = self.mapped_type_size(element);

                self.dynamic_offset_pointer(data, index, stride)
            }
            unexpected => {
                panic!("checked MIR place translation violated an established compiler contract: {unexpected:?}")
            }
        }
    }

    pub(super) fn slice_pointer(
        &mut self,
        pointer: PointerValue<'context>,
        source_type: bray_symbols::TypeId,
        result_type: bray_symbols::TypeId,
        source_kind: &CodegenTypeKind,
        start: Option<&MirOperand>,
        end: Option<&MirOperand>,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let integer_type = self.types.context().ptr_sized_int_type(self.types.target_data(), None);

        let zero = integer_type.const_zero();

        let start = match start {
            Some(start) => {
                let start = self.operand(start)?;

                self.pointer_sized_integer(start)?
            }
            None => zero,
        };

        let (data, source_length, element) = match source_kind {
            CodegenTypeKind::Array { element, length } => (pointer, integer_type.const_int(*length, false), *element),
            CodegenTypeKind::Aggregate(fields) => {
                let (data, length) = self.slice_parts(pointer, source_type, fields)?;

                let element = self
                    .type_mapping(fields[0].ty())
                    .and_then(|mapping| match mapping.kind() {
                        CodegenTypeKind::Pointer { target, .. } => Some(*target),
                        _ => None,
                    })
                    .expect("checked MIR place translation requires an established mapping or value");

                (data, self.pointer_sized_integer(length.into())?, element)
            }
            CodegenTypeKind::UnsizedSlice { element } => {
                let (data, length) = self.unsized_slice_parts(pointer, source_type)?;

                (data, length, *element)
            }
            unexpected => {
                panic!("checked MIR place translation violated an established compiler contract: {unexpected:?}")
            }
        };

        let end = match end {
            Some(end) => {
                let end = self.operand(end)?;

                self.pointer_sized_integer(end)?
            }
            None => source_length,
        };

        let length = llvm(self.builder.build_int_sub(end, start, "slice.length"))?;

        let stride = self.mapped_type_size(element);

        let data = self.dynamic_offset_pointer(data, start, stride)?;

        let result_mapping = self
            .type_mapping(result_type)
            .expect("checked MIR place translation requires an established mapping or value");

        let CodegenTypeKind::UnsizedSlice { .. } = result_mapping.kind() else {
            panic!("checked MIR place translation violated an established compiler contract");
        };

        let mut result = self.types.map(result_type)?.const_zero();

        result = insert_value(&self.builder, result, data.into(), 0)?;

        result = insert_value(&self.builder, result, length.into(), 1)?;

        let storage = self.allocate_temporary(result.get_type(), "slice.value")?;

        llvm(self.builder.build_store(storage, result))?;

        Ok(storage)
    }

    pub(super) fn unsized_slice_parts(
        &mut self,
        pointer: PointerValue<'context>,
        source_type: bray_symbols::TypeId,
    ) -> Result<(PointerValue<'context>, inkwell::values::IntValue<'context>), CodegenFailure> {
        let source = self.types.map(source_type)?;

        let data = llvm(self.builder.build_struct_gep(source, pointer, 0, "slice.data.address"))?;

        let length = llvm(self.builder.build_struct_gep(source, pointer, 1, "slice.length.address"))?;

        let data = llvm(self.builder.build_load(self.types.default_pointer_type()?, data, "slice.data"))?;

        let length = llvm(self.builder.build_load(
            self.types.context().ptr_sized_int_type(self.types.target_data(), None),
            length,
            "slice.length",
        ))?;

        Ok((
            pointer_value(data).expect("checked MIR place translation requires an established mapping or value"),
            int_value(length).expect("checked MIR place translation requires an established mapping or value"),
        ))
    }

    pub(super) fn slice_parts(
        &mut self,
        pointer: PointerValue<'context>,
        source_type: bray_symbols::TypeId,
        fields: &[bray_codegen::CodegenFieldLayout],
    ) -> Result<(PointerValue<'context>, inkwell::values::IntValue<'context>), CodegenFailure> {
        let pointer_index = self.pointer_field_index(fields);

        let length_index = 1_usize
            .checked_sub(pointer_index)
            .expect("checked MIR place translation requires an established mapping or value");

        let pointer_field = llvm(self.builder.build_struct_gep(
            self.types.map(source_type)?,
            pointer,
            self.aggregate_element(fields, pointer_index)?,
            "slice.data.address",
        ))?;

        let length_field = llvm(self.builder.build_struct_gep(
            self.types.map(source_type)?,
            pointer,
            self.aggregate_element(fields, length_index)?,
            "slice.length.address",
        ))?;

        let data = llvm(self.builder.build_load(
            self.types.map(fields[pointer_index].ty())?,
            pointer_field,
            "slice.data",
        ))
        .map(|value| {
            pointer_value(value).expect("checked MIR place translation requires an established mapping or value")
        })?;

        let length = llvm(self.builder.build_load(
            self.types.map(fields[length_index].ty())?,
            length_field,
            "slice.length",
        ))
        .map(|value| {
            int_value(value).expect("checked MIR place translation requires an established mapping or value")
        })?;

        Ok((data, length))
    }

    pub(super) fn union_variant_pointer(
        &self,
        pointer: PointerValue<'context>,
        kind: &CodegenTypeKind,
        variant: bray_symbols::UnionVariantSymbolId,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let offset = kind
            .union_variant(variant)
            .and_then(|layout| layout.fields().iter().map(bray_codegen::CodegenFieldLayout::offset_bytes).min())
            .expect("checked MIR place translation requires an established mapping or value");

        self.representation_offset_pointer(pointer, offset)
    }

    pub(super) fn union_field_pointer(
        &self,
        pointer: PointerValue<'context>,
        kind: &CodegenTypeKind,
        variant: bray_symbols::UnionVariantSymbolId,
        field: bray_symbols::UnionPayloadFieldSymbolId,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let offset = kind
            .union_variant(variant)
            .and_then(|layout| layout.payload_field(field))
            .map(bray_codegen::CodegenFieldLayout::offset_bytes)
            .expect("checked MIR place translation requires an established mapping or value");

        self.representation_offset_pointer(pointer, offset)
    }

    fn nullable_value_place(
        &mut self,
        source: PlacePointer<'context>,
        source_type: bray_symbols::TypeId,
        kind: &CodegenTypeKind,
    ) -> Result<PlacePointer<'context>, CodegenFailure> {
        match kind {
            CodegenTypeKind::Pointer { .. } => {
                let ty = self.types.map(source_type)?;

                let target = pointer_value(self.load(source, ty, "nullable.value")?)
                    .expect("pointer-represented nullable values must load a pointer payload");

                Ok(PlacePointer::aligned(target))
            }
            CodegenTypeKind::Aggregate(fields) => {
                let payload = fields
                    .last()
                    .expect("checked MIR place translation requires an established mapping or value");

                self.part_place(source, payload)
            }
            unexpected => {
                panic!("checked MIR place translation violated an established compiler contract: {unexpected:?}")
            }
        }
    }

    pub(super) fn dynamic_offset_pointer(
        &self,
        pointer: PointerValue<'context>,
        index: inkwell::values::IntValue<'context>,
        stride: u64,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let integer_type = self.types.context().ptr_sized_int_type(self.types.target_data(), None);

        let index = llvm(self.builder.build_int_cast(index, integer_type, "index.pointer_size"))?;

        let offset = llvm(self.builder.build_int_mul(
            index,
            integer_type.const_int(stride, false),
            "index.byte_offset",
        ))?;

        llvm(crate::pointer::build_offset_pointer(
            self.types.context(),
            &self.builder,
            pointer,
            offset,
            "index.pointer",
        ))
    }

    pub(super) fn pointer_sized_integer(
        &self,
        value: BasicValueEnum<'context>,
    ) -> Result<inkwell::values::IntValue<'context>, CodegenFailure> {
        let value = int_value(value).expect("checked MIR place translation requires an established mapping or value");

        let integer_type = self.types.context().ptr_sized_int_type(self.types.target_data(), None);

        llvm(self.builder.build_int_cast(value, integer_type, "integer.pointer_size"))
    }

    pub(super) fn convert(
        &mut self,
        value: BasicValueEnum<'context>,
        source: bray_symbols::TypeId,
        target: bray_symbols::TypeId,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        if source == target {
            return Ok(value);
        }

        if let Some(layout) = self.equivalent_codegen_layout(source, target) {
            if self.types.is_address_value(source)? && self.types.is_address_value(target)? {
                return Ok(value);
            }

            let storage = self.aligned_alloca(source, layout.alignment().get(), "convert.representation")?;

            self.store_value(storage, value, source)?;

            return self.place_value(storage, target, "convert.representation.value");
        }

        let target_type = self.types.map(target)?;

        match (value, target_type) {
            (BasicValueEnum::IntValue(value), BasicTypeEnum::IntType(target)) => llvm(
                self.builder
                    .build_int_cast_sign_flag(value, target, self.signed_integer(source), "convert.integer"),
            )
            .map(Into::into),
            (BasicValueEnum::FloatValue(value), BasicTypeEnum::FloatType(target)) => {
                llvm(self.builder.build_float_cast(value, target, "convert.float")).map(Into::into)
            }
            (BasicValueEnum::IntValue(value), BasicTypeEnum::FloatType(target)) => {
                llvm(if self.signed_integer(source) {
                    self.builder.build_signed_int_to_float(value, target, "convert.integer.float")
                } else {
                    self.builder.build_unsigned_int_to_float(value, target, "convert.integer.float")
                })
                .map(Into::into)
            }
            (BasicValueEnum::FloatValue(value), BasicTypeEnum::IntType(integer)) => {
                llvm(if self.signed_integer(target) {
                    self.builder.build_float_to_signed_int(value, integer, "convert.float.integer")
                } else {
                    self.builder
                        .build_float_to_unsigned_int(value, integer, "convert.float.integer")
                })
                .map(Into::into)
            }
            (value, target) if value.get_type() == target => Ok(value),
            unexpected => {
                panic!("checked MIR place translation violated an established compiler contract: {unexpected:?}")
            }
        }
    }

    pub(super) fn equivalent_codegen_layout(
        &self,
        source: bray_symbols::TypeId,
        target: bray_symbols::TypeId,
    ) -> Option<bray_target::TargetValueLayout> {
        let source = self.type_mapping(source)?;
        let target = self.type_mapping(target)?;

        (source.kind() == target.kind() && source.layout() == target.layout())
            .then(|| source.layout())
            .flatten()
    }

    pub(super) fn project_value(
        &mut self,
        subject: BasicValueEnum<'context>,
        subject_type: bray_symbols::TypeId,
        result_type: bray_symbols::TypeId,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        if self.types.map(subject_type)? == self.types.map(result_type)? {
            return Ok(subject);
        }

        let mapping = self
            .type_mapping(subject_type)
            .expect("checked MIR place translation requires an established mapping or value");

        let CodegenTypeKind::Aggregate(fields) = mapping.kind() else {
            panic!("checked MIR place translation violated an established compiler contract");
        };

        let payload = fields
            .len()
            .checked_sub(1)
            .expect("checked MIR place translation requires an established mapping or value");

        self.aggregate_field_value(subject, subject_type, payload)
    }

    pub(super) fn operation_result_type(&self, operation: &MirOperation) -> bray_symbols::TypeId {
        operation
            .result()
            .and_then(|result| self.unit.value(result))
            .map(bray_ir::MirValue::ty)
            .expect("value-producing MIR operation must retain its result type")
    }

    pub(super) fn value_type(&mut self, value: MirValueId) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        let ty = self
            .unit
            .value(value)
            .map(bray_ir::MirValue::ty)
            .expect("checked MIR place translation requires an established mapping or value");

        self.types.value_type(ty)
    }

    pub(super) fn signed_integer(&self, ty: bray_symbols::TypeId) -> bool {
        let mapping = self
            .type_mapping(ty)
            .expect("checked MIR place translation requires an established mapping or value");

        match mapping.kind() {
            CodegenTypeKind::SignedInteger(_) => true,
            CodegenTypeKind::Boolean | CodegenTypeKind::UnsignedInteger(_) => false,
            CodegenTypeKind::Unit
            | CodegenTypeKind::Float(_)
            | CodegenTypeKind::Pointer { .. }
            | CodegenTypeKind::Aggregate(_)
            | CodegenTypeKind::Opaque
            | CodegenTypeKind::Array { .. }
            | CodegenTypeKind::UnsizedSlice { .. }
            | CodegenTypeKind::UnsizedTraitView
            | CodegenTypeKind::Union { .. }
            | CodegenTypeKind::Callable(_) => {
                panic!(
                    "integer operation requires an integer mapping, type {ty:?}: {:?}",
                    mapping.kind()
                )
            }
        }
    }

    pub(super) fn block(&self, block: MirBlockId) -> BasicBlock<'context> {
        self.blocks
            .get(&block)
            .copied()
            .unwrap_or_else(|| panic!("MIR block must have an LLVM block mapping: {block:?}"))
    }

    pub(super) fn storage(&mut self, storage: MirStorageId) -> Result<PointerValue<'context>, CodegenFailure> {
        if let Some(pointer) = self.storages.get(&storage).copied() {
            return Ok(pointer);
        }

        let model = self
            .unit
            .storage(storage)
            .expect("checked MIR place translation requires an established mapping or value");

        if matches!(model.kind(), bray_ir::MirStorageKind::Static(_)) {
            return self.static_storage_pointer(storage);
        }

        assert!(
            self.frame_layout.is_some() && !matches!(model.kind(), bray_ir::MirStorageKind::BorrowedParameter(_)),
            "only a frame leaves a storage to the function that uses it: {storage:?}"
        );

        let ty = self.types.map(model.ty())?;
        let pointer = self.allocate_temporary(ty, &format!("storage.{}", storage.slot()))?;

        self.storages.insert(storage, pointer);

        Ok(pointer)
    }
}

fn projected_field<'fields>(
    fields: &'fields [CodegenFieldLayout],
    projection: &MirProjectionKind,
) -> &'fields CodegenFieldLayout {
    let at = |index: u32| usize::try_from(index).expect("a field ordinal fits usize");

    let field = match projection {
        MirProjectionKind::Field(reference) => fields.iter().find(|field| field.reference() == Some(*reference)),
        MirProjectionKind::TupleField(index) | MirProjectionKind::ElementFromStart(index) => fields.get(at(*index)),
        MirProjectionKind::ElementFromEnd(index) => fields.iter().rev().nth(at(*index)),
        unexpected => panic!("projection {unexpected:?} selects no aggregate field"),
    };

    field.expect("checked MIR projects a represented field")
}
