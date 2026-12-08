use bray_bound_tree::{InlineAssemblyContract, InlineAssemblyOperandKind};
use bray_symbols::TypeId;

use crate::wire::WireEncoder;

use super::super::support::{write_count, write_optional};
use super::unit::{Encoder, ExecutableTemplateEncodeContext, ExecutableTemplateEncodeError};

impl<C: ExecutableTemplateEncodeContext> Encoder<'_, C> {
    pub(super) fn inline_assembly_kind(
        &mut self,
        inputs: TypeId,
        output: Option<TypeId>,
        labels: Option<TypeId>,
        contract: InlineAssemblyContract,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.wire.write_u32(39);
        self.ty(inputs)?;

        match output {
            Some(output) => {
                self.wire.write_u32(1);
                self.ty(output)?;
            }
            None => self.wire.write_u32(0),
        }

        match labels {
            Some(labels) => {
                self.wire.write_u32(1);
                self.ty(labels)?;
            }
            None => self.wire.write_u32(0),
        }

        self.inline_assembly_contract(contract)
    }

    pub(super) fn inline_assembly_contract(
        &mut self,
        contract: InlineAssemblyContract,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        for value in contract.constant_values() {
            self.constant_value(value)?;
        }

        let operands = contract.operands().collect::<Vec<_>>();

        write_count(&mut self.wire, operands.len());

        for operand in operands {
            self.wire.write_u32(match operand.kind() {
                InlineAssemblyOperandKind::Input => 0,
                InlineAssemblyOperandKind::LateOutput => 1,
                InlineAssemblyOperandKind::Output => 2,
                InlineAssemblyOperandKind::InOut => 3,
                InlineAssemblyOperandKind::EarlyInOut => 4,
                InlineAssemblyOperandKind::Immediate => 5,
                InlineAssemblyOperandKind::Symbol => 6,
                InlineAssemblyOperandKind::Memory => 7,
                InlineAssemblyOperandKind::Label => 8,
            });

            self.ty(operand.ty())?;
            write_optional(&mut self.wire, operand.input(), WireEncoder::write_u16);

            write_optional(&mut self.wire, operand.runtime_input(), WireEncoder::write_u16);

            write_optional(&mut self.wire, operand.output(), WireEncoder::write_u16);

            match operand.constant() {
                Some(constant) => {
                    self.wire.write_u32(1);
                    self.constant_value(constant)?;
                }
                None => self.wire.write_u32(0),
            }

            let (start, length) = operand.constraint_range();

            self.wire.write_u16(start);
            self.wire.write_u16(length);
        }

        Ok(())
    }
}
