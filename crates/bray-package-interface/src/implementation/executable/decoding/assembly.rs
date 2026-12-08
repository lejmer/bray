use bray_bound_tree::{
    InlineAssemblyConstraintError, InlineAssemblyContract, InlineAssemblyContractError, InlineAssemblyOperand,
    InlineAssemblyOperandKind, InlineAssemblyOperandPart, InlineAssemblyOrdinalSequence, InlineAssemblyTypeMismatch,
    MAX_INLINE_ASSEMBLY_OPERANDS,
};

use crate::{ExecutableTemplateField, InterfaceConstantValueKind, InterfaceMalformedCause, InterfaceSymbolResolver};
use bray_target::InlineAssemblyOptions;

use super::super::support::{TemplateTable, broken_rule, malformed, read_u32, unknown_tag, wire_error};
use super::unit::{Decoder, ExecutableTemplateDecodeError};
use bray_diagnostics::DiagnosticExecutableTemplateRule as Rule;
use bray_diagnostics::DiagnosticInterfaceSemanticSubject as Subject;

/// One structural type group of an inline assembly operation.
#[derive(Clone, Copy)]
enum AssemblyGroup {
    Inputs,
    Output,
    Labels,
}

#[derive(Clone, Copy)]
enum AssemblyConstantRole {
    Text,
    Integer,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum AssemblyConstantPayload {
    Text(std::sync::Arc<str>),
    Integer(u64),
}

fn assembly_constant_payload(
    role: AssemblyConstantRole,
    kind: &InterfaceConstantValueKind,
) -> Result<AssemblyConstantPayload, InterfaceMalformedCause> {
    match (role, kind) {
        (AssemblyConstantRole::Text, InterfaceConstantValueKind::String(text)) => {
            Ok(AssemblyConstantPayload::Text(text.clone()))
        }
        (AssemblyConstantRole::Integer, InterfaceConstantValueKind::Integer(integer)) => integer
            .to_u64()
            .map(AssemblyConstantPayload::Integer)
            .ok_or(InterfaceMalformedCause::ExecutableTemplateRule {
                rule: Rule::InlineAssemblyIntegerRange,
                subject: None,
            }),
        (AssemblyConstantRole::Text, _) => Err(InterfaceMalformedCause::ExecutableTemplateRule {
            rule: Rule::InlineAssemblyTextConstantKind,
            subject: None,
        }),
        (AssemblyConstantRole::Integer, _) => Err(InterfaceMalformedCause::ExecutableTemplateRule {
            rule: Rule::InlineAssemblyIntegerConstantKind,
            subject: None,
        }),
    }
}

fn validate_assembly_options(bits: u64, has_normal_output: bool) -> Result<(), ExecutableTemplateDecodeError> {
    let options = InlineAssemblyOptions::try_new(bits).map_err(|unknown| {
        malformed::<ExecutableTemplateDecodeError>(InterfaceMalformedCause::InvalidDiscriminant {
            field: ExecutableTemplateField::InlineAssemblyOptions.into(),
            actual: unknown.value(),
        })
    })?;

    if options.may_unwind() {
        return Err(malformed(InterfaceMalformedCause::Unsupported {
            field: ExecutableTemplateField::InlineAssemblyUnwindOption.into(),
        }));
    }

    if options.pure() && !has_normal_output {
        return Err(malformed(InterfaceMalformedCause::Missing {
            field: ExecutableTemplateField::InlineAssemblyOutput.into(),
        }));
    }

    Ok(())
}

fn assembly_type_counts(contract: InlineAssemblyContract) -> (usize, usize, usize) {
    let mut inputs = 0_usize;
    let mut outputs = 0_usize;
    let mut labels = 0_usize;

    for operand in contract.operands() {
        inputs += usize::from(operand.runtime_input().is_some());
        outputs += usize::from(operand.output().is_some());
        labels += usize::from(operand.kind() == InlineAssemblyOperandKind::Label);
    }

    (inputs, outputs, labels)
}

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn inline_assembly_contract(
        &mut self,
        has_normal_output: bool,
    ) -> Result<InlineAssemblyContract, ExecutableTemplateDecodeError> {
        let (template, template_text) = self.string_constant_value()?;

        let (constraints, constraint_text) = self.string_constant_value()?;

        let (clobbers, _) = self.string_constant_value()?;

        let (features, _) = self.string_constant_value()?;

        let (options, option_bits) = self.integer_constant_value()?;

        validate_assembly_options(option_bits, has_normal_output)?;

        let count = self.count(ExecutableTemplateField::InlineAssemblyOperandCount)?;

        if count > MAX_INLINE_ASSEMBLY_OPERANDS {
            return Err(broken_rule(Rule::InlineAssemblyOperandLimit, None));
        }

        let mut operands = [None; MAX_INLINE_ASSEMBLY_OPERANDS];

        for destination in operands.iter_mut().take(count) {
            let field = ExecutableTemplateField::InlineAssemblyOperandKind;

            let kind = match read_u32(&mut self.reader, field)? {
                0 => InlineAssemblyOperandKind::Input,
                1 => InlineAssemblyOperandKind::LateOutput,
                2 => InlineAssemblyOperandKind::Output,
                3 => InlineAssemblyOperandKind::InOut,
                4 => InlineAssemblyOperandKind::EarlyInOut,
                5 => InlineAssemblyOperandKind::Immediate,
                6 => InlineAssemblyOperandKind::Symbol,
                7 => InlineAssemblyOperandKind::Memory,
                8 => InlineAssemblyOperandKind::Label,
                other => return Err(unknown_tag(field, other)),
            };

            let ty = self.ty()?;
            let input = self.optional_u16(ExecutableTemplateField::InlineAssemblyInputPosition)?;
            let runtime_input = self.optional_u16(ExecutableTemplateField::InlineAssemblyRuntimeInputPosition)?;
            let output = self.optional_u16(ExecutableTemplateField::InlineAssemblyOutputPosition)?;

            let field = ExecutableTemplateField::InlineAssemblyOperandConstant;

            let constant = match read_u32(&mut self.reader, field)? {
                0 => None,
                1 => Some(self.integer_constant_value()?.0),
                other => return Err(unknown_tag(field, other)),
            };

            let field = ExecutableTemplateField::InlineAssemblyOperandSpan.into();

            let start = self.reader.read_u16().map_err(|error| wire_error(field, error))?;

            let length = self.reader.read_u16().map_err(|error| wire_error(field, error))?;

            *destination = Some(InlineAssemblyOperand::new(
                kind,
                ty,
                input,
                runtime_input,
                output,
                constant,
                None,
                start,
                length,
            ));
        }

        let count = u8::try_from(count).expect("the operand count was checked against the inline assembly maximum");

        decoded_inline_assembly_contract(
            template,
            constraints,
            clobbers,
            features,
            options,
            operands,
            count,
            &template_text,
            &constraint_text,
        )
    }

