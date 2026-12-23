use bray_codegen::{CodegenFailure, CodegenTypeBehavior, CodegenTypeKind};
use bray_ir::{MirHelperReference, MirOperationId, MirStandardLibraryHelper, MirTextOperation, MirTextOperationKind};
use inkwell::AtomicOrdering;
use inkwell::IntPredicate;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};

use super::super::core::UnitTranslator;
use super::super::support::{extract_value, integer_constant, llvm, next_helper};
use crate::translation::clear_storage;

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(in super::super) fn translate_text(
        &mut self,
        operation_id: MirOperationId,
        operation: &MirTextOperation,
    ) -> Result<Option<BasicValueEnum<'context>>, CodegenFailure> {
        let result = match operation.kind() {
            MirTextOperationKind::ScalarCount => self.text_scalar_count(operation_id, operation)?,
            MirTextOperationKind::IsEmpty => self.text_is_empty(operation)?,
            MirTextOperationKind::Equals => {
                self.text_comparison(operation_id, operation, MirStandardLibraryHelper::StringEquals)?
            }
            MirTextOperationKind::Compare => {
                self.text_comparison(operation_id, operation, MirStandardLibraryHelper::StringCompare)?
            }
            MirTextOperationKind::ScalarAt => self.text_scalar_at(operation_id, operation)?,
            MirTextOperationKind::ScalarSlice => self.text_scalar_slice(operation_id, operation)?,
            MirTextOperationKind::Utf8 => self.text_utf8(operation)?,
            MirTextOperationKind::FromUtf8 => self.text_from_utf8(operation_id, operation)?,
            MirTextOperationKind::CharacterScalarValue => self.character_scalar_value(operation_id, operation)?,
            MirTextOperationKind::CharacterFromScalarValue => {
                self.character_from_scalar_value(operation_id, operation)?
            }
            MirTextOperationKind::CharacterUtf8Length => self.character_utf8_length(operation_id, operation)?,
            MirTextOperationKind::CharacterUtf8Byte => self.character_utf8_byte(operation_id, operation)?,
            MirTextOperationKind::CharacterIsAlphabetic => {
                self.character_predicate(operation_id, operation, MirStandardLibraryHelper::CharacterIsAlphabetic)?
            }
            MirTextOperationKind::CharacterIsNumeric => {
                self.character_predicate(operation_id, operation, MirStandardLibraryHelper::CharacterIsNumeric)?
            }
            MirTextOperationKind::CharacterIsWhitespace => {
                self.character_predicate(operation_id, operation, MirStandardLibraryHelper::CharacterIsWhitespace)?
            }
            MirTextOperationKind::Release => {
                self.release_string(operation_id, operation)?;

                return Ok(None);
            }
        };

        Ok(Some(result))
    }

    pub(in super::super) fn retain_string(
        &mut self,
        value: BasicValueEnum<'context>,
        ty: bray_symbols::TypeId,
    ) -> Result<(), CodegenFailure> {
        if !self.string_type(ty) {
            return Ok(());
        }

        let (_, _, owner) = self.string_parts(value, ty)?;

        let retained = self.types.context().append_basic_block(self.function, "string.retain");

        let done = self.types.context().append_basic_block(self.function, "string.retained");

        let owned = llvm(self.builder.build_is_not_null(owner, "string.owned"))?;

        llvm(self.builder.build_conditional_branch(owned, retained, done))?;

        self.builder.position_at_end(retained);

        let one = self.pointer_integer_type().const_int(1, false);

        llvm(
            self.builder
                .build_atomicrmw(inkwell::AtomicRMWBinOp::Add, owner, one, AtomicOrdering::Monotonic),
        )?;

        llvm(self.builder.build_unconditional_branch(done))?;

        self.builder.position_at_end(done);

        Ok(())
    }

    fn text_utf8(&mut self, operation: &MirTextOperation) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let (data, length) = self.only_string_view(operation)?;

        let result = operation
            .result_type()
            .expect("checked MIR text translation requires an established mapping or value");

        self.construct_positional_product(result, &[data.into(), length.into()])
    }

    fn text_from_utf8(
        &mut self,
        operation_id: MirOperationId,
        operation: &MirTextOperation,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let operands = self.text_operands(operation)?;

        let [(bytes, bytes_type)] = operands.as_slice() else {
            panic!("checked MIR text translation violated an established compiler contract");
        };

        let (data, length) = self.slice_parts_value(*bytes, *bytes_type)?;

        let (validated, validated_type) = self.invoke_text_helper_result(
            operation_id,
            MirStandardLibraryHelper::StringFromUtf8,
            &[data.into(), length.into()],
        )?;

        let valid = self.aggregate_field_value(validated, validated_type, 0)?.into_int_value();

        let text = self.aggregate_field_value(validated, validated_type, 1)?;
        let fields = self.text_aggregate_fields(validated_type, 2);
        let text_type = fields[1].ty();

        let string = self.owned_text(operation, text, text_type)?;

        self.utf8_result(operation.result_type(), valid, string)
    }

    fn release_string(
        &mut self,
        operation_id: MirOperationId,
        operation: &MirTextOperation,
    ) -> Result<(), CodegenFailure> {
        let outcome = if self.checked_call_operations.contains(&operation_id) {
            let context = self.checked_call_panic_report_context()?;

            self.set_pending_call_context(context)?;

            Some(context)
        } else {
            None
        };

        let operands = self.text_operands(operation)?;

        let [(value, ty)] = operands.as_slice() else {
            panic!("checked MIR text translation violated an established compiler contract");
        };

        let (_, length, owner) = self.string_parts(*value, *ty)?;

        let release = self.types.context().append_basic_block(self.function, "string.release");

        let deallocate = self.types.context().append_basic_block(self.function, "string.deallocate");

        let done = self.types.context().append_basic_block(self.function, "string.released");

        let owned = llvm(self.builder.build_is_not_null(owner, "string.owned"))?;

        llvm(self.builder.build_conditional_branch(owned, release, done))?;

        self.builder.position_at_end(release);

        let integer = self.pointer_integer_type();
        let one = integer.const_int(1, false);

        let previous = llvm(self.builder.build_atomicrmw(
            inkwell::AtomicRMWBinOp::Sub,
            owner,
            one,
            AtomicOrdering::AcquireRelease,
        ))?;

        let last = llvm(
            self.builder
                .build_int_compare(IntPredicate::EQ, previous, one, "string.last_owner"),
        )?;

        llvm(self.builder.build_conditional_branch(last, deallocate, done))?;

        self.builder.position_at_end(deallocate);

        let bytes = llvm(self.builder.build_int_add(
            length,
            integer.const_int(u64::from(integer.get_bit_width() / 8), false),
            "string.allocation_size",
        ))?;

        let alignment = integer.const_int(u64::from(integer.get_bit_width() / 8), false);
        let helpers = self.operation_helpers(operation_id)?;
        let mut helpers = helpers.iter();

        let helper = next_helper(
            &mut helpers,
            &MirHelperReference::StandardLibrary(MirStandardLibraryHelper::MemoryDeallocate),
        );

        let arguments = [owner.into(), bytes.into(), alignment.into()];

        let result = match outcome {
            Some(context) => self.invoke_helper_with_panic_report_context(helper, &arguments, context)?,
            None => self.invoke_helper(helper, &arguments)?,
        };

        if result.is_some() {
            panic!("checked MIR text translation violated an established compiler contract");
        }

        llvm(self.builder.build_unconditional_branch(done))?;

        self.builder.position_at_end(done);

        Ok(())
    }

    pub(super) fn only_string_view(
        &mut self,
        operation: &MirTextOperation,
    ) -> Result<(PointerValue<'context>, IntValue<'context>), CodegenFailure> {
        let operands = self.text_operands(operation)?;

        let [(value, ty)] = operands.as_slice() else {
            panic!("checked MIR text translation violated an established compiler contract");
        };

        let (data, length, _) = self.string_view_parts(*value, *ty)?;

        Ok((data, length))
    }

    pub(super) fn text_operands(
        &mut self,
        operation: &MirTextOperation,
    ) -> Result<Vec<(BasicValueEnum<'context>, bray_symbols::TypeId)>, CodegenFailure> {
        if operation.operands().len() != operation.operand_types().len() {
            panic!("checked MIR text translation violated an established compiler contract");
        }

        operation
            .operands()
            .iter()
            .zip(operation.operand_types())
            .map(|(operand, ty)| self.operand(operand).map(|value| (value, *ty)))
            .collect()
    }

    pub(in super::super) fn string_view_parts(
        &mut self,
        value: BasicValueEnum<'context>,
        ty: bray_symbols::TypeId,
    ) -> Result<(PointerValue<'context>, IntValue<'context>, PointerValue<'context>), CodegenFailure> {
        let mapping = self
            .type_mapping(ty)
            .expect("checked MIR text translation requires an established mapping or value");

        let CodegenTypeKind::Pointer { target, .. } = mapping.kind() else {
            return self.string_parts(value, ty);
        };

        let target = *target;

        let pointer = value.into_pointer_value();

        let value = llvm(self.builder.build_load(self.types.map(target)?, pointer, "string.borrowed"))?;

        self.string_parts(value, target)
    }

    /// Compares the text of two strings.
    pub(in super::super) fn equal_strings(
        &mut self,
        left: BasicValueEnum<'context>,
        right: BasicValueEnum<'context>,
        ty: bray_symbols::TypeId,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        let (left_data, left_length, _) = self.string_parts(left, ty)?;

        let (right_data, right_length, _) = self.string_parts(right, ty)?;

        let context = self.types.context();
        let boolean = context.bool_type();
        let byte = context.i8_type();
        let count = left_length.get_type();
        let source = self.builder.get_insert_block().expect("comparison has its source block");
        let next = context.append_basic_block(self.function, "string.equal.next");
        let compare = context.append_basic_block(self.function, "string.equal.byte");
        let done = context.append_basic_block(self.function, "string.equal.done");

        let same_length =
            llvm(
                self.builder
                    .build_int_compare(IntPredicate::EQ, left_length, right_length, "string.equal.length"),
            )?;

        llvm(self.builder.build_conditional_branch(same_length, next, done))?;

        self.builder.position_at_end(next);

        let index = llvm(self.builder.build_phi(count, "string.equal.index"))?;
        let position = index.as_basic_value().into_int_value();

        let finished =
            llvm(
                self.builder
                    .build_int_compare(IntPredicate::EQ, position, left_length, "string.equal.finished"),
            )?;

        llvm(self.builder.build_conditional_branch(finished, done, compare))?;

        self.builder.position_at_end(compare);

        let mut bytes = Vec::with_capacity(2);

        for data in [left_data, right_data] {
            let place = self.dynamic_offset_pointer(data, position, 1)?;

            bytes.push(llvm(self.builder.build_load(byte, place, "string.equal.value"))?.into_int_value());
        }

        let same_byte =
            llvm(
                self.builder
                    .build_int_compare(IntPredicate::EQ, bytes[0], bytes[1], "string.equal.same"),
            )?;

        let following = llvm(self.builder.build_int_add(
            position,
            count.const_int(1, false),
            "string.equal.following",
        ))?;

        llvm(self.builder.build_conditional_branch(same_byte, next, done))?;

        index.add_incoming(&[(&count.const_zero(), source), (&following, compare)]);

        self.builder.position_at_end(done);

        let equal = llvm(self.builder.build_phi(boolean, "string.equal"))?;

        equal.add_incoming(&[
            (&boolean.const_zero(), source),
            (&boolean.const_int(1, false), next),
            (&boolean.const_zero(), compare),
        ]);

        Ok(equal.as_basic_value().into_int_value())
    }

    fn string_parts(
        &self,
        value: BasicValueEnum<'context>,
        ty: bray_symbols::TypeId,
    ) -> Result<(PointerValue<'context>, IntValue<'context>, PointerValue<'context>), CodegenFailure> {
        let fields = self.text_aggregate_fields(ty, 3);

        let data = extract_value(
            &self.builder,
            value,
            crate::conversion::resource_limit(
                self.aggregate_value_element(&fields, 0)?,
                bray_diagnostics::DiagnosticCodegenResource::TextValueFieldIndex,
            )?,
        )?
        .into_pointer_value();

        let owner = extract_value(
            &self.builder,
            value,
            crate::conversion::resource_limit(
                self.aggregate_value_element(&fields, 1)?,
                bray_diagnostics::DiagnosticCodegenResource::TextValueFieldIndex,
            )?,
        )?
        .into_pointer_value();

        let length = extract_value(
            &self.builder,
            value,
            crate::conversion::resource_limit(
                self.aggregate_value_element(&fields, 2)?,
                bray_diagnostics::DiagnosticCodegenResource::TextValueFieldIndex,
            )?,
        )?
        .into_int_value();

        Ok((data, length, owner))
    }

    fn slice_parts_value(
        &self,
        value: BasicValueEnum<'context>,
        ty: bray_symbols::TypeId,
    ) -> Result<(PointerValue<'context>, IntValue<'context>), CodegenFailure> {
        let fields = self.text_aggregate_fields(ty, 2);

        let data = extract_value(
            &self.builder,
            value,
            crate::conversion::resource_limit(
                self.aggregate_value_element(&fields, 0)?,
                bray_diagnostics::DiagnosticCodegenResource::TextValueFieldIndex,
            )?,
        )?
        .into_pointer_value();

        let length = extract_value(
            &self.builder,
            value,
            crate::conversion::resource_limit(
                self.aggregate_value_element(&fields, 1)?,
                bray_diagnostics::DiagnosticCodegenResource::TextValueFieldIndex,
            )?,
        )?
        .into_int_value();

        Ok((data, length))
    }

    pub(super) fn string_value(
        &mut self,
        ty: bray_symbols::TypeId,
        data: PointerValue<'context>,
        length: IntValue<'context>,
        owner: PointerValue<'context>,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        self.construct_positional_product(ty, &[data.into(), owner.into(), length.into()])
    }

    fn utf8_result(
        &mut self,
        result: Option<bray_symbols::TypeId>,
        valid: IntValue<'context>,
        string: BasicValueEnum<'context>,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let result = result.expect("checked MIR text translation requires an established mapping or value");

        let mapping = self
            .type_mapping(result)
            .expect("checked MIR text translation requires an established mapping or value");

        let CodegenTypeKind::Union { tag, variants } = mapping.kind() else {
            panic!("checked MIR text translation violated an established compiler contract");
        };

        let success = variants
            .iter()
            .find(|variant| variant.fields().iter().any(|field| self.string_type(field.ty())))
            .cloned()
            .expect("checked MIR text translation requires an established mapping or value");

        let failure = variants
            .iter()
            .find(|variant| variant.variant() != success.variant())
            .cloned()
            .expect("checked MIR text translation requires an established mapping or value");

        let tag = (*tag).expect("checked MIR text translation requires an established mapping or value");

        let success = self.union_value(result, tag, &success, Some(string))?;
        let failure = self.union_value(result, tag, &failure, None)?;

        llvm(self.builder.build_select(valid, success, failure, "string.utf8.result"))
    }

    fn union_value(
        &mut self,
        result: bray_symbols::TypeId,
        tag: bray_symbols::TypeId,
        variant: &bray_codegen::CodegenUnionVariantLayout,
        payload: Option<BasicValueEnum<'context>>,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let llvm_type = self.types.map(result)?;
        let storage = self.allocate_temporary(llvm_type, "string.result")?;

        clear_storage(&self.builder, self.types, storage, llvm_type)?;

        let BasicTypeEnum::IntType(tag_type) = self.types.map(tag)? else {
            panic!("checked MIR text translation violated an established compiler contract");
        };

        llvm(
            self.builder.build_store(
                storage,
                integer_constant(
                    tag_type,
                    variant
                        .tag()
                        .expect("checked MIR text translation requires an established mapping or value"),
                ),
            ),
        )?;

        if let Some(payload) = payload {
            let field = variant
                .fields()
                .iter()
                .find(|field| self.string_type(field.ty()))
                .expect("checked MIR text translation requires an established mapping or value");

            let destination = self.representation_offset_pointer(storage, field.offset_bytes())?;

            self.store_value(destination, payload, field.ty())?;
        }

        self.place_value(storage, result, "string.result.value")
    }

    pub(super) fn result_string_type(&self, result: bray_symbols::TypeId) -> bray_symbols::TypeId {
        let mapping = self
            .type_mapping(result)
            .unwrap_or_else(|| panic!("text result type {result:?} has no codegen mapping"));

        let CodegenTypeKind::Union { variants, .. } = mapping.kind() else {
            panic!("text result type {result:?} must be a union, got {:?}", mapping.kind());
        };

        variants
            .iter()
            .flat_map(|variant| variant.fields())
            .map(bray_codegen::CodegenFieldLayout::ty)
            .find(|ty| self.string_type(*ty))
            .expect("text result union must contain its string payload type")
    }

    pub(super) fn string_type(&self, ty: bray_symbols::TypeId) -> bool {
        self.type_mapping(ty)
            .is_some_and(|mapping| mapping.behavior() == Some(CodegenTypeBehavior::String))
    }

    fn text_aggregate_fields(
        &self,
        ty: bray_symbols::TypeId,
        count: usize,
    ) -> std::sync::Arc<[bray_codegen::CodegenFieldLayout]> {
        let mapping = self
            .type_mapping(ty)
            .unwrap_or_else(|| panic!("text aggregate type {ty:?} has no codegen mapping"));

        let CodegenTypeKind::Aggregate(fields) = mapping.kind() else {
            panic!("text aggregate type {ty:?} maps to {:?}", mapping.kind());
        };

        assert_eq!(fields.len(), count, "text aggregate type {ty:?} must have {count} fields");

        fields.clone()
    }
}
