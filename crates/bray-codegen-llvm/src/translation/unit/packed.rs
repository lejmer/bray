use bray_codegen::{CodegenFailure, CodegenFieldLayout, CodegenTypeKind, CodegenTypeMapping};
use bray_symbols::TypeId;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValue, BasicValueEnum, PointerValue};

use super::core::UnitTranslator;
use super::support::llvm;

/// The address of a place, with whether the place can lack the alignment of its type.
#[derive(Clone, Copy)]
pub(super) struct PlacePointer<'context> {
    pub(super) pointer: PointerValue<'context>,
    /// Holds for packed fields and for everything inside them.
    pub(super) packed: bool,
}

impl<'context> PlacePointer<'context> {
    pub(super) const fn aligned(pointer: PointerValue<'context>) -> Self {
        Self { pointer, packed: false }
    }

    /// Returns the address of a part of this place.
    pub(super) const fn part(self, pointer: PointerValue<'context>) -> Self {
        Self { pointer, ..self }
    }
}

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) fn field_place(
        &self,
        storage: PointerValue<'context>,
        field: &CodegenFieldLayout,
    ) -> Result<PlacePointer<'context>, CodegenFailure> {
        Ok(PlacePointer {
            pointer: self.representation_offset_pointer(storage, field.offset_bytes())?,
            packed: field.is_packed(),
        })
    }

    /// Returns the place and type of the tag that starts a union's storage.
    pub(super) fn union_tag_place(
        &self,
        storage: PointerValue<'context>,
        union: TypeId,
    ) -> Option<(PlacePointer<'context>, TypeId)> {
        let mapping = self.type_mapping(union).expect("a union has its type mapping");

        let CodegenTypeKind::Union { tag, .. } = mapping.kind() else {
            panic!("union {union:?} must map to a union representation");
        };

        let tag = (*tag)?;

        let alignment = |mapping: Option<&CodegenTypeMapping>| {
            mapping
                .and_then(CodegenTypeMapping::layout)
                .expect("a union and its tag have established layouts")
                .alignment()
        };

        let packed = alignment(Some(mapping)) < alignment(self.type_mapping(tag));

        Some((PlacePointer { pointer: storage, packed }, tag))
    }

    pub(super) fn load(
        &self,
        place: PlacePointer<'context>,
        ty: BasicTypeEnum<'context>,
        name: &str,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let value = llvm(self.builder.build_load(ty, place.pointer, name))?;

        if place.packed {
            let load = value.as_instruction_value().expect("a load is an instruction");

            load.set_alignment(1).map_err(CodegenFailure::backend_library)?;
        }

        Ok(value)
    }

    /// Reads a place. A packed place is copied, so that every value held as storage has its alignment.
    pub(super) fn read_place(
        &mut self,
        place: PlacePointer<'context>,
        ty: TypeId,
        name: &str,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        if self.types.is_address_value(ty)? {
            return if place.packed {
                self.snapshot_value(place.pointer.into(), ty, name)
            } else {
                Ok(place.pointer.into())
            };
        }

        let ty = self.types.map(ty)?;

        self.load(place, ty, name)
    }

    pub(super) fn write_place(
        &mut self,
        place: PlacePointer<'context>,
        value: BasicValueEnum<'context>,
        ty: TypeId,
    ) -> Result<(), CodegenFailure> {
        if self.types.is_address_value(ty)? {
            // Aggregates are moved without assuming an alignment.
            return self.store_value(place.pointer, value, ty);
        }

        let store = llvm(self.builder.build_store(place.pointer, value))?;

        if place.packed {
            store.set_alignment(1).map_err(CodegenFailure::backend_library)?;
        }

        Ok(())
    }
}