    pub(super) fn validate_inline_assembly_types(
        &self,
        inputs: bray_symbols::TypeId,
        output: Option<bray_symbols::TypeId>,
        labels: Option<bray_symbols::TypeId>,
        contract: InlineAssemblyContract,
    ) -> Result<(), ExecutableTemplateDecodeError> {
        let (input_count, output_count, label_count) = assembly_type_counts(contract);

        let inputs = self.assembly_tuple_elements(AssemblyGroup::Inputs, Some(inputs), input_count)?;
        let outputs = self.assembly_tuple_elements(AssemblyGroup::Output, output, output_count)?;
        let labels = self.assembly_tuple_elements(AssemblyGroup::Labels, labels, label_count)?;

        decoded_inline_assembly_types(contract, &inputs, &outputs, &labels)
    }

    pub(super) fn validate_inline_assembly_value_types(
        &self,
        inputs: bray_symbols::TypeId,
        output: Option<bray_symbols::TypeId>,
        contract: InlineAssemblyContract,
    ) -> Result<(), ExecutableTemplateDecodeError> {
        let (input_count, output_count, _) = assembly_type_counts(contract);

        let inputs = self.assembly_tuple_elements(AssemblyGroup::Inputs, Some(inputs), input_count)?;
        let outputs = self.assembly_tuple_elements(AssemblyGroup::Output, output, output_count)?;

        decoded_inline_assembly_value_types(contract, &inputs, &outputs)
    }

