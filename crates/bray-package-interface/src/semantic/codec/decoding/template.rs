use bray_bound_tree::{CheckedTemplateInputId, CheckedTemplateNodeId, CheckedTemplateTemporaryId};
use bray_symbols::{InterfaceSupportEntityId, SymbolOrdinal};

use super::common::{decode_tag, validate_record_count};
use crate::semantic::codec::common::{
    SemanticDecodeContext, map_wire_error, read_count, read_optional_u32, read_symbol_reference,
    read_symbol_references, read_u32,
};
use crate::semantic::codec::record::RecordTable;
use crate::semantic::model::{
    InterfaceCheckedTemplate, InterfaceCheckedTemplateBehavior, InterfaceCheckedTemplateExecution,
    InterfaceCheckedTemplateInput, InterfaceCheckedTemplateInputKind, InterfaceCheckedTemplateNode,
    InterfaceCheckedTemplateOperation, InterfaceCheckedTemplateTemporary, InterfaceConstantTermId,
    InterfaceDeclarationTemplate, InterfaceDependencyContractId, InterfaceImplementationReference,
    InterfaceSemantics, InterfaceTemplateReference, InterfaceTypeId,
};
use crate::wire::WireReader;
use crate::{
    InterfaceLimit, InterfaceValidationError, InterfaceValidationLimits, ValidatedInterfaceSection,
};

pub(super) struct TemplateRecordTables<'bytes> {
    pub(super) checked_templates: RecordTable<'bytes>,
    pub(super) declaration_templates: RecordTable<'bytes>,
}

pub(super) fn decode_template_tables<'bytes>(
    section: ValidatedInterfaceSection<'bytes>,
    context: &mut SemanticDecodeContext,
) -> Result<TemplateRecordTables<'bytes>, InterfaceValidationError> {
    let mut reader = WireReader::new(section.bytes());
    let format_version = read_u32(&mut reader)?;

    if format_version != super::super::DECLARATION_TEMPLATE_FORMAT_VERSION {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Template,
        ));
    }

    let checked_templates = RecordTable::read_from(&mut reader, context, section.tag())?;
    let declaration_templates = RecordTable::read_from(&mut reader, context, section.tag())?;

    validate_record_count(
        section,
        [checked_templates.len(), declaration_templates.len()],
    )?;

    reader.finish().map_err(map_wire_error)?;

    Ok(TemplateRecordTables {
        checked_templates,
        declaration_templates,
    })
}

pub(super) fn decode_templates(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    semantics: &mut InterfaceSemantics,
) -> Result<(), InterfaceValidationError> {
    let tables = decode_template_tables(section, context)?;

    let templates = tables
        .checked_templates
        .decode_all(context, |reader, context| {
            decode_template(reader, limits, context)
        })?;

    let declarations = tables
        .declaration_templates
        .decode_all(context, decode_declaration_template)?;

    semantics.checked_templates = templates.into();
    semantics.declaration_templates = declarations.into();

    Ok(())
}

pub(crate) fn decode_template_payload(
    bytes: &[u8],
    limits: InterfaceValidationLimits,
) -> Result<InterfaceCheckedTemplate, InterfaceValidationError> {
    let mut reader = WireReader::new(bytes);
    let mut context = SemanticDecodeContext::new(limits);
    let template = decode_template(&mut reader, limits, &mut context)?;

    reader.finish().map_err(map_wire_error)?;

    Ok(template)
}

