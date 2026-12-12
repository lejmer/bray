use bray_ir::{MirImmediateValue, MirOperand, MirPlace, MirProjectionKind};

use super::super::support::write_count;
use super::unit::{Encoder, ExecutableTemplateEncodeContext, ExecutableTemplateEncodeError};

impl<C: ExecutableTemplateEncodeContext> Encoder<'_, C> {
    pub(super) fn operand(&mut self, operand: &MirOperand) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match operand {
            MirOperand::Value(value) => {
                self.wire.write_u32(0);
                self.wire.write_u32(value.slot());
            }
            MirOperand::Constant { value, ty } => {
                self.wire.write_u32(1);
                self.constant_value(*value)?;
                self.ty(*ty)?;
            }
            MirOperand::ConstantTerm { term, ty } => {
                self.wire.write_u32(5);
                self.constant_term(*term)?;
                self.ty(*ty)?;
            }
            MirOperand::Immediate { value, ty } => {
                self.wire.write_u32(2);
                self.immediate(*value);
                self.ty(*ty)?;
            }
            MirOperand::Copy(place) => {
                self.wire.write_u32(3);
                self.place(place)?;
            }
            MirOperand::Move(place) => {
                self.wire.write_u32(4);
                self.place(place)?;
            }
        }

        Ok(())
    }

    pub(super) fn operands(&mut self, operands: &[MirOperand]) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        write_count(&mut self.wire, operands.len());

        for operand in operands {
            self.operand(operand)?;
        }

        Ok(())
    }

    pub(super) fn place(&mut self, place: &MirPlace) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.wire.write_u32(place.storage().slot());
        self.ty(place.ty())?;
        write_count(&mut self.wire, place.projections().len());

        for projection in place.projections() {
            self.projection_kind(projection.kind())?;
            self.ty(projection.source_type())?;
            self.ty(projection.result_type())?;
        }

        Ok(())
    }

    pub(super) fn projection_kind(
        &mut self,
        projection: &MirProjectionKind,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match projection {
            MirProjectionKind::OwnedTarget => {
                panic!("cleanup elaboration forgets addressed places before a template is exported")
            }
            MirProjectionKind::Dereference => self.wire.write_u32(0),
            MirProjectionKind::Field(field) => {
                self.wire.write_u32(1);

                self.symbol(match field {
                    bray_ir::MirFieldReference::Struct(field) => (*field).into(),
                    bray_ir::MirFieldReference::UnionPayload(field) => (*field).into(),
                })?;
            }
            MirProjectionKind::TupleField(ordinal) => {
                self.wire.write_u32(2);
                self.wire.write_u32(*ordinal);
            }
            MirProjectionKind::ElementFromStart(ordinal) => {
                self.wire.write_u32(3);
                self.wire.write_u32(*ordinal);
            }
            MirProjectionKind::ElementFromEnd(ordinal) => {
                self.wire.write_u32(4);
                self.wire.write_u32(*ordinal);
            }
            MirProjectionKind::Index(index) => {
                self.wire.write_u32(5);
                self.operand(index)?;
            }
            MirProjectionKind::Slice { start, end } => {
                self.wire.write_u32(6);
                self.optional_operand(start.as_ref())?;
                self.optional_operand(end.as_ref())?;
            }
            MirProjectionKind::Variant(variant) => {
                self.wire.write_u32(7);
                self.symbol((*variant).into())?;
            }
            MirProjectionKind::ActiveUnionPayloadField { variant, field } => {
                self.wire.write_u32(8);
                self.symbol((*variant).into())?;
                self.symbol((*field).into())?;
            }
            MirProjectionKind::NullableValue => self.wire.write_u32(9),
            MirProjectionKind::OwnedStorage => self.wire.write_u32(10),
            MirProjectionKind::ActiveUnionPayloadElement { variant, ordinal } => {
                self.wire.write_u32(11);
                self.symbol((*variant).into())?;
                self.wire.write_u32(ordinal.raw());
            }
        }

        Ok(())
    }

    pub(super) fn optional_operand(
        &mut self,
        operand: Option<&MirOperand>,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match operand {
            Some(operand) => {
                self.wire.write_u32(1);
                self.operand(operand)?;
            }
            None => self.wire.write_u32(0),
        }

        Ok(())
    }

    fn immediate(&mut self, value: MirImmediateValue) {
        self.wire.write_u32(match value {
            MirImmediateValue::Boolean(false) => 0,
            MirImmediateValue::Boolean(true) => 1,
            MirImmediateValue::Unit => 2,
            MirImmediateValue::NullableAbsent => 3,
            MirImmediateValue::EmptyPanicReport => 4,
        });
    }
}