    fn assembly_tuple_elements(
        &self,
        group: AssemblyGroup,
        ty: Option<bray_symbols::TypeId>,
        expected: usize,
    ) -> Result<Vec<bray_symbols::TypeId>, ExecutableTemplateDecodeError> {
        let (field, rule) = match group {
            AssemblyGroup::Inputs => (
                ExecutableTemplateField::InlineAssemblyInputs,
                Rule::InlineAssemblyInputGroupType,
            ),
            AssemblyGroup::Output => (
                ExecutableTemplateField::InlineAssemblyOutput,
                Rule::InlineAssemblyOutputGroupType,
            ),
            AssemblyGroup::Labels => (
                ExecutableTemplateField::InlineAssemblyLabels,
                Rule::InlineAssemblyLabelGroupType,
            ),
        };

        let elements = match ty {
            Some(ty) => self
                .semantics
                .assembly_value_element_types(ty)
                .ok_or_else(|| broken_rule::<ExecutableTemplateDecodeError>(rule, None))?,
            None if expected == 0 => Vec::new(),
            None => return Err(malformed(InterfaceMalformedCause::Missing { field: field.into() })),
        };

        if elements.len() != expected {
            return Err(malformed(InterfaceMalformedCause::CountMismatch {
                field: field.into(),
                expected: expected as u64,
                actual: elements.len() as u64,
            }));
        }

        Ok(elements)
    }

    fn optional_u16(&mut self, field: ExecutableTemplateField) -> Result<Option<u16>, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader, field)? {
            0 => Ok(None),
            1 => self
                .reader
                .read_u16()
                .map(Some)
                .map_err(|error| wire_error(field.into(), error).into()),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn string_constant_value(
        &mut self,
    ) -> Result<(bray_symbols::ConstantValueId, std::sync::Arc<str>), ExecutableTemplateDecodeError> {
        let (value, payload) = self.assembly_constant_value(AssemblyConstantRole::Text)?;

        match payload {
            AssemblyConstantPayload::Text(text) => Ok((value, text)),
            AssemblyConstantPayload::Integer(_) => unreachable!("a text role yields only a text payload"),
        }
    }

    fn integer_constant_value(
        &mut self,
    ) -> Result<(bray_symbols::ConstantValueId, u64), ExecutableTemplateDecodeError> {
        let (value, payload) = self.assembly_constant_value(AssemblyConstantRole::Integer)?;

        match payload {
            AssemblyConstantPayload::Integer(integer) => Ok((value, integer)),
            AssemblyConstantPayload::Text(_) => unreachable!("an integer role yields only an integer payload"),
        }
    }

    fn assembly_constant_value(
        &mut self,
        role: AssemblyConstantRole,
    ) -> Result<(bray_symbols::ConstantValueId, AssemblyConstantPayload), ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::ConstantValue)?;

        let semantics = self.semantics;

        let (value, interface_value) = semantics
            .constant_values()
            .get(slot)
            .copied()
            .zip(semantics.interface_constant_values().get(slot))
            .ok_or_else(|| {
                malformed::<ExecutableTemplateDecodeError>(InterfaceMalformedCause::InvalidReference {
                    field: TemplateTable::ConstantValue.field(),
                    index: slot as u64,
                    available: semantics.constant_values().len() as u64,
                })
            })?;

        assembly_constant_payload(role, interface_value.kind())
            .map(|payload| (value, payload))
            .map_err(malformed)
    }
}