pub(super) fn decode_template(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceCheckedTemplate, InterfaceValidationError> {
    let kind = decode_tag(read_u32(reader)?)?;
    let input_count = read_count(reader, limits, InterfaceLimit::TemplateGraphSize)?;
    let mut graph_size = input_count;
    let mut inputs = context.allocate_items(reader, input_count)?;

    for _ in 0..input_count {
        inputs.push(
            InterfaceCheckedTemplateInput::new(
                decode_input_kind(reader, context)?,
                InterfaceTypeId::new(read_u32(reader)?),
            )
            .with_state_output(read_optional_u32(reader)?.map(CheckedTemplateNodeId::new)),
        );
    }

    let node_count = read_count(reader, limits, InterfaceLimit::TemplateGraphSize)?;

    graph_size = add_graph_count(graph_size, node_count, limits)?;

    let mut nodes = context.allocate_items(reader, node_count)?;

    for _ in 0..node_count {
        let operation = decode_operation(reader, limits, context)?;
        let ty = InterfaceTypeId::new(read_u32(reader)?);
        let raw_bits = reader.read_u8().map_err(map_wire_error)?;

        if raw_bits > 64 {
            return Err(crate::semantic::codec::common::invalid_discriminant(
                crate::InterfaceValidationField::IntegerBitWidth,
                u32::from(raw_bits),
            ));
        }

        let bits = std::num::NonZeroU8::new(raw_bits);

        nodes.push(
            InterfaceCheckedTemplateNode::new(operation, ty).with_unsigned_integer_bits(bits),
        );
    }

    let temporary_count = read_count(reader, limits, InterfaceLimit::TemplateGraphSize)?;

    add_graph_count(graph_size, temporary_count, limits)?;

    let mut temporaries = context.allocate_items(reader, temporary_count)?;

    for _ in 0..temporary_count {
        temporaries.push(InterfaceCheckedTemplateTemporary::new(
            CheckedTemplateNodeId::new(read_u32(reader)?),
            InterfaceTypeId::new(read_u32(reader)?),
        ));
    }

    let result = CheckedTemplateNodeId::new(read_u32(reader)?);

    let constant_eligible = match read_u32(reader)? {
        0 => false,
        1 => true,
        _ => {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }
    };

    let may_unwind = match read_u32(reader)? {
        0 => false,
        1 => true,
        _ => {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }
    };

    let property_count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut properties = context.allocate_items(reader, property_count)?;

    for _ in 0..property_count {
        properties.push(decode_tag(read_u32(reader)?)?);
    }

    let effects = read_symbol_references(reader, limits, context)?;
    let capabilities = read_symbol_references(reader, limits, context)?;
    let trusted_obligations = read_symbol_references(reader, limits, context)?;
    let execution_requirements = read_symbol_references(reader, limits, context)?;
    let lifecycle_count = read_count(reader, limits, InterfaceLimit::RecordCount)?;

    let mut lifecycle_obligations = context.allocate_items(reader, lifecycle_count)?;

    for _ in 0..lifecycle_count {
        lifecycle_obligations.push(decode_tag(read_u32(reader)?)?);
    }

    let dependency_contract = InterfaceDependencyContractId::new(read_u32(reader)?);
    let result_dependencies = InterfaceDependencyContractId::new(read_u32(reader)?);
    let current_run_cancellation = decode_tag(read_u32(reader)?)?;

    let witness_count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut witnesses = context.allocate_items(reader, witness_count)?;

    for _ in 0..witness_count {
        witnesses.push(decode_implementation_reference(reader, context)?);
    }

    let behavior = InterfaceCheckedTemplateBehavior::new(
        effects,
        capabilities,
        trusted_obligations,
        InterfaceCheckedTemplateExecution::new(execution_requirements, current_run_cancellation)
            .with_certification(properties, constant_eligible, may_unwind),
        lifecycle_obligations,
        dependency_contract,
        result_dependencies,
        witnesses,
    );

    Ok(InterfaceCheckedTemplate::new(
        kind,
        inputs,
        nodes,
        temporaries,
        result,
        behavior,
    ))
}

pub(super) fn decode_declaration_template(
    reader: &mut WireReader<'_>,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceDeclarationTemplate, InterfaceValidationError> {
    Ok(InterfaceDeclarationTemplate::new(
        read_symbol_reference(reader, context)?,
        decode_tag(read_u32(reader)?)?,
        SymbolOrdinal::new(read_u32(reader)?),
        InterfaceSupportEntityId::new(read_u32(reader)?),
    ))
}

fn add_graph_count(
    current: usize,
    additional: usize,
    limits: InterfaceValidationLimits,
) -> Result<usize, InterfaceValidationError> {
    let total =
        current
            .checked_add(additional)
            .ok_or(InterfaceValidationError::ResourceLimitExceeded {
                limit: InterfaceLimit::TemplateGraphSize,
                actual: u64::MAX,
                maximum: limits.maximum(InterfaceLimit::TemplateGraphSize),
            })?;

    limits.check(
        InterfaceLimit::TemplateGraphSize,
        u64::try_from(total).unwrap_or(u64::MAX),
    )?;

    Ok(total)
}

fn decode_input_kind(
    reader: &mut WireReader<'_>,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceCheckedTemplateInputKind, InterfaceValidationError> {
    let raw = read_u32(reader)?;

    match raw {
        1 => Ok(InterfaceCheckedTemplateInputKind::GenericType(
            read_symbol_reference(reader, context)?,
        )),
        2 => Ok(InterfaceCheckedTemplateInputKind::GenericConstant(
            read_symbol_reference(reader, context)?,
        )),
        3 => Ok(InterfaceCheckedTemplateInputKind::Receiver),
        4 => Ok(InterfaceCheckedTemplateInputKind::Parameter(
            SymbolOrdinal::new(read_u32(reader)?),
        )),
        5 => Ok(InterfaceCheckedTemplateInputKind::PostconditionResult),
        _ => Err(crate::semantic::codec::invalid_discriminant(
            crate::InterfaceValidationField::Template,
            raw,
        )),
    }
}

// rust-style: allow(function-too-large, reason = "one checked-template wire dispatch keeps every operation tag and its complete payload in one place")
fn decode_operation(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceCheckedTemplateOperation, InterfaceValidationError> {
    let raw = read_u32(reader)?;

    match raw {
        1 => Ok(InterfaceCheckedTemplateOperation::Input(
            CheckedTemplateInputId::new(read_u32(reader)?),
        )),
        2 => Ok(InterfaceCheckedTemplateOperation::Constant {
            term: InterfaceConstantTermId::new(read_u32(reader)?),
            usage: bray_bound_tree::CheckedTemplateConstantUsage::new(
                reader.read_u64().map_err(map_wire_error)?,
                reader.read_u64().map_err(map_wire_error)?,
                reader.read_u64().map_err(map_wire_error)?,
            ),
        }),
        3 => Ok(InterfaceCheckedTemplateOperation::Declaration {
            declaration: decode_template_reference(reader, context)?,
            substitution: read_optional_u32(reader)?
                .map(crate::semantic::model::InterfaceGenericSubstitutionId::new),
        }),
        4 => {
            let callable = decode_template_reference(reader, context)?;
            let substitution = crate::InterfaceGenericSubstitutionId::new(read_u32(reader)?);
            let arguments = read_node_ids(reader, limits, context)?;
            let count = read_count(reader, limits, InterfaceLimit::TemplateGraphSize)?;
            let mut ordinals = context.allocate_items(reader, count)?;

            for _ in 0..count {
                ordinals.push(read_u32(reader)?);
            }

            let state_inputs = match read_u32(reader)? {
                0 => None,
                1 => {
                    let count = read_count(reader, limits, InterfaceLimit::TemplateGraphSize)?;
                    let mut inputs = context.allocate_items(reader, count)?;

                    for _ in 0..count {
                        inputs.push(read_u32(reader)?);
                    }

                    Some(inputs)
                }
                _ => {
                    return Err(crate::semantic::codec::invalid_value(
                        crate::InterfaceValidationField::Template,
                    ));
                }
            };

            let raw = read_u32(reader)?;

            let dispatch = if raw == 0 {
                None
            } else {
                Some(decode_template_dispatch(reader, context, raw)?)
            };

            let count = read_count(reader, limits, InterfaceLimit::TemplateGraphSize)?;
            let mut witnesses = context.allocate_items(reader, count)?;

            for _ in 0..count {
                witnesses.push((
                    decode_implementation_reference(reader, context)?,
                    crate::InterfaceGenericSubstitutionId::new(read_u32(reader)?),
                ));
            }

            let call = InterfaceCheckedTemplateOperation::ordered_call(
                callable,
                substitution,
                arguments,
                ordinals,
                dispatch,
            )
            .with_implementation_witnesses(witnesses);

            Ok(match state_inputs {
                Some(inputs) => call.with_state_inputs(inputs),
                None => call,
            })
        }
        5 => Ok(InterfaceCheckedTemplateOperation::Convert {
            value: CheckedTemplateNodeId::new(read_u32(reader)?),
            target: InterfaceTypeId::new(read_u32(reader)?),
        }),
        6 => Ok(InterfaceCheckedTemplateOperation::tuple(read_node_ids(
            reader, limits, context,
        )?)),
        7 => Ok(InterfaceCheckedTemplateOperation::array(read_node_ids(
            reader, limits, context,
        )?)),
        32 => Ok(InterfaceCheckedTemplateOperation::RepeatedArray {
            value: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        8 => Ok(InterfaceCheckedTemplateOperation::Project {
            subject: CheckedTemplateNodeId::new(read_u32(reader)?),
            member: decode_template_reference(reader, context)?,
        }),
        9 => {
            let condition = CheckedTemplateNodeId::new(read_u32(reader)?);
            let when_true = CheckedTemplateNodeId::new(read_u32(reader)?);
            let when_false = CheckedTemplateNodeId::new(read_u32(reader)?);
            let count = read_count(reader, limits, InterfaceLimit::TemplateGraphSize)?;
            let mut state_outputs = context.allocate_items(reader, count)?;

            for _ in 0..count {
                state_outputs.push((
                    read_optional_u32(reader)?.map(CheckedTemplateNodeId::new),
                    read_optional_u32(reader)?.map(CheckedTemplateNodeId::new),
                ));
            }

            Ok(InterfaceCheckedTemplateOperation::Conditional {
                condition,
                when_true,
                when_false,
                state_outputs: state_outputs.into(),
            })
        }
        10 => Ok(InterfaceCheckedTemplateOperation::ShortCircuit {
            kind: decode_tag(read_u32(reader)?)?,
            left: CheckedTemplateNodeId::new(read_u32(reader)?),
            right: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        11 => Ok(InterfaceCheckedTemplateOperation::Temporary(
            CheckedTemplateTemporaryId::new(read_u32(reader)?),
        )),
        12 => Ok(InterfaceCheckedTemplateOperation::Unary {
            operation: decode_tag(read_u32(reader)?)?,
            operand: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        13 => Ok(InterfaceCheckedTemplateOperation::Binary {
            operation: decode_tag(read_u32(reader)?)?,
            left: CheckedTemplateNodeId::new(read_u32(reader)?),
            right: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        25 => Ok(InterfaceCheckedTemplateOperation::MachineUnary {
            operation: decode_tag(read_u32(reader)?)?,
            operand: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        26 => Ok(InterfaceCheckedTemplateOperation::MachineBinary {
            operation: decode_tag(read_u32(reader)?)?,
            left: CheckedTemplateNodeId::new(read_u32(reader)?),
            right: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        14 => Ok(InterfaceCheckedTemplateOperation::Borrow {
            kind: decode_tag(read_u32(reader)?)?,
            operand: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        15 => Ok(InterfaceCheckedTemplateOperation::Index {
            call: decode_index_call(reader, context)?,
            subject: CheckedTemplateNodeId::new(read_u32(reader)?),
            index: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        16 => Ok(InterfaceCheckedTemplateOperation::Slice {
            call: decode_index_call(reader, context)?,
            subject: CheckedTemplateNodeId::new(read_u32(reader)?),
            lower: read_optional_u32(reader)?.map(CheckedTemplateNodeId::new),
            upper: read_optional_u32(reader)?.map(CheckedTemplateNodeId::new),
        }),
        19 => Ok(InterfaceCheckedTemplateOperation::VariantTest {
            subject: CheckedTemplateNodeId::new(read_u32(reader)?),
            variant: decode_template_reference(reader, context)?,
        }),
        21 => Ok(InterfaceCheckedTemplateOperation::Unreachable),
        23 => Ok(InterfaceCheckedTemplateOperation::ArrayElement {
            subject: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        24 => Ok(InterfaceCheckedTemplateOperation::ArrayTransform {
            subject: CheckedTemplateNodeId::new(read_u32(reader)?),
            element: CheckedTemplateNodeId::new(read_u32(reader)?),
            value: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        30 => Ok(InterfaceCheckedTemplateOperation::LoopValue {
            initial: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        31 => {
            let start = CheckedTemplateNodeId::new(read_u32(reader)?);
            let count = read_count(reader, limits, InterfaceLimit::TemplateGraphSize)?;
            let mut bindings = context.allocate_items(reader, count)?;

            for _ in 0..count {
                bindings.push(CheckedTemplateNodeId::new(read_u32(reader)?));
            }

            let condition = CheckedTemplateNodeId::new(read_u32(reader)?);
            let protocol = read_u32(reader)?;
            let body = CheckedTemplateNodeId::new(read_u32(reader)?);

            let body = match protocol {
                0 => bray_bound_tree::CheckedTemplateLoopBody::Repeat(body),
                1 => bray_bound_tree::CheckedTemplateLoopBody::Return(body),
                raw => {
                    return Err(crate::semantic::codec::invalid_discriminant(
                        crate::InterfaceValidationField::Template,
                        raw,
                    ));
                }
            };

            let mut next = context.allocate_items(reader, count)?;

            for _ in 0..count {
                next.push(CheckedTemplateNodeId::new(read_u32(reader)?));
            }

            let completed = CheckedTemplateNodeId::new(read_u32(reader)?);
            let mut outputs = context.allocate_items(reader, count)?;

            for _ in 0..count {
                outputs.push(CheckedTemplateNodeId::new(read_u32(reader)?));
            }

            Ok(InterfaceCheckedTemplateOperation::Loop {
                start,
                bindings: bindings.into(),
                condition,
                body,
                next: next.into(),
                completed,
                outputs: outputs.into(),
            })
        }
        29 => Ok(InterfaceCheckedTemplateOperation::StateAfter {
            operation: CheckedTemplateNodeId::new(read_u32(reader)?),
            ordinal: read_u32(reader)?,
        }),
        28 => Ok(InterfaceCheckedTemplateOperation::Update {
            subject: CheckedTemplateNodeId::new(read_u32(reader)?),
            base: CheckedTemplateNodeId::new(read_u32(reader)?),
            component: CheckedTemplateNodeId::new(read_u32(reader)?),
            value: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        27 => Ok(InterfaceCheckedTemplateOperation::Snapshot {
            value: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        22 => Ok(InterfaceCheckedTemplateOperation::Sequence {
            before: CheckedTemplateNodeId::new(read_u32(reader)?),
            value: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        20 => Ok(InterfaceCheckedTemplateOperation::NullableValue {
            subject: CheckedTemplateNodeId::new(read_u32(reader)?),
        }),
        18 => Ok(InterfaceCheckedTemplateOperation::TupleElement {
            subject: CheckedTemplateNodeId::new(read_u32(reader)?),
            index: bray_symbols::SymbolOrdinal::new(read_u32(reader)?),
        }),
        17 => {
            let variant = match read_u32(reader)? {
                0 => None,
                1 => Some(decode_template_reference(reader, context)?),
                _ => {
                    return Err(crate::semantic::codec::invalid_value(
                        crate::InterfaceValidationField::Template,
                    ));
                }
            };

            let count = read_count(reader, limits, InterfaceLimit::TemplateGraphSize)?;
            let mut fields = context.allocate_items(reader, count)?;

            for _ in 0..count {
                fields.push(bray_symbols::ConstantField::new(
                    decode_template_reference(reader, context)?,
                    CheckedTemplateNodeId::new(read_u32(reader)?),
                ));
            }

            Ok(InterfaceCheckedTemplateOperation::construct(
                variant, fields,
            ))
        }
        _ => Err(crate::semantic::codec::invalid_discriminant(
            crate::InterfaceValidationField::Template,
            raw,
        )),
    }
}

fn read_node_ids(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Vec<CheckedTemplateNodeId>, InterfaceValidationError> {
    let count = read_count(reader, limits, InterfaceLimit::TemplateGraphSize)?;
    let mut nodes = context.allocate_items(reader, count)?;

    for _ in 0..count {
        nodes.push(CheckedTemplateNodeId::new(read_u32(reader)?));
    }

    Ok(nodes)
}

fn decode_template_reference(
    reader: &mut WireReader<'_>,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceTemplateReference, InterfaceValidationError> {
    let raw = read_u32(reader)?;

    match raw {
        1 => Ok(InterfaceTemplateReference::Symbol(read_symbol_reference(
            reader, context,
        )?)),
        2 => Ok(InterfaceTemplateReference::Support(
            InterfaceSupportEntityId::new(read_u32(reader)?),
        )),
        _ => Err(crate::semantic::codec::invalid_discriminant(
            crate::InterfaceValidationField::Template,
            raw,
        )),
    }
}

fn decode_implementation_reference(
    reader: &mut WireReader<'_>,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceImplementationReference, InterfaceValidationError> {
    let raw = read_u32(reader)?;

    match raw {
        1 => Ok(InterfaceImplementationReference::Symbol(
            read_symbol_reference(reader, context)?,
        )),
        2 => Ok(InterfaceImplementationReference::Support(
            InterfaceSupportEntityId::new(read_u32(reader)?),
        )),
        _ => Err(crate::semantic::codec::invalid_discriminant(
            crate::InterfaceValidationField::Template,
            raw,
        )),
    }
}

fn decode_template_dispatch(
    reader: &mut WireReader<'_>,
    context: &mut SemanticDecodeContext,
    present: u32,
) -> Result<crate::InterfaceCheckedTemplateDispatch, InterfaceValidationError> {
    Ok(match present {
        1 => bray_bound_tree::CheckedTemplateDispatch::Implementation(
            decode_implementation_reference(reader, context)?,
            crate::InterfaceGenericSubstitutionId::new(read_u32(reader)?),
        ),
        2 => bray_bound_tree::CheckedTemplateDispatch::Constraint {
            owner: decode_template_reference(reader, context)?,
            ordinal: SymbolOrdinal::new(read_u32(reader)?),
        },
        3 => bray_bound_tree::CheckedTemplateDispatch::TraitDefault {
            subject: crate::InterfaceTypeId::new(read_u32(reader)?),
            substitution: crate::InterfaceGenericSubstitutionId::new(read_u32(reader)?),
        },
        _ => {
            return Err(crate::semantic::codec::invalid_discriminant(
                crate::InterfaceValidationField::Template,
                present,
            ));
        }
    })
}

fn decode_index_call(
    reader: &mut WireReader<'_>,
    context: &mut SemanticDecodeContext,
) -> Result<
    Option<std::sync::Arc<crate::InterfaceCheckedTemplateIndexCall>>,
    InterfaceValidationError,
> {
    let present = read_u32(reader)?;

    match present {
        0 => Ok(None),
        1 => {
            let callable = decode_template_reference(reader, context)?;
            let substitution = crate::InterfaceGenericSubstitutionId::new(read_u32(reader)?);
            let borrow_kind = decode_tag(read_u32(reader)?)?;
            let present = read_u32(reader)?;

            let dispatch = decode_template_dispatch(reader, context, present)?;

            Ok(Some(std::sync::Arc::new(
                crate::InterfaceCheckedTemplateIndexCall {
                    callable,
                    substitution,
                    borrow_kind,
                    dispatch,
                },
            )))
        }
        _ => Err(crate::semantic::codec::invalid_discriminant(
            crate::InterfaceValidationField::Template,
            present,
        )),
    }
}

#[cfg(test)]
mod tests {
    use bray_symbols::{DependencyRequirement, DependencyRequirementKind, DependencySubject, DependencySubjectRoot};
    use bray_bound_tree::{
        CheckedTemplateInputId, CheckedTemplateKind, CheckedTemplateNodeId,
        CheckedTemplateOperation, CheckedTemplateShortCircuitKind, CheckedTemplateTemporaryId,
    };
    use bray_symbols::{
        CallableParameterDefaultProviderSymbolId, CallableParameterSymbolId, ConstantField,
        ConstantSymbolId, ExternalSymbolKey, FunctionSymbolId, GenericConstParameterSymbolId,
        GenericTypeParameterSymbolId, InterfaceSupportEntityId, LifecycleObligationKind,
        ModuleSymbolId, PackageIdentity, PackageSymbolId, PredicateSymbolId, SemanticValueStore,
        StructSymbolId, SymbolId, SymbolKind, SymbolOrdinal, SynthesizedSymbolRole,
    };

    use super::super::decode_semantics;
    use super::super::test_support::{
        Resolver, interface_surface, key_by_kind as symbol_key, local_by_kind as symbol_reference,
        owned_section_views, owned_sections, record_range,
    };
    use crate::semantic::codec::encode_semantics;
    use crate::test_support::{module_key as test_module_key, named_key};
    use crate::{
        InterfaceCheckedTemplate, InterfaceCheckedTemplateBehavior, InterfaceCheckedTemplateId,
        InterfaceCheckedTemplateInput, InterfaceCheckedTemplateInputKind,
        InterfaceCheckedTemplateNode, InterfaceCheckedTemplateOperation,
        InterfaceCheckedTemplateTemporary, InterfaceConstantTerm, InterfaceConstantValue,
        InterfaceConstantValueId, InterfaceConstantValueKind, InterfaceDeclarationTemplate,
        InterfaceDependencyContract, InterfaceImplementationReference,
        InterfacePredicateDefinition, InterfacePredicateDefinitionState, InterfaceSectionTag,
        InterfaceSemantics, InterfaceSupportEntity, InterfaceSupportImplementation,
        InterfaceTemplateReference, InterfaceType, InterfaceTypeId, InterfaceValidationError,
        InterfaceValidationLimits,
    };

    #[test]
    fn every_declaration_template_kind_round_trips_with_private_support() {
        let (surface, semantics) = template_fixture();

        let limits = InterfaceValidationLimits::default();
        let sections = encode_semantics(&semantics, &surface, limits);

        let Ok(sections) = sections else {
            panic!("valid checked templates must encode");
        };

        let owned = owned_sections(&sections);
        let views = owned_section_views(&owned);
        let decoded = decode_semantics(&views, &surface, limits);

        assert_eq!(decoded, Ok(semantics));
    }

    #[test]
    fn declaration_templates_intern_to_ordinary_checked_templates() {
        let (surface, semantics) = template_fixture();

        let resolver = resolver(&surface);

        let store = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let imported = semantics
            .intern(&store, &resolver)
            .unwrap_or_else(|error| panic!("template interning failed: {error:?}"));

        assert_eq!(imported.declaration_templates().len(), 5);
        assert_eq!(imported.predicate_definitions().len(), 1);

        assert_eq!(
            imported.predicate_definitions()[0].state(),
            InterfacePredicateDefinitionState::Defined
        );

        for template in imported.declaration_templates() {
            assert_eq!(template.kind(), template.template().kind());
            assert_eq!(template.ordinal(), SymbolOrdinal::new(0));

            let behavior = template.template().behavior();

            assert_ne!(
                behavior.dependency_contract(),
                behavior.result_dependencies()
            );

            let result = store.dependency_contract_template_data(behavior.result_dependencies());

            assert!(matches!(
                result.requirements(),
                [bray_symbols::DependencyRequirement::Direct {
                    kind: bray_symbols::DependencyRequirementKind::StorageAlive,
                    ..
                }]
            ));
        }
    }

    #[test]
    fn custom_index_dispatch_payloads_preserve_witness_identity_and_missing_bounds() {
        let (surface, semantics) = operation_fixture();

        let original = &semantics.checked_templates()[0];

        let owner =
            InterfaceTemplateReference::Symbol(symbol_reference(&surface, SymbolKind::Function));

        for dispatch in [
            bray_bound_tree::CheckedTemplateDispatch::Implementation(
                InterfaceImplementationReference::Support(InterfaceSupportEntityId::new(1)),
                crate::InterfaceGenericSubstitutionId::new(0),
            ),
            bray_bound_tree::CheckedTemplateDispatch::Constraint {
                owner: owner.clone(),
                ordinal: SymbolOrdinal::new(7),
            },
            bray_bound_tree::CheckedTemplateDispatch::TraitDefault {
                subject: InterfaceTypeId::new(2),
                substitution: crate::InterfaceGenericSubstitutionId::new(3),
            },
        ] {
            for (lower, upper) in [
                (None, None),
                (Some(CheckedTemplateNodeId::new(1)), None),
                (None, Some(CheckedTemplateNodeId::new(1))),
            ] {
                let mut nodes = original.nodes().to_vec();

                nodes.push(InterfaceCheckedTemplateNode::new(
                    InterfaceCheckedTemplateOperation::Slice {
                        call: Some(std::sync::Arc::new(
                            crate::InterfaceCheckedTemplateIndexCall {
                                callable: owner.clone(),
                                substitution: crate::InterfaceGenericSubstitutionId::new(0),
                                borrow_kind: bray_symbols::BorrowKind::Mutable,
                                dispatch: dispatch.clone(),
                            },
                        )),
                        subject: CheckedTemplateNodeId::new(6),
                        lower,
                        upper,
                    },
                    InterfaceTypeId::new(0),
                ));

                let template = InterfaceCheckedTemplate::new(
                    original.kind(),
                    original.inputs().iter().cloned(),
                    nodes,
                    original.temporaries().iter().cloned(),
                    original.result(),
                    original.behavior().clone(),
                );

                let bytes = crate::semantic::codec::encoding::encode_template_payload(&template);

                assert_eq!(
                    super::decode_template_payload(&bytes, InterfaceValidationLimits::default()),
                    Ok(template)
                );
            }
        }
    }

    #[test]
    fn checked_integer_widths_round_trip_without_changing_declared_types() {
        let (_, semantics) = template_fixture();

        let original = &semantics.checked_templates()[0];

        for raw_bits in 0..=64 {
            let bits = std::num::NonZeroU8::new(raw_bits);

            let template = InterfaceCheckedTemplate::new(
                original.kind(),
                [],
                [InterfaceCheckedTemplateNode::new(
                    InterfaceCheckedTemplateOperation::Unreachable,
                    InterfaceTypeId::new(0),
                )
                .with_unsigned_integer_bits(bits)],
                [],
                CheckedTemplateNodeId::new(0),
                original.behavior().clone(),
            );

            let bytes = crate::semantic::codec::encoding::encode_template_payload(&template);

            assert_eq!(
                super::decode_template_payload(&bytes, InterfaceValidationLimits::default()),
                Ok(template),
            );
        }
    }

    #[test]
    fn decoded_integer_widths_reject_values_outside_the_checked_domain() {
        let (_, semantics) = template_fixture();

        let original = &semantics.checked_templates()[0];

        let template = InterfaceCheckedTemplate::new(
            original.kind(),
            [],
            [InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Unreachable,
                InterfaceTypeId::new(0),
            )],
            [],
            CheckedTemplateNodeId::new(0),
            original.behavior().clone(),
        );

        let mut bytes = crate::semantic::codec::encoding::encode_template_payload(&template);

        // Kind, input count, node count, operation tag and declared type precede the width byte.
        let certificate_offset = 5 * std::mem::size_of::<u32>();

        for invalid in [65, u8::MAX] {
            bytes[certificate_offset] = invalid;

            assert_eq!(
                super::decode_template_payload(&bytes, InterfaceValidationLimits::default()),
                Err(crate::semantic::codec::common::invalid_discriminant(
                    crate::InterfaceValidationField::IntegerBitWidth,
                    u32::from(invalid),
                )),
            );
        }
    }

    #[test]
    fn integer_width_certificates_reject_boolean_inputs_and_constants() {
        let (surface, semantics) = operation_fixture();

        let limits = InterfaceValidationLimits::default();

        assert!(encode_semantics(&semantics, &surface, limits).is_ok());

        for node_index in [0, 1] {
            for bits in [1, 64] {
                let mut malformed = semantics.clone();
                let mut templates = malformed.checked_templates.to_vec();
                let mut nodes = templates[0].nodes().to_vec();
                let node = &nodes[node_index];

                nodes[node_index] =
                    InterfaceCheckedTemplateNode::new(node.operation().clone(), node.ty())
                        .with_unsigned_integer_bits(std::num::NonZeroU8::new(bits));

                let template = &templates[0];

                templates[0] = InterfaceCheckedTemplate::new(
                    template.kind(),
                    template.inputs().iter().cloned(),
                    nodes,
                    template.temporaries().iter().copied(),
                    template.result(),
                    template.behavior().clone(),
                );

                malformed.checked_templates = templates.into();

                assert_eq!(
                    encode_semantics(&malformed, &surface, limits),
                    Err(crate::semantic::codec::invalid_value(
                        crate::InterfaceValidationField::Template,
                    ))
                );
            }
        }
    }

    #[test]
    fn every_checked_template_operation_round_trips() {
        let (surface, semantics) = operation_fixture();

        let limits = InterfaceValidationLimits::default();
        let sections = encode_semantics(&semantics, &surface, limits);

        let Ok(sections) = sections else {
            panic!("valid checked-template operations must encode");
        };

        let owned = owned_sections(&sections);

        assert_eq!(
            decode_semantics(&owned_section_views(&owned), &surface, limits),
            Ok(semantics)
        );

        let (_, semantics) = operation_fixture();

        let resolver = resolver(&surface);

        let store = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let imported = semantics
            .intern(&store, &resolver)
            .unwrap_or_else(|error| panic!("operation interning failed: {error:?}"));

        let [template] = imported.declaration_templates() else {
            panic!("operation fixture must intern one declaration template");
        };

        assert!(matches!(
            template.template().nodes()[13].operation(),
            CheckedTemplateOperation::Borrow {
                kind: bray_symbols::BorrowKind::Shared,
                operand,
            } if *operand == CheckedTemplateNodeId::new(0)
        ));

        assert!(matches!(
            template.template().nodes()[14].operation(),
            CheckedTemplateOperation::Borrow {
                kind: bray_symbols::BorrowKind::Mutable,
                operand,
            } if *operand == CheckedTemplateNodeId::new(0)
        ));
    }

    #[test]
    fn product_template_operation_payload_round_trips_field_identity_and_order() {
        let (_, semantics) = operation_fixture();

        let original = &semantics.checked_templates()[0];

        let template = InterfaceCheckedTemplate::new(
            original.kind(),
            original.inputs().iter().cloned(),
            [
                original.nodes()[0].clone(),
                InterfaceCheckedTemplateNode::new(
                    InterfaceCheckedTemplateOperation::construct(
                        None,
                        [
                            ConstantField::new(
                                InterfaceTemplateReference::Support(InterfaceSupportEntityId::new(
                                    0,
                                )),
                                CheckedTemplateNodeId::new(0),
                            ),
                            ConstantField::new(
                                InterfaceTemplateReference::Support(InterfaceSupportEntityId::new(
                                    1,
                                )),
                                CheckedTemplateNodeId::new(0),
                            ),
                        ],
                    ),
                    InterfaceTypeId::new(0),
                ),
            ],
            original.temporaries().iter().copied(),
            CheckedTemplateNodeId::new(1),
            original.behavior().clone(),
        );

        let bytes = crate::semantic::codec::encoding::encode_template_payload(&template);

        assert_eq!(
            super::decode_template_payload(&bytes, InterfaceValidationLimits::default()),
            Ok(template)
        );
    }

    #[test]
    fn template_validation_rejects_forward_nodes_and_wrong_support_categories() {
        let (surface, semantics) = template_fixture();

        let behavior = InterfaceCheckedTemplateBehavior::new(
            [],
            [],
            [],
            crate::InterfaceCheckedTemplateExecution::new(
                [],
                bray_symbols::CurrentRunCancellation::NotEntered,
            ),
            [],
            crate::InterfaceDependencyContractId::new(0),
            crate::InterfaceDependencyContractId::new(0),
            [],
        );

        let invalid = InterfaceCheckedTemplate::new(
            CheckedTemplateKind::RuntimeDefault,
            [],
            [InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::tuple([CheckedTemplateNodeId::new(0)]),
                InterfaceTypeId::new(0),
            )],
            [],
            CheckedTemplateNodeId::new(0),
            behavior,
        );

        let forward_reference = semantics.clone().with_templates(
            [invalid],
            [InterfaceDeclarationTemplate::new(
                symbol_reference(&surface, SymbolKind::CallableParameterDefaultProvider),
                CheckedTemplateKind::RuntimeDefault,
                SymbolOrdinal::new(0),
                InterfaceSupportEntityId::new(0),
            )],
            [InterfaceSupportEntity::CheckedTemplate(
                InterfaceCheckedTemplateId::new(0),
            )],
        );

        assert_eq!(
            encode_semantics(
                &forward_reference,
                &surface,
                InterfaceValidationLimits::default()
            ),
            Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Template
            ))
        );

        let mut entities = semantics.support_entities().to_vec();

        let InterfaceSupportEntity::CheckedTemplate(template) = entities[2] else {
            panic!("fixture template support entity must be present");
        };

        entities[2] = InterfaceSupportEntity::Declaration(helper_key());
        entities[0] = InterfaceSupportEntity::CheckedTemplate(template);

        let templates = semantics.checked_templates().to_vec();
        let declarations = semantics.declaration_templates().to_vec();

        let wrong_support_category = semantics.with_templates(templates, declarations, entities);

        assert_eq!(
            encode_semantics(
                &wrong_support_category,
                &surface,
                InterfaceValidationLimits::default()
            ),
            Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Support
            ))
        );
    }

    #[test]
    fn template_validation_rejects_invalid_tuple_projections() {
        let (surface, semantics) = operation_fixture();

        let template = &semantics.checked_templates()[0];

        for (subject, index, ty) in [(0, 0, 0), (5, 2, 0), (5, 0, 1)] {
            let mut nodes = template.nodes().to_vec();

            nodes[7] = InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::TupleElement {
                    subject: CheckedTemplateNodeId::new(subject),
                    index: SymbolOrdinal::new(index),
                },
                InterfaceTypeId::new(ty),
            );

            let invalid = InterfaceCheckedTemplate::new(
                template.kind(),
                template.inputs().iter().cloned(),
                nodes,
                template.temporaries().iter().copied(),
                template.result(),
                template.behavior().clone(),
            );

            let semantics = semantics.clone().with_templates(
                [invalid],
                semantics.declaration_templates().iter().cloned(),
                semantics.support_entities().iter().cloned(),
            );

            assert_eq!(
                encode_semantics(&semantics, &surface, InterfaceValidationLimits::default()),
                Err(crate::semantic::codec::invalid_value(
                    crate::InterfaceValidationField::Template
                ))
            );
        }
    }

    #[test]
    fn template_validation_rejects_missing_and_uninitialized_temporaries() {
        let (surface, semantics) = operation_fixture();

        let template = semantics.checked_templates()[0].clone();

        let invalid_semantics = |node_index, operation| {
            let mut nodes = template.nodes().to_vec();

            nodes[node_index] =
                InterfaceCheckedTemplateNode::new(operation, InterfaceTypeId::new(0));

            let invalid_template = InterfaceCheckedTemplate::new(
                template.kind(),
                template.inputs().iter().cloned(),
                nodes,
                template.temporaries().iter().copied(),
                template.result(),
                template.behavior().clone(),
            );

            semantics.clone().with_templates(
                [invalid_template],
                semantics.declaration_templates().iter().cloned(),
                semantics.support_entities().iter().cloned(),
            )
        };

        let missing = invalid_semantics(
            10,
            InterfaceCheckedTemplateOperation::Temporary(CheckedTemplateTemporaryId::new(1)),
        );

        assert_eq!(
            encode_semantics(&missing, &surface, InterfaceValidationLimits::default()),
            Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Discriminant
            ))
        );

        for node in [3, 4] {
            let uninitialized = invalid_semantics(
                node,
                InterfaceCheckedTemplateOperation::Temporary(CheckedTemplateTemporaryId::new(0)),
            );

            assert_eq!(
                encode_semantics(
                    &uninitialized,
                    &surface,
                    InterfaceValidationLimits::default()
                ),
                Err(crate::semantic::codec::invalid_value(
                    crate::InterfaceValidationField::Template
                ))
            );
        }
    }

    #[test]
    fn materialized_temporaries_reuse_earlier_nodes_in_allocation_order() {
        let (surface, semantics) = operation_fixture();

        let template = &semantics.checked_templates()[0];
        let mut nodes = template.nodes().to_vec();

        nodes.push(InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::Temporary(CheckedTemplateTemporaryId::new(1)),
            InterfaceTypeId::new(0),
        ));

        let template = InterfaceCheckedTemplate::new(
            template.kind(),
            template.inputs().iter().cloned(),
            nodes,
            [
                template.temporaries()[0],
                InterfaceCheckedTemplateTemporary::new(
                    CheckedTemplateNodeId::new(0),
                    InterfaceTypeId::new(0),
                ),
            ],
            template.result(),
            template.behavior().clone(),
        );

        let expected = semantics.clone().with_templates(
            [template],
            semantics.declaration_templates().iter().cloned(),
            semantics.support_entities().iter().cloned(),
        );

        let limits = InterfaceValidationLimits::default();

        let sections = encode_semantics(&expected, &surface, limits)
            .expect("later materialization may reuse an earlier checked input");

        let owned = owned_sections(&sections);
        let views = owned_section_views(&owned);

        assert_eq!(decode_semantics(&views, &surface, limits), Ok(expected));
    }

    #[test]
    fn template_decode_rejects_unknown_kinds_and_graph_limit_excess() {
        let (surface, semantics) = template_fixture();

        let limits = InterfaceValidationLimits::default();
        let sections = encode_semantics(&semantics, &surface, limits);

        let Ok(sections) = sections else {
            panic!("valid checked templates must encode");
        };

        let mut owned = owned_sections(&sections);

        let Some((_, _, templates)) = owned
            .iter_mut()
            .find(|(tag, _, _)| *tag == InterfaceSectionTag::DeclarationTemplates)
        else {
            panic!("template section must be encoded");
        };

        let kind = record_range(&templates[4..], 0, 0);
        let kind_start = kind.start + 4;

        templates[kind_start..kind_start + 4].copy_from_slice(&u32::MAX.to_le_bytes());

        assert_eq!(
            decode_semantics(&owned_section_views(&owned), &surface, limits),
            Err(crate::InterfaceValidationError::Malformed {
                context: crate::InterfaceValidationContext::Record {
                    section: crate::InterfaceSectionTag::DeclarationTemplates,
                    index: 0,
                },
                cause: crate::InterfaceMalformedCause::InvalidDiscriminant {
                    field: crate::InterfaceValidationField::Discriminant,
                    actual: u64::from(u32::MAX),
                },
            })
        );

        let constrained = limits.with_template_graph_size(1);

        assert!(matches!(
            encode_semantics(&semantics, &surface, constrained),
            Err(InterfaceValidationError::ResourceLimitExceeded {
                limit: crate::InterfaceLimit::TemplateGraphSize,
                ..
            })
        ));
    }

    #[test]
    fn template_validation_rejects_invalid_owners_and_input_identities() {
        let (surface, semantics) = template_fixture();

        let limits = InterfaceValidationLimits::default();
        let mut declarations = semantics.declaration_templates().to_vec();

        let runtime = declarations
            .iter_mut()
            .find(|declaration| declaration.kind() == CheckedTemplateKind::RuntimeDefault)
            .unwrap_or_else(|| panic!("runtime default template declaration must be present"));

        *runtime = InterfaceDeclarationTemplate::new(
            symbol_reference(&surface, SymbolKind::Module),
            runtime.kind(),
            runtime.ordinal(),
            runtime.entity(),
        );

        declarations.sort();

        let invalid_owner = semantics.clone().with_templates(
            semantics.checked_templates().iter().cloned(),
            declarations,
            semantics.support_entities().iter().cloned(),
        );

        assert_eq!(
            encode_semantics(&invalid_owner, &surface, limits),
            Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Template
            ))
        );

        let mut templates = semantics.checked_templates().to_vec();
        let template = templates[0].clone();
        let input = template.inputs()[0].clone();

        templates[0] = InterfaceCheckedTemplate::new(
            template.kind(),
            [input.clone(), input],
            template.nodes().iter().cloned(),
            template.temporaries().iter().copied(),
            template.result(),
            template.behavior().clone(),
        );

        let duplicate_input = semantics.clone().with_templates(
            templates,
            semantics.declaration_templates().iter().cloned(),
            semantics.support_entities().iter().cloned(),
        );

        assert_eq!(
            encode_semantics(&duplicate_input, &surface, limits),
            Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Template
            ))
        );

        let mut templates = semantics.checked_templates().to_vec();
        let template = templates[0].clone();

        templates[0] = InterfaceCheckedTemplate::new(
            template.kind(),
            [InterfaceCheckedTemplateInput::new(
                InterfaceCheckedTemplateInputKind::GenericType(symbol_reference(
                    &surface,
                    SymbolKind::GenericConstParameter,
                )),
                template.inputs()[0].ty(),
            )],
            template.nodes().iter().cloned(),
            template.temporaries().iter().copied(),
            template.result(),
            template.behavior().clone(),
        );

        let wrong_generic_category = semantics.clone().with_templates(
            templates,
            semantics.declaration_templates().iter().cloned(),
            semantics.support_entities().iter().cloned(),
        );

        assert_eq!(
            encode_semantics(&wrong_generic_category, &surface, limits),
            Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Template
            ))
        );
    }

    #[test]
    fn template_validation_rejects_calls_to_noncallable_declarations() {
        let (surface, semantics) = operation_fixture();

        let mut templates = semantics.checked_templates().to_vec();
        let template = templates[0].clone();
        let mut nodes = template.nodes().to_vec();

        nodes[3] = InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::call(
                InterfaceTemplateReference::Symbol(symbol_reference(
                    &surface,
                    SymbolKind::Constant,
                )),
                crate::InterfaceGenericSubstitutionId::new(0),
                [CheckedTemplateNodeId::new(0), CheckedTemplateNodeId::new(1)],
                None,
            ),
            InterfaceTypeId::new(0),
        );

        templates[0] = InterfaceCheckedTemplate::new(
            template.kind(),
            template.inputs().iter().cloned(),
            nodes,
            template.temporaries().iter().copied(),
            template.result(),
            template.behavior().clone(),
        );

        let invalid = semantics.clone().with_templates(
            templates,
            semantics.declaration_templates().iter().cloned(),
            semantics.support_entities().iter().cloned(),
        );

        assert_eq!(
            encode_semantics(&invalid, &surface, InterfaceValidationLimits::default()),
            Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Template
            ))
        );
    }

    #[test]
    fn template_validation_rejects_invalid_borrows_and_index_selections() {
        let (surface, semantics) = operation_fixture();

        let template = semantics.checked_templates()[0].clone();

        let invalid_semantics = |node_index, node| {
            let mut nodes = template.nodes().to_vec();

            nodes[node_index] = node;

            let invalid_template = InterfaceCheckedTemplate::new(
                template.kind(),
                template.inputs().iter().cloned(),
                nodes,
                template.temporaries().iter().copied(),
                template.result(),
                template.behavior().clone(),
            );

            semantics.clone().with_templates(
                [invalid_template],
                semantics.declaration_templates().iter().cloned(),
                semantics.support_entities().iter().cloned(),
            )
        };

        for (node_index, kind, operand, ty, valid) in [
            (13, bray_symbols::BorrowKind::Shared, 0, 4, false),
            (14, bray_symbols::BorrowKind::Mutable, 5, 4, false),
            (14, bray_symbols::BorrowKind::Mutable, 13, 4, false),
            (14, bray_symbols::BorrowKind::Shared, 13, 3, true),
        ] {
            let candidate = invalid_semantics(
                node_index,
                InterfaceCheckedTemplateNode::new(
                    InterfaceCheckedTemplateOperation::Borrow {
                        kind,
                        operand: CheckedTemplateNodeId::new(operand),
                    },
                    InterfaceTypeId::new(ty),
                ),
            );

            let result =
                encode_semantics(&candidate, &surface, InterfaceValidationLimits::default());

            if valid {
                assert!(result.is_ok(), "shared reborrow must encode: {result:?}");
            } else {
                assert_eq!(
                    result,
                    Err(crate::semantic::codec::invalid_value(
                        crate::InterfaceValidationField::Template
                    ))
                );
            }
        }

        for (operation, ty) in [
            (
                InterfaceCheckedTemplateOperation::Index {
                    call: None,
                    subject: CheckedTemplateNodeId::new(0),
                    index: CheckedTemplateNodeId::new(1),
                },
                InterfaceTypeId::new(0),
            ),
            (
                InterfaceCheckedTemplateOperation::Index {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    index: CheckedTemplateNodeId::new(15),
                },
                InterfaceTypeId::new(0),
            ),
            (
                InterfaceCheckedTemplateOperation::Index {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    index: CheckedTemplateNodeId::new(1),
                },
                InterfaceTypeId::new(2),
            ),
            (
                InterfaceCheckedTemplateOperation::Slice {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    lower: Some(CheckedTemplateNodeId::new(15)),
                    upper: None,
                },
                InterfaceTypeId::new(5),
            ),
            (
                InterfaceCheckedTemplateOperation::Slice {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    lower: None,
                    upper: Some(CheckedTemplateNodeId::new(u32::MAX)),
                },
                InterfaceTypeId::new(5),
            ),
            (
                InterfaceCheckedTemplateOperation::Slice {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    lower: None,
                    upper: None,
                },
                InterfaceTypeId::new(0),
            ),
        ] {
            let invalid = invalid_semantics(15, InterfaceCheckedTemplateNode::new(operation, ty));

            assert_eq!(
                encode_semantics(&invalid, &surface, InterfaceValidationLimits::default()),
                Err(crate::semantic::codec::invalid_value(
                    crate::InterfaceValidationField::Template
                ))
            );
        }

        for dispatch in [
            bray_bound_tree::CheckedTemplateDispatch::Constraint {
                owner: InterfaceTemplateReference::Symbol(symbol_reference(
                    &surface,
                    SymbolKind::Module,
                )),
                ordinal: SymbolOrdinal::new(0),
            },
            bray_bound_tree::CheckedTemplateDispatch::TraitDefault {
                subject: InterfaceTypeId::new(0),
                substitution: crate::InterfaceGenericSubstitutionId::new(0),
            },
            bray_bound_tree::CheckedTemplateDispatch::Implementation(
                InterfaceImplementationReference::Support(InterfaceSupportEntityId::new(0)),
                crate::InterfaceGenericSubstitutionId::new(0),
            ),
        ] {
            let invalid = invalid_semantics(
                15,
                InterfaceCheckedTemplateNode::new(
                    InterfaceCheckedTemplateOperation::Index {
                        subject: CheckedTemplateNodeId::new(6),
                        index: CheckedTemplateNodeId::new(1),
                        call: Some(std::sync::Arc::new(
                            crate::InterfaceCheckedTemplateIndexCall {
                                callable: InterfaceTemplateReference::Symbol(symbol_reference(
                                    &surface,
                                    SymbolKind::Function,
                                )),
                                substitution: crate::InterfaceGenericSubstitutionId::new(0),
                                borrow_kind: bray_symbols::BorrowKind::Shared,
                                dispatch,
                            },
                        )),
                    },
                    InterfaceTypeId::new(0),
                ),
            );

            assert!(
                encode_semantics(&invalid, &surface, InterfaceValidationLimits::default()).is_err()
            );
        }
    }

    #[test]
    fn support_validation_rejects_foreign_and_exported_keys() {
        let (surface, semantics) = template_fixture();

        let limits = InterfaceValidationLimits::default();
        let templates = semantics.checked_templates().to_vec();
        let declarations = semantics.declaration_templates().to_vec();
        let mut entities = semantics.support_entities().to_vec();

        let foreign_package = PackageIdentity::try_new("foreign.templates")
            .unwrap_or_else(|| panic!("foreign test package identity must be valid"));

        let foreign_module = test_module_key(foreign_package, "templates");

        entities[0] = InterfaceSupportEntity::Declaration(named_key(
            foreign_module,
            SymbolKind::Function,
            "helper",
        ));

        let foreign_support = semantics.clone().with_templates(
            templates.clone(),
            declarations.clone(),
            entities.clone(),
        );

        assert_eq!(
            encode_semantics(&foreign_support, &surface, limits),
            Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Support
            ))
        );

        entities[0] =
            InterfaceSupportEntity::Declaration(symbol_key(&surface, SymbolKind::Function));

        let exported_alias = semantics.with_templates(templates, declarations, entities);

        assert_eq!(
            encode_semantics(&exported_alias, &surface, limits),
            Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Support
            ))
        );
    }

    #[test]
    fn template_decode_rejects_impossible_table_counts_before_reserving() {
        let (surface, semantics) = operation_fixture();

        let limits = InterfaceValidationLimits::default();

        let sections = encode_semantics(&semantics, &surface, limits)
            .unwrap_or_else(|error| panic!("valid checked templates must encode: {error:?}"));

        let mut owned = owned_sections(&sections);

        let (_, record_count, templates) = owned
            .iter_mut()
            .find(|(tag, _, _)| *tag == InterfaceSectionTag::DeclarationTemplates)
            .unwrap_or_else(|| panic!("template section must be encoded"));

        templates[4..8].copy_from_slice(&10_000_000_u32.to_le_bytes());
        *record_count = 10_000_001;

        let decoded = decode_semantics(&owned_section_views(&owned), &surface, limits);

        assert!(matches!(
            decoded,
            Err(InterfaceValidationError::Truncated { .. })
        ));
    }

    fn template_fixture() -> (crate::PackageInterfaceSurface, InterfaceSemantics) {
        let surface = template_surface();
        let semantics = template_semantics(&surface);

        (surface, semantics)
    }

    fn template_semantics(surface: &crate::PackageInterfaceSurface) -> InterfaceSemantics {
        let kinds = [
            CheckedTemplateKind::RuntimeDefault,
            CheckedTemplateKind::ConstantDefinition,
            CheckedTemplateKind::PredicateDefinition,
            CheckedTemplateKind::GenericConstraint,
            CheckedTemplateKind::CallableContract,
        ];

        let generic_type = symbol_reference(surface, SymbolKind::GenericTypeParameter);
        let generic_constant = symbol_reference(surface, SymbolKind::GenericConstParameter);

        let owners = [
            symbol_reference(surface, SymbolKind::CallableParameterDefaultProvider),
            symbol_reference(surface, SymbolKind::Constant),
            symbol_reference(surface, SymbolKind::Predicate),
            symbol_reference(surface, SymbolKind::Struct),
            symbol_reference(surface, SymbolKind::Function),
        ];

        let templates = kinds.into_iter().enumerate().map(|(index, kind)| {
            let input_kind = match index {
                0 => InterfaceCheckedTemplateInputKind::GenericType(generic_type.clone()),
                1 => InterfaceCheckedTemplateInputKind::GenericConstant(generic_constant.clone()),
                2 => InterfaceCheckedTemplateInputKind::Receiver,
                3 => InterfaceCheckedTemplateInputKind::Parameter(SymbolOrdinal::new(0)),
                _ => InterfaceCheckedTemplateInputKind::PostconditionResult,
            };

            let operation = if index == 0 {
                InterfaceCheckedTemplateOperation::Declaration {
                    declaration: InterfaceTemplateReference::Support(
                        InterfaceSupportEntityId::new(0),
                    ),
                    substitution: None,
                }
            } else {
                InterfaceCheckedTemplateOperation::Input(CheckedTemplateInputId::new(0))
            };

            let witnesses = (index == 1).then_some(InterfaceImplementationReference::Support(
                InterfaceSupportEntityId::new(1),
            ));

            let behavior = InterfaceCheckedTemplateBehavior::new(
                [],
                [],
                [],
                crate::InterfaceCheckedTemplateExecution::new(
                    [],
                    bray_symbols::CurrentRunCancellation::NotEntered,
                ),
                [],
                crate::InterfaceDependencyContractId::new(0),
                crate::InterfaceDependencyContractId::new(1),
                witnesses,
            );

            InterfaceCheckedTemplate::new(
                kind,
                [InterfaceCheckedTemplateInput::new(
                    input_kind,
                    InterfaceTypeId::new(0),
                )],
                [InterfaceCheckedTemplateNode::new(
                    operation,
                    InterfaceTypeId::new(0),
                )],
                [],
                CheckedTemplateNodeId::new(0),
                behavior,
            )
        });

        let mut declarations: Vec<_> = kinds
            .into_iter()
            .enumerate()
            .map(|(index, kind)| {
                InterfaceDeclarationTemplate::new(
                    owners[index].clone(),
                    kind,
                    SymbolOrdinal::new(0),
                    InterfaceSupportEntityId::new(index_u32(index + 2)),
                )
            })
            .collect();

        declarations.sort();

        let template_entities = (0..kinds.len()).map(|index| {
            InterfaceSupportEntity::CheckedTemplate(InterfaceCheckedTemplateId::new(index_u32(
                index,
            )))
        });

        let support = [
            InterfaceSupportEntity::Declaration(helper_key()),
            InterfaceSupportEntity::Implementation(InterfaceSupportImplementation::new(
                implementation_key(),
                InterfaceTypeId::new(0),
                None,
            )),
        ]
        .into_iter()
        .chain(template_entities);

        InterfaceSemantics::new()
            .with_values(
                [
                    InterfaceDependencyContract::new([]),
                    InterfaceDependencyContract::new([DependencyRequirement::direct(
                        DependencySubject::new(
                            DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)),
                            [],
                        ),
                        DependencyRequirementKind::StorageAlive,
                    )]),
                ],
                [InterfaceType::TypeParameter(generic_type.clone())],
                [],
                [],
            )
            .with_declarations(
                [],
                [],
                [],
                [InterfacePredicateDefinition::new(
                    symbol_reference(surface, SymbolKind::Predicate),
                    InterfacePredicateDefinitionState::Defined,
                    bray_symbols::PredicateDomain::Value,
                )],
            )
            .with_templates(templates, declarations, support)
    }

    #[test]
    fn template_validation_rejects_array_elements_outside_their_transform() {
        let (surface, semantics) = operation_fixture();

        let template = &semantics.checked_templates[0];
        let mut nodes = template.nodes().to_vec();
        let result = template.result();

        nodes[usize::try_from(result.raw())
            .expect("fixture value must fit the requested representation")] =
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::ArrayElement {
                    subject: CheckedTemplateNodeId::new(6),
                },
                InterfaceTypeId::new(0),
            );

        let replacement = InterfaceCheckedTemplate::new(
            template.kind(),
            template.inputs().iter().cloned(),
            nodes,
            template.temporaries().iter().copied(),
            result,
            template.behavior().clone(),
        );

        let mut invalid = semantics;

        invalid.checked_templates = vec![replacement].into();

        assert_eq!(
            encode_semantics(&invalid, &surface, InterfaceValidationLimits::default()),
            Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Template
            )),
        );
    }

    fn operation_fixture() -> (crate::PackageInterfaceSurface, InterfaceSemantics) {
        let surface = template_surface();
        let semantics = operation_semantics(&surface);

        (surface, semantics)
    }

    fn operation_semantics(surface: &crate::PackageInterfaceSurface) -> InterfaceSemantics {
        let boolean_key = bray_symbols::SymbolKey::compiler_known_declaration(
            bray_compiler_known::CompilerKnownDeclarationKey::try_new("Bool")
                .expect("fixture compiler known declaration key must be valid"),
            SymbolKind::Struct,
        )
        .expect("fixture `bray_symbols::SymbolKey::compiler_known_declaration` call must succeed");

        let boolean = crate::InterfaceSymbolReference::CompilerKnown(
            crate::CompilerKnownSymbolReference::try_new(boolean_key)
                .expect("fixture compiler known symbol reference must be valid"),
        );

        let declaration = InterfaceTemplateReference::Support(InterfaceSupportEntityId::new(0));

        let callable =
            InterfaceTemplateReference::Symbol(symbol_reference(surface, SymbolKind::Function));

        let implementation =
            InterfaceImplementationReference::Support(InterfaceSupportEntityId::new(1));

        let mut nodes = vec![
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Input(CheckedTemplateInputId::new(0)),
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Constant {
                    term: crate::InterfaceConstantTermId::new(0),
                    usage: bray_bound_tree::CheckedTemplateConstantUsage::new(2, 3, 4),
                },
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Declaration {
                    declaration: declaration.clone(),
                    substitution: None,
                },
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::call(
                    callable,
                    crate::InterfaceGenericSubstitutionId::new(0),
                    [CheckedTemplateNodeId::new(0), CheckedTemplateNodeId::new(1)],
                    None,
                ),
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Convert {
                    value: CheckedTemplateNodeId::new(3),
                    target: InterfaceTypeId::new(0),
                },
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::tuple([
                    CheckedTemplateNodeId::new(0),
                    CheckedTemplateNodeId::new(1),
                ]),
                InterfaceTypeId::new(1),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::array([
                    CheckedTemplateNodeId::new(0),
                    CheckedTemplateNodeId::new(1),
                ]),
                InterfaceTypeId::new(2),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Project {
                    subject: CheckedTemplateNodeId::new(2),
                    member: declaration,
                },
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Conditional {
                    condition: CheckedTemplateNodeId::new(0),
                    when_true: CheckedTemplateNodeId::new(4),
                    when_false: CheckedTemplateNodeId::new(7),
                    state_outputs: Default::default(),
                },
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::ShortCircuit {
                    kind: CheckedTemplateShortCircuitKind::And,
                    left: CheckedTemplateNodeId::new(4),
                    right: CheckedTemplateNodeId::new(7),
                },
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Temporary(CheckedTemplateTemporaryId::new(0)),
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Unary {
                    operation: bray_symbols::ConstantUnaryOperation::Identity,
                    operand: CheckedTemplateNodeId::new(0),
                },
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Binary {
                    operation: bray_symbols::ConstantBinaryOperation::Equal,
                    left: CheckedTemplateNodeId::new(0),
                    right: CheckedTemplateNodeId::new(1),
                },
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Borrow {
                    kind: bray_symbols::BorrowKind::Shared,
                    operand: CheckedTemplateNodeId::new(0),
                },
                InterfaceTypeId::new(3),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Borrow {
                    kind: bray_symbols::BorrowKind::Mutable,
                    operand: CheckedTemplateNodeId::new(0),
                },
                InterfaceTypeId::new(4),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Index {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    index: CheckedTemplateNodeId::new(1),
                },
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Slice {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    lower: None,
                    upper: None,
                },
                InterfaceTypeId::new(5),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Slice {
                    call: None,
                    subject: CheckedTemplateNodeId::new(16),
                    lower: Some(CheckedTemplateNodeId::new(1)),
                    upper: Some(CheckedTemplateNodeId::new(1)),
                },
                InterfaceTypeId::new(5),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::TupleElement {
                    subject: CheckedTemplateNodeId::new(5),
                    index: SymbolOrdinal::new(1),
                },
                InterfaceTypeId::new(0),
            ),
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Sequence {
                    before: CheckedTemplateNodeId::new(4),
                    value: CheckedTemplateNodeId::new(1),
                },
                InterfaceTypeId::new(0),
            ),
        ];

        let element = CheckedTemplateNodeId::new(
            u32::try_from(nodes.len())
                .expect("fixture value must fit the requested representation"),
        );

        nodes.push(InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::ArrayElement {
                subject: CheckedTemplateNodeId::new(6),
            },
            InterfaceTypeId::new(0),
        ));

        let value = CheckedTemplateNodeId::new(
            u32::try_from(nodes.len())
                .expect("fixture value must fit the requested representation"),
        );

        nodes.push(InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::Convert {
                value: element,
                target: InterfaceTypeId::new(0),
            },
            InterfaceTypeId::new(0),
        ));

        nodes.push(InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::MachineUnary {
                operation: bray_symbols::ConstantUnaryOperation::Identity,
                operand: CheckedTemplateNodeId::new(0),
            },
            InterfaceTypeId::new(0),
        ));

        nodes.push(InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::MachineBinary {
                operation: bray_symbols::ConstantBinaryOperation::Equal,
                left: CheckedTemplateNodeId::new(0),
                right: CheckedTemplateNodeId::new(0),
            },
            InterfaceTypeId::new(0),
        ));

        nodes.push(InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::ArrayTransform {
                subject: CheckedTemplateNodeId::new(6),
                element,
                value,
            },
            InterfaceTypeId::new(2),
        ));

        nodes.push(InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::RepeatedArray {
                value: CheckedTemplateNodeId::new(0),
            },
            InterfaceTypeId::new(2),
        ));

        let behavior = InterfaceCheckedTemplateBehavior::new(
            [symbol_reference(surface, SymbolKind::Function)],
            [symbol_reference(surface, SymbolKind::Function)],
            [symbol_reference(surface, SymbolKind::Function)],
            crate::InterfaceCheckedTemplateExecution::new(
                [symbol_reference(surface, SymbolKind::Function)],
                bray_symbols::CurrentRunCancellation::MayEnter,
            ),
            [LifecycleObligationKind::Joining],
            crate::InterfaceDependencyContractId::new(0),
            crate::InterfaceDependencyContractId::new(0),
            [implementation],
        );

        let template = InterfaceCheckedTemplate::new(
            CheckedTemplateKind::RuntimeDefault,
            [InterfaceCheckedTemplateInput::new(
                InterfaceCheckedTemplateInputKind::Receiver,
                InterfaceTypeId::new(0),
            )],
            nodes,
            [InterfaceCheckedTemplateTemporary::new(
                CheckedTemplateNodeId::new(4),
                InterfaceTypeId::new(0),
            )],
            CheckedTemplateNodeId::new(14),
            behavior,
        );

        let types = [
            InterfaceType::Named {
                definition: boolean.clone(),
                substitution: crate::InterfaceGenericSubstitutionId::new(1),
            },
            InterfaceType::Tuple([InterfaceTypeId::new(0), InterfaceTypeId::new(0)].into()),
            InterfaceType::Array {
                element: InterfaceTypeId::new(0),
                length: crate::InterfaceConstantTermId::new(1),
            },
            InterfaceType::Borrow {
                kind: bray_symbols::BorrowKind::Shared,
                target: InterfaceTypeId::new(0),
            },
            InterfaceType::Borrow {
                kind: bray_symbols::BorrowKind::Mutable,
                target: InterfaceTypeId::new(0),
            },
            InterfaceType::Slice(InterfaceTypeId::new(0)),
        ];

        let support = [
            InterfaceSupportEntity::Declaration(helper_key()),
            InterfaceSupportEntity::Implementation(InterfaceSupportImplementation::new(
                implementation_key(),
                InterfaceTypeId::new(0),
                None,
            )),
            InterfaceSupportEntity::CheckedTemplate(InterfaceCheckedTemplateId::new(0)),
        ];

        InterfaceSemantics::new()
            .with_applications(
                [
                    crate::InterfaceGenericSubstitution::new(
                        symbol_reference(surface, SymbolKind::Function),
                        [],
                    ),
                    crate::InterfaceGenericSubstitution::new(boolean, []),
                ],
                [],
                [],
                [],
            )
            .with_values(
                [InterfaceDependencyContract::new([])],
                types,
                [InterfaceConstantValue::new(
                    InterfaceTypeId::new(0),
                    InterfaceConstantValueKind::Boolean(false),
                )],
                [
                    InterfaceConstantTerm::Value(InterfaceConstantValueId::new(0)),
                    InterfaceConstantTerm::IntegerLiteral {
                        ty: bray_symbols::TargetSizedIntegerType::Usize,
                        value: bray_symbols::IntegerConstant::new(
                            bray_symbols::IntegerSign::NonNegative,
                            [2],
                        ),
                    },
                ],
            )
            .with_templates(
                [template],
                [InterfaceDeclarationTemplate::new(
                    symbol_reference(surface, SymbolKind::CallableParameterDefaultProvider),
                    CheckedTemplateKind::RuntimeDefault,
                    SymbolOrdinal::new(0),
                    InterfaceSupportEntityId::new(2),
                )],
                support,
            )
    }

    fn template_surface() -> crate::PackageInterfaceSurface {
        let module = test_module_key(package_identity(), "templates");
        let function = named_key(module.clone(), SymbolKind::Function, "run");
        let structure = named_key(module.clone(), SymbolKind::Struct, "record");

        let parameter = ExternalSymbolKey::ordinal(
            function.clone(),
            SymbolKind::CallableParameter,
            SymbolOrdinal::new(0),
        )
        .unwrap_or_else(|| panic!("test runtime default parameter key must be valid"));

        let runtime_provider = ExternalSymbolKey::synthesized(
            parameter.clone(),
            SynthesizedSymbolRole::CallableParameterDefaultProvider,
            None,
        )
        .unwrap_or_else(|| panic!("test runtime default provider key must be valid"));

        let generic_type = ExternalSymbolKey::ordinal(
            structure.clone(),
            SymbolKind::GenericTypeParameter,
            SymbolOrdinal::new(0),
        )
        .unwrap_or_else(|| panic!("test generic type parameter key must be valid"));

        let generic_constant = ExternalSymbolKey::ordinal(
            structure.clone(),
            SymbolKind::GenericConstParameter,
            SymbolOrdinal::new(1),
        )
        .unwrap_or_else(|| panic!("test generic constant parameter key must be valid"));

        let symbols = [
            function,
            structure,
            parameter,
            runtime_provider,
            generic_type,
            generic_constant,
            named_key(module.clone(), SymbolKind::Constant, "answer"),
            named_key(module, SymbolKind::Predicate, "valid"),
        ];

        interface_surface(package_identity(), symbols, [])
    }

    fn resolver(surface: &crate::PackageInterfaceSurface) -> Resolver {
        let keys = surface
            .symbols()
            .symbols()
            .iter()
            .map(|identity| identity.key().clone())
            .collect();

        let symbols = surface
            .symbols()
            .symbols()
            .iter()
            .map(|identity| {
                let id = SymbolId::new(identity.id().raw());

                match identity.kind() {
                    SymbolKind::Package => PackageSymbolId::from_symbol_id(id).into(),
                    SymbolKind::Module => ModuleSymbolId::from_symbol_id(id).into(),
                    SymbolKind::Function => FunctionSymbolId::from_symbol_id(id).into(),
                    SymbolKind::Struct => StructSymbolId::from_symbol_id(id).into(),
                    SymbolKind::CallableParameter => {
                        CallableParameterSymbolId::from_symbol_id(id).into()
                    }
                    SymbolKind::CallableParameterDefaultProvider => {
                        CallableParameterDefaultProviderSymbolId::from_symbol_id(id).into()
                    }
                    SymbolKind::GenericTypeParameter => {
                        GenericTypeParameterSymbolId::from_symbol_id(id).into()
                    }
                    SymbolKind::GenericConstParameter => {
                        GenericConstParameterSymbolId::from_symbol_id(id).into()
                    }
                    SymbolKind::Constant => ConstantSymbolId::from_symbol_id(id).into(),
                    SymbolKind::Predicate => PredicateSymbolId::from_symbol_id(id).into(),
                    kind => panic!("unexpected test symbol kind: {kind:?}"),
                }
            })
            .collect();

        let boolean_key = bray_symbols::SymbolKey::compiler_known_declaration(
            bray_compiler_known::CompilerKnownDeclarationKey::try_new("Bool")
                .expect("fixture compiler known declaration key must be valid"),
            SymbolKind::Struct,
        )
        .expect("fixture `bray_symbols::SymbolKey::compiler_known_declaration` call must succeed");

        Resolver::new(symbols, keys).with_compiler_known(
            boolean_key,
            StructSymbolId::from_symbol_id(SymbolId::new(10_000)).into(),
        )
    }

    fn helper_key() -> ExternalSymbolKey {
        named_key(
            test_module_key(package_identity(), "templates"),
            SymbolKind::Function,
            "helper",
        )
    }

    fn implementation_key() -> ExternalSymbolKey {
        let Some(key) = ExternalSymbolKey::ordinal(
            test_module_key(package_identity(), "templates"),
            SymbolKind::InherentImplementation,
            SymbolOrdinal::new(0),
        ) else {
            panic!("implementation support key must be valid");
        };

        key
    }

    fn package_identity() -> PackageIdentity {
        PackageIdentity::try_new("example.templates")
            .unwrap_or_else(|| panic!("test package identity must be valid"))
    }

    fn index_u32(index: usize) -> u32 {
        match u32::try_from(index) {
            Ok(index) => index,
            Err(_) => panic!("small test index must fit in u32"),
        }
    }
}
