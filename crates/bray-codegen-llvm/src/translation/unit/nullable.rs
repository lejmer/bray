use bray_codegen::{CodegenBitPattern, CodegenFailure, CodegenTypeKind};
use bray_symbols::TypeId;
use inkwell::IntPredicate;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, IntValue};

use super::core::UnitTranslator;
use super::packed::PlacePointer;
use super::support::{insert_value, int_value, llvm, nonzero_integer, pointer_value};

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    /// Returns whether a nullable value is present.
    pub(super) fn nullable_present(
        &mut self,
        subject: BasicValueEnum<'context>,
        ty: TypeId,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        match *self.nullable_kind(ty) {
            CodegenTypeKind::Nullable { absent, .. } => {
                let scalar = match (subject, self.pattern_type(absent)) {
                    (BasicValueEnum::PointerValue(_), BasicTypeEnum::PointerType(_))
                        if !self.types.is_address_value(ty)? =>
                    {
                        subject
                    }
                    (BasicValueEnum::IntValue(value), BasicTypeEnum::IntType(scalar)) if value.get_type() == scalar => {
                        subject
                    }
                    _ => {
                        let storage = self.value_storage(subject, ty)?;

                        self.load_pattern(PlacePointer::aligned(storage), absent)?
                    }
                };

                self.differs_from_pattern(scalar, absent)
            }
            _ => {
                let state = self.aggregate_field_value(subject, ty, 0)?;
                let state = int_value(state).expect("a nullable value has an integer state");

                nonzero_integer(&self.builder, state, "nullable.present")
            }
        }
    }

    /// Returns whether the nullable value at a place is present, without reading the rest of the value.
    pub(super) fn nullable_present_at(
        &mut self,
        subject: PlacePointer<'context>,
        ty: TypeId,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        match *self.nullable_kind(ty) {
            CodegenTypeKind::Nullable { absent, .. } => {
                let scalar = self.load_pattern(subject, absent)?;

                self.differs_from_pattern(scalar, absent)
            }
            _ => {
                let fields = self.aggregate_fields(ty);
                let state = fields.first().expect("a nullable value has a state");

                let state_pointer = llvm(self.builder.build_struct_gep(
                    self.types.map(ty)?,
                    subject.pointer,
                    self.aggregate_element(&fields, 0)?,
                    "nullable.state.address",
                ))?;

                let state_type = self.types.map(state.ty())?;
                let state = self.load(subject.part(state_pointer), state_type, "nullable.state")?;
                let state = int_value(state).expect("a nullable value has an integer state");

                nonzero_integer(&self.builder, state, "nullable.present")
            }
        }
    }

    /// Returns the place of the element of a present nullable value.
    pub(super) fn nullable_value_place(
        &self,
        source: PlacePointer<'context>,
        ty: TypeId,
    ) -> Result<PlacePointer<'context>, CodegenFailure> {
        match self.nullable_kind(ty) {
            CodegenTypeKind::Nullable { .. } => Ok(source),
            _ => {
                let fields = self.aggregate_fields(ty);

                self.part_place(source, fields.last().expect("a nullable value has an element"))
            }
        }
    }

    /// Returns the element of a present nullable value.
    pub(super) fn nullable_value(
        &mut self,
        subject: BasicValueEnum<'context>,
        ty: TypeId,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        match *self.nullable_kind(ty) {
            CodegenTypeKind::Nullable { element, .. } => {
                if self.types.map(element)? == self.types.map(ty)? {
                    return Ok(subject);
                }

                let storage = self.value_storage(subject, ty)?;

                self.read_place(PlacePointer::aligned(storage), element, "nullable.value")
            }
            _ => {
                let element = self.aggregate_fields(ty).len() - 1;

                self.aggregate_field_value(subject, ty, element)
            }
        }
    }

    pub(super) fn construct_nullable_present(
        &mut self,
        ty: TypeId,
        child: BasicValueEnum<'context>,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        if let CodegenTypeKind::Nullable { element, .. } = *self.nullable_kind(ty) {
            if self.types.is_address_value(ty)? || self.types.map(element)? == self.types.map(ty)? {
                return self.snapshot_value(child, ty, "nullable.value");
            }

            let storage = self.value_storage(child, element)?;
            let mapped = self.types.map(ty)?;

            return llvm(self.builder.build_load(mapped, storage, "nullable.value"));
        }

        let fields = self.aggregate_fields(ty);
        let mut value = self.unwritten_value(ty, "nullable.value")?;

        let BasicTypeEnum::IntType(state) = self.types.map(fields[0].ty())? else {
            panic!("a nullable value has an integer state");
        };

        let state = state.const_int(1, false).into();

        if self.types.is_address_value(ty)? {
            let storage = pointer_value(value).expect("nullable value retains its storage");

            for (field, part) in fields.iter().zip([state, child]) {
                let destination = self.representation_offset_pointer(storage, field.offset_bytes())?;

                self.store_value(destination, part, field.ty())?;
            }

            Ok(value)
        } else {
            for (index, part) in [state, child].into_iter().enumerate() {
                value = insert_value(&self.builder, value, part, self.aggregate_value_element(&fields, index)?)?;
            }

            Ok(value)
        }
    }

    /// Builds an absent nullable value. Every byte that doesn't say so is zero.
    pub(super) fn construct_nullable_absent(&mut self, ty: TypeId) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let zeroed = self.zeroed_value(ty, "nullable.absent")?;

        let CodegenTypeKind::Nullable { absent, .. } = *self.nullable_kind(ty) else {
            return Ok(zeroed);
        };

        // The null pointer is zero as well.
        if absent.value() == 0 {
            return Ok(zeroed);
        }

        let BasicTypeEnum::IntType(scalar) = self.pattern_type(absent) else {
            panic!("a pointer has no other unused bit pattern than null");
        };

        let state = scalar.const_int(absent.value(), false);

        if self.types.map(ty)? == scalar.into() {
            return Ok(state.into());
        }

        let storage = self.value_storage(zeroed, ty)?;
        let destination = self.representation_offset_pointer(storage, absent.offset_bytes())?;

        llvm(self.builder.build_store(destination, state))?;

        self.place_value(storage, ty, "nullable.absent")
    }

    /// Compares two nullable values, whose elements are only comparable when both are present.
    pub(super) fn equal_nullable_values(
        &mut self,
        left: BasicValueEnum<'context>,
        right: BasicValueEnum<'context>,
        ty: TypeId,
        element: TypeId,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        let left_present = self.nullable_present(left, ty)?;
        let right_present = self.nullable_present(right, ty)?;

        let same =
            llvm(
                self.builder
                    .build_int_compare(IntPredicate::EQ, left_present, right_present, "pattern.equal.state"),
            )?;

        let both = llvm(self.builder.build_and(left_present, right_present, "pattern.equal.present"))?;

        let source = self.builder.get_insert_block().expect("comparison has its source block");

        let context = self.types.context();
        let inspect = context.append_basic_block(self.function, "pattern.equal.element");
        let done = context.append_basic_block(self.function, "pattern.equal.done");

        llvm(self.builder.build_conditional_branch(both, inspect, done))?;
        self.builder.position_at_end(inspect);

        let left = self.nullable_value(left, ty)?;
        let right = self.nullable_value(right, ty)?;
        let equal = self.equal_pattern_values(left, right, element)?;
        let end = self.builder.get_insert_block().expect("comparison has its last block");

        llvm(self.builder.build_unconditional_branch(done))?;
        self.builder.position_at_end(done);

        let result = llvm(self.builder.build_phi(context.bool_type(), "pattern.equal.nullable"))?;

        result.add_incoming(&[(&same, source), (&equal, end)]);

        Ok(result.as_basic_value().into_int_value())
    }

    fn nullable_kind(&self, ty: TypeId) -> &CodegenTypeKind {
        let mapping = self.type_mapping(ty).expect("a nullable type has its mapping");

        match mapping.kind() {
            kind @ CodegenTypeKind::Nullable { .. } => kind,
            kind @ CodegenTypeKind::Aggregate(fields) if fields.len() == 2 => kind,
            unexpected => panic!("{ty:?} has no nullable representation: {unexpected:?}"),
        }
    }

    /// Returns the type that reads the scalar of a bit pattern. A Boolean's byte has more values than the LLVM type of a
    /// Boolean.
    fn pattern_type(&self, pattern: CodegenBitPattern) -> BasicTypeEnum<'context> {
        crate::mapping::pattern_scalar_type(self.types.context(), pattern)
    }

    fn load_pattern(
        &self,
        place: PlacePointer<'context>,
        pattern: CodegenBitPattern,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let pointer = self.representation_offset_pointer(place.pointer, pattern.offset_bytes())?;

        self.load(place.part(pointer), self.pattern_type(pattern), "nullable.state")
    }

    fn differs_from_pattern(
        &self,
        scalar: BasicValueEnum<'context>,
        pattern: CodegenBitPattern,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        match scalar {
            BasicValueEnum::PointerValue(pointer) => llvm(self.builder.build_is_not_null(pointer, "nullable.present")),
            BasicValueEnum::IntValue(value) => llvm(self.builder.build_int_compare(
                IntPredicate::NE,
                value,
                value.get_type().const_int(pattern.value(), false),
                "nullable.present",
            )),
            unexpected => panic!("a bit pattern belongs to a pointer or an integer: {unexpected:?}"),
        }
    }
}
