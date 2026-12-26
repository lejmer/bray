use bray_codegen::{CodegenAggregateCoercion, CodegenFailure};
use bray_symbols::TypeId;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValue, BasicValueEnum, PointerValue};

use super::core::UnitTranslator;
use super::support::{extract_value, insert_value, llvm};
use crate::translation::clear_storage;

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) fn encode_abi_pieces(
        &mut self,
        value: BasicValueEnum<'context>,
        ty: TypeId,
        coercion: &CodegenAggregateCoercion,
    ) -> Result<Vec<BasicValueEnum<'context>>, CodegenFailure> {
        let storage = if self.types.is_address_value(ty)? {
            super::support::pointer_value(value).expect("ABI aggregate has its storage carrier")
        } else {
            let storage = self.allocate_abi_storage(value.get_type(), coercion)?;

            llvm(self.builder.build_store(storage, value))?;

            storage
        };

        coercion
            .pieces()
            .iter()
            .map(|piece| {
                let pointer = self.representation_offset_pointer(storage, piece.offset_bytes)?;
                let ty = self.types.abi_scalar_type(piece.scalar)?;
                let value = llvm(self.builder.build_load(ty, pointer, "abi.piece"))?;

                value
                    .as_instruction_value()
                    .expect("ABI piece load is an instruction")
                    .set_alignment(1)
                    .unwrap_or_else(|report| panic!("an ABI piece load accepts byte alignment: {report}"));

                Ok(value)
            })
            .collect()
    }

    pub(super) fn decode_abi_pieces(
        &mut self,
        ty: TypeId,
        coercion: &CodegenAggregateCoercion,
        pieces: &[BasicValueEnum<'context>],
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        assert_eq!(coercion.pieces().len(), pieces.len(), "ABI register pieces match their mapping");

        let mapped = self.types.map(ty)?;
        let storage = self.allocate_abi_storage(mapped, coercion)?;

        clear_storage(&self.builder, self.types, storage, mapped)?;

        for (piece, value) in coercion.pieces().iter().zip(pieces) {
            let pointer = self.representation_offset_pointer(storage, piece.offset_bytes)?;

            llvm(self.builder.build_store(pointer, *value))?
                .set_alignment(1)
                .unwrap_or_else(|report| panic!("an ABI piece store accepts byte alignment: {report}"));
        }

        self.place_value(storage, ty, "abi.semantic.value")
    }

    /// Allocates storage for a value that also holds its register pieces, because a register can be larger than the value.
    fn allocate_abi_storage(
        &self,
        value: BasicTypeEnum<'context>,
        coercion: &CodegenAggregateCoercion,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let mut storage = value;

        if let [piece] = coercion.pieces() {
            let piece = self.types.abi_scalar_type(piece.scalar)?;
            let target = self.types.target_data();

            if target.get_abi_size(&piece) > target.get_abi_size(&value) {
                storage = piece;
            }
        }

        self.allocate_temporary(storage, "abi.value")
    }

    pub(super) fn encode_abi_result(
        &mut self,
        value: BasicValueEnum<'context>,
        ty: TypeId,
        coercion: &CodegenAggregateCoercion,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let pieces = self.encode_abi_pieces(value, ty, coercion)?;

        if pieces.len() == 1 {
            return Ok(pieces[0]);
        }

        let mut result = self.types.coercion_result_type(coercion)?.const_zero();

        for (index, piece) in pieces.into_iter().enumerate() {
            result = insert_value(&self.builder, result, piece, index)?;
        }

        Ok(result)
    }

    pub(super) fn decode_abi_result(
        &mut self,
        value: BasicValueEnum<'context>,
        ty: TypeId,
        coercion: &CodegenAggregateCoercion,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let pieces = if coercion.pieces().len() == 1 {
            vec![value]
        } else {
            (0..coercion.pieces().len())
                .map(|index| {
                    extract_value(
                        &self.builder,
                        value,
                        crate::conversion::resource_limit(
                            index,
                            bray_diagnostics::DiagnosticCodegenResource::AbiResultPiece,
                        )?,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?
        };

        self.decode_abi_pieces(ty, coercion, &pieces)
    }
}
