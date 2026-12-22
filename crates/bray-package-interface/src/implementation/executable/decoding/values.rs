use bray_ir::{MirImmediateValue, MirOperand, MirPlace, MirProjection, MirProjectionKind};
use bray_symbols::AnySymbolId;

use crate::{ExecutableTemplateField, InterfaceSymbolResolver};

use super::super::support::{read_u32, unknown_tag};
use super::unit::{Decoder, ExecutableTemplateDecodeError};

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn operand(&mut self) -> Result<MirOperand, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::Operand;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirOperand::Value(self.value_id()?)),
            1 => Ok(MirOperand::Constant { value: self.constant_value()?, ty: self.ty()? }),
            5 => Ok(MirOperand::ConstantTerm { term: self.constant_term()?, ty: self.ty()? }),
            2 => Ok(MirOperand::Immediate { value: self.immediate()?, ty: self.ty()? }),
            3 => Ok(MirOperand::Copy(self.place()?)),
            4 => Ok(MirOperand::Move(self.place()?)),
            other => Err(unknown_tag(field, other)),
        }
    }

    pub(super) fn operands(&mut self) -> Result<Vec<MirOperand>, ExecutableTemplateDecodeError> {
        let count = self.count(ExecutableTemplateField::OperandCount)?;
        let mut operands = self.items(count)?;

        for _ in 0..count {
            operands.push(self.operand()?);
        }

        Ok(operands)
    }

    pub(super) fn optional_operand(&mut self) -> Result<Option<MirOperand>, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::OptionalOperand;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(None),
            1 => self.operand().map(Some),
            other => Err(unknown_tag(field, other)),
        }
    }

    pub(super) fn place(&mut self) -> Result<MirPlace, ExecutableTemplateDecodeError> {
        let storage = self.storage_id()?;
        let ty = self.ty()?;
        let count = self.count(ExecutableTemplateField::ProjectionCount)?;
        let mut projections = self.items(count)?;

        for _ in 0..count {
            let kind = self.projection_kind()?;
            let source_type = self.ty()?;
            let result_type = self.ty()?;

            projections.push(MirProjection::new(kind, source_type, result_type));
        }

        Ok(MirPlace::new(storage, projections, ty))
    }

    pub(super) fn projection_kind(&mut self) -> Result<MirProjectionKind, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::ProjectionKind;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirProjectionKind::Dereference),
            1 => {
                let field = self.symbol_as(|symbol| match symbol {
                    AnySymbolId::StructField(field) => Some(bray_ir::MirFieldReference::Struct(field)),
                    AnySymbolId::UnionPayloadField(field) => Some(bray_ir::MirFieldReference::UnionPayload(field)),
                    _ => None,
                })?;

                Ok(MirProjectionKind::Field(field))
            }
            2 => Ok(MirProjectionKind::TupleField(read_u32(
                &mut self.reader,
                ExecutableTemplateField::ProjectionIndex,
            )?)),
            3 => Ok(MirProjectionKind::ElementFromStart(read_u32(
                &mut self.reader,
                ExecutableTemplateField::ProjectionIndex,
            )?)),
            4 => Ok(MirProjectionKind::ElementFromEnd(read_u32(
                &mut self.reader,
                ExecutableTemplateField::ProjectionIndex,
            )?)),
            5 => Ok(MirProjectionKind::Index(self.operand()?)),
            6 => Ok(MirProjectionKind::Slice {
                start: self.optional_operand()?,
                end: self.optional_operand()?,
            }),
            7 => Ok(MirProjectionKind::Variant(self.exact_symbol()?)),
            8 => Ok(MirProjectionKind::ActiveUnionPayloadField {
                variant: self.exact_symbol()?,
                field: self.exact_symbol()?,
            }),
            9 => Ok(MirProjectionKind::NullableValue),
            10 => Ok(MirProjectionKind::OwnedStorage),
            12 => Ok(MirProjectionKind::OwnedTarget),
            11 => Ok(MirProjectionKind::ActiveUnionPayloadElement {
                variant: self.exact_symbol()?,
                ordinal: bray_symbols::SymbolOrdinal::new(read_u32(
                    &mut self.reader,
                    ExecutableTemplateField::ProjectionIndex,
                )?),
            }),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn immediate(&mut self) -> Result<MirImmediateValue, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::ImmediateValue;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirImmediateValue::Boolean(false)),
            1 => Ok(MirImmediateValue::Boolean(true)),
            2 => Ok(MirImmediateValue::Unit),
            3 => Ok(MirImmediateValue::NullableAbsent),
            4 => Ok(MirImmediateValue::EmptyPanicReport),
            other => Err(unknown_tag(field, other)),
        }
    }
}