#[expect(clippy::too_many_arguments, reason = "package validation joins every decoded assembly contract field")]
fn decoded_inline_assembly_contract(
    template: bray_symbols::ConstantValueId,
    constraints: bray_symbols::ConstantValueId,
    clobbers: bray_symbols::ConstantValueId,
    features: bray_symbols::ConstantValueId,
    options: bray_symbols::ConstantValueId,
    operands: [Option<InlineAssemblyOperand>; MAX_INLINE_ASSEMBLY_OPERANDS],
    count: u8,
    template_text: &str,
    constraint_text: &str,
) -> Result<InlineAssemblyContract, ExecutableTemplateDecodeError> {
    InlineAssemblyContract::try_new(
        template,
        constraints,
        clobbers,
        features,
        options,
        operands,
        count,
        template_text,
        constraint_text,
    )
    .map_err(|error| {
        let operand = |operand: usize| Some(operand_subject(operand));

        match error {
            InlineAssemblyContractError::OperandSlots => {
                unreachable!("the decoder fills exactly the checked operand count of slots, in order")
            }
            InlineAssemblyContractError::ConstraintEmpty { .. } => {
                broken_rule(Rule::InlineAssemblyConstraintEmpty, None)
            }
            InlineAssemblyContractError::ConstraintCount { constraints } => {
                malformed(InterfaceMalformedCause::CountMismatch {
                    field: ExecutableTemplateField::InlineAssemblyConstraintPartCount.into(),
                    expected: u64::from(count),
                    actual: constraints as u64,
                })
            }
            InlineAssemblyContractError::ConstraintLength { operand: index } => {
                broken_rule(Rule::InlineAssemblyConstraintLength, operand(index))
            }
            InlineAssemblyContractError::OperandPartMissing { operand: index, part } => {
                let rule = match part {
                    InlineAssemblyOperandPart::Input => Rule::InlineAssemblyInputMissing,
                    InlineAssemblyOperandPart::RuntimeInput => Rule::InlineAssemblyRuntimeInputMissing,
                    InlineAssemblyOperandPart::Output => Rule::InlineAssemblyOutputMissing,
                    InlineAssemblyOperandPart::Constant => Rule::InlineAssemblyConstantMissing,
                    InlineAssemblyOperandPart::Symbol => {
                        unreachable!("no inline assembly operand kind requires a symbol")
                    }
                };

                broken_rule(rule, operand(index))
            }
            InlineAssemblyContractError::OperandPartUnexpected { operand: index, part } => {
                let rule = match part {
                    InlineAssemblyOperandPart::Input => Rule::InlineAssemblyInputUnexpected,
                    InlineAssemblyOperandPart::RuntimeInput => Rule::InlineAssemblyRuntimeInputUnexpected,
                    InlineAssemblyOperandPart::Output => Rule::InlineAssemblyOutputUnexpected,
                    InlineAssemblyOperandPart::Constant => Rule::InlineAssemblyConstantUnexpected,
                    InlineAssemblyOperandPart::Symbol => {
                        unreachable!("the decoder resolves inline assembly symbols outside the operands")
                    }
                };

                broken_rule(rule, operand(index))
            }
            InlineAssemblyContractError::ConstraintSpan { operand: index } => {
                broken_rule(Rule::InlineAssemblyConstraintSpan, operand(index))
            }
            InlineAssemblyContractError::ConstraintUnknown { operand: index, reason } => {
                broken_rule(constraint_rule(reason), operand(index))
            }
            InlineAssemblyContractError::ConstraintKind { operand: index } => {
                broken_rule(Rule::InlineAssemblyConstraintKind, operand(index))
            }
            InlineAssemblyContractError::DuplicateOrdinal { sequence, ordinal } => {
                malformed(InterfaceMalformedCause::Duplicate {
                    field: position_field(sequence).into(),
                    index: u64::from(ordinal),
                })
            }
            InlineAssemblyContractError::OrdinalRange { sequence, ordinal, count } => {
                malformed(InterfaceMalformedCause::PositionPastSequence {
                    field: position_field(sequence).into(),
                    position: u64::from(ordinal),
                    count: count as u64,
                })
            }
            InlineAssemblyContractError::OutputAfterNonOutput { operand: index } => {
                malformed(InterfaceMalformedCause::OrderingViolationAt {
                    field: ExecutableTemplateField::InlineAssemblyOutputPosition.into(),
                    index: index as u64,
                })
            }
            InlineAssemblyContractError::TemplateNul { .. } => broken_rule(Rule::InlineAssemblyTemplateNul, None),
            InlineAssemblyContractError::TemplatePlaceholderNumber { .. } => {
                broken_rule(Rule::InlineAssemblyTemplatePlaceholderNumber, None)
            }
            InlineAssemblyContractError::TemplatePlaceholderUnclosed { .. } => {
                broken_rule(Rule::InlineAssemblyTemplatePlaceholderUnclosed, None)
            }
            InlineAssemblyContractError::TemplateOperand { .. } => {
                broken_rule(Rule::InlineAssemblyTemplateOperand, None)
            }
        }
    })
}

const fn constraint_rule(reason: InlineAssemblyConstraintError) -> Rule {
    match reason {
        InlineAssemblyConstraintError::MissingClass => Rule::InlineAssemblyConstraintMissingClass,
        InlineAssemblyConstraintError::ModifierInClass => Rule::InlineAssemblyConstraintModifierInClass,
        InlineAssemblyConstraintError::Nul => Rule::InlineAssemblyConstraintNul,
        InlineAssemblyConstraintError::UnclosedRegister => Rule::InlineAssemblyConstraintUnclosedRegister,
        InlineAssemblyConstraintError::UnopenedRegister => Rule::InlineAssemblyConstraintUnopenedRegister,
        InlineAssemblyConstraintError::EmptyRegister => Rule::InlineAssemblyConstraintEmptyRegister,
        InlineAssemblyConstraintError::BraceInClass => Rule::InlineAssemblyConstraintBraceInClass,
        InlineAssemblyConstraintError::ReservedClassOutput => Rule::InlineAssemblyConstraintReservedClassOutput,
    }
}

const fn position_field(sequence: InlineAssemblyOrdinalSequence) -> ExecutableTemplateField {
    match sequence {
        InlineAssemblyOrdinalSequence::Input => ExecutableTemplateField::InlineAssemblyInputPosition,
        InlineAssemblyOrdinalSequence::RuntimeInput => ExecutableTemplateField::InlineAssemblyRuntimeInputPosition,
        InlineAssemblyOrdinalSequence::Output => ExecutableTemplateField::InlineAssemblyOutputPosition,
    }
}

fn operand_subject(operand: usize) -> Subject {
    Subject::Operand(u32::try_from(operand).expect("an inline assembly operand position is below the operand maximum"))
}

fn type_mismatch(mismatch: InlineAssemblyTypeMismatch) -> ExecutableTemplateDecodeError {
    let (rule, operand) = match mismatch {
        InlineAssemblyTypeMismatch::Input { operand } => (Rule::InlineAssemblyInputType, operand),
        InlineAssemblyTypeMismatch::Output { operand } => (Rule::InlineAssemblyOutputType, operand),
        InlineAssemblyTypeMismatch::Label { operand } => (Rule::InlineAssemblyLabelType, operand),
    };

    broken_rule(rule, Some(operand_subject(operand)))
}

fn decoded_inline_assembly_types(
    contract: InlineAssemblyContract,
    inputs: &[bray_symbols::TypeId],
    outputs: &[bray_symbols::TypeId],
    labels: &[bray_symbols::TypeId],
) -> Result<(), ExecutableTemplateDecodeError> {
    contract.check_operand_types(inputs, outputs, labels).map_err(type_mismatch)
}

fn decoded_inline_assembly_value_types(
    contract: InlineAssemblyContract,
    inputs: &[bray_symbols::TypeId],
    outputs: &[bray_symbols::TypeId],
) -> Result<(), ExecutableTemplateDecodeError> {
    contract.check_value_types(inputs, outputs).map_err(type_mismatch)
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{InlineAssemblyOperand, InlineAssemblyOperandKind, MAX_INLINE_ASSEMBLY_OPERANDS};
    use bray_symbols::{ConstantValueData, ConstantValueKind, IntegerConstant, SemanticValueStore, TypeData};

    use crate::{ExecutableTemplateField, InterfaceConstantValueKind, InterfaceMalformedCause};

    use bray_diagnostics::{DiagnosticExecutableTemplateRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};

    use super::super::super::support::{broken_rule, malformed};

    use super::{
        AssemblyConstantPayload, AssemblyConstantRole, assembly_constant_payload, decoded_inline_assembly_contract,
        decoded_inline_assembly_types, decoded_inline_assembly_value_types, validate_assembly_options,
    };

    #[test]
    fn malformed_package_assembly_constant_roles_are_rejected_before_mir() {
        let text = InterfaceConstantValueKind::String("reg".into());
        let integer = InterfaceConstantValueKind::Integer(IntegerConstant::from_u64(0));
        let boolean = InterfaceConstantValueKind::Boolean(false);

        assert_eq!(
            assembly_constant_payload(AssemblyConstantRole::Text, &text),
            Ok(AssemblyConstantPayload::Text("reg".into()))
        );

        assert_eq!(
            assembly_constant_payload(AssemblyConstantRole::Integer, &integer),
            Ok(AssemblyConstantPayload::Integer(0))
        );

        let text_kind = InterfaceMalformedCause::ExecutableTemplateRule {
            rule: Rule::InlineAssemblyTextConstantKind,
            subject: None,
        };

        let integer_kind = InterfaceMalformedCause::ExecutableTemplateRule {
            rule: Rule::InlineAssemblyIntegerConstantKind,
            subject: None,
        };

        assert_eq!(assembly_constant_payload(AssemblyConstantRole::Text, &integer), Err(text_kind));

        assert_eq!(
            assembly_constant_payload(AssemblyConstantRole::Integer, &text),
            Err(integer_kind)
        );

        assert_eq!(assembly_constant_payload(AssemblyConstantRole::Text, &boolean), Err(text_kind));
    }

    #[test]
    fn malformed_package_assembly_options_are_rejected_before_mir() {
        assert_eq!(validate_assembly_options(0, false), Ok(()));
        assert_eq!(validate_assembly_options(1, true), Ok(()));

        // Pure assembly must produce a normal output.
        assert_eq!(
            validate_assembly_options(1, false),
            Err(malformed(InterfaceMalformedCause::Missing {
                field: ExecutableTemplateField::InlineAssemblyOutput.into(),
            }))
        );

        assert_eq!(
            validate_assembly_options(1 << 3, true),
            Err(malformed(InterfaceMalformedCause::Unsupported {
                field: ExecutableTemplateField::InlineAssemblyUnwindOption.into(),
            }))
        );

        // Bit 4 names no inline assembly option, and the cause reports the whole stored value.
        assert_eq!(
            validate_assembly_options(0x13, true),
            Err(malformed(InterfaceMalformedCause::InvalidDiscriminant {
                field: ExecutableTemplateField::InlineAssemblyOptions.into(),
                actual: 0x13,
            }))
        );
    }

    #[test]
    fn malformed_package_assembly_descriptors_are_rejected_before_mir() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let ty = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test assembly type must intern: {error:?}"));

        let constant = values
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Boolean(false)))
            .unwrap_or_else(|error| panic!("test assembly constant must intern: {error:?}"));

        let input =
            InlineAssemblyOperand::new(InlineAssemblyOperandKind::Input, ty, Some(0), Some(0), None, None, None, 0, 3);

        let mut operands = [None; MAX_INLINE_ASSEMBLY_OPERANDS];

        operands[0] = Some(input);

        let decode = |operands, count, template, constraints| {
            decoded_inline_assembly_contract(
                constant,
                constant,
                constant,
                constant,
                constant,
                operands,
                count,
                template,
                constraints,
            )
        };

        assert!(decode(operands, 1, "use $0", "reg").is_ok());

        assert_eq!(
            decode(operands, 1, "use $1", "reg"),
            Err(broken_rule(Rule::InlineAssemblyTemplateOperand, None))
        );

        let mut reserved_register = operands;

        reserved_register[0] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Input,
            ty,
            Some(0),
            Some(0),
            None,
            None,
            None,
            0,
            1,
        ));

        assert_eq!(
            decode(reserved_register, 1, "", "m"),
            Err(broken_rule(Rule::InlineAssemblyConstraintKind, Some(Subject::Operand(0))))
        );

        let contract = decode(operands, 1, "", "reg")
            .unwrap_or_else(|error| panic!("valid package contract must decode: {error:?}"));

        let mismatched = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("mismatched package type must intern: {error:?}"));

        assert_eq!(
            decoded_inline_assembly_types(contract, &[mismatched], &[], &[]),
            Err(broken_rule(Rule::InlineAssemblyInputType, Some(Subject::Operand(0))))
        );

        let mut mixed = [None; MAX_INLINE_ASSEMBLY_OPERANDS];

        mixed[0] = Some(input);

        mixed[1] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Memory,
            ty,
            Some(1),
            Some(1),
            None,
            None,
            None,
            4,
            1,
        ));

        mixed[2] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Immediate,
            ty,
            Some(2),
            None,
            None,
            Some(constant),
            None,
            6,
            1,
        ));

        mixed[3] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Symbol,
            ty,
            Some(3),
            None,
            None,
            None,
            None,
            8,
            1,
        ));

        mixed[4] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Label,
            ty,
            None,
            None,
            None,
            None,
            None,
            10,
            5,
        ));

        let mixed = decode(mixed, 5, "", "reg,m,i,s,label")
            .unwrap_or_else(|error| panic!("mixed package contract must decode: {error:?}"));

        assert_eq!(decoded_inline_assembly_types(mixed, &[ty, ty], &[], &[ty]), Ok(()));

        assert_eq!(decoded_inline_assembly_value_types(mixed, &[ty, ty], &[]), Ok(()));

        let mut duplicate_runtime = operands;

        duplicate_runtime[1] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Input,
            ty,
            Some(1),
            Some(0),
            None,
            None,
            None,
            4,
            3,
        ));

        assert_eq!(
            decode(duplicate_runtime, 2, "", "reg,reg"),
            Err(malformed(InterfaceMalformedCause::Duplicate {
                field: ExecutableTemplateField::InlineAssemblyRuntimeInputPosition.into(),
                index: 0,
            }))
        );

        let mut runtime_gap = duplicate_runtime;

        runtime_gap[1] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Input,
            ty,
            Some(1),
            Some(2),
            None,
            None,
            None,
            4,
            3,
        ));

        assert_eq!(
            decode(runtime_gap, 2, "", "reg,reg"),
            Err(malformed(InterfaceMalformedCause::PositionPastSequence {
                field: ExecutableTemplateField::InlineAssemblyRuntimeInputPosition.into(),
                position: 2,
                count: 2,
            }))
        );

        assert_eq!(
            decode(operands, 1, "", "reg,reg"),
            Err(malformed(InterfaceMalformedCause::CountMismatch {
                field: ExecutableTemplateField::InlineAssemblyConstraintPartCount.into(),
                expected: 1,
                actual: 2,
            }))
        );

        assert_eq!(
            decode(operands, 1, "use ${0", "reg"),
            Err(broken_rule(Rule::InlineAssemblyTemplatePlaceholderUnclosed, None))
        );
    }
}
