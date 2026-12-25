use super::common::validate_record_count;
use crate::semantic::codec::common::{SemanticDecodeContext, map_wire_error, read_u32};
use crate::semantic::codec::record::RecordTable;
use crate::semantic::codec::traversal::decode_value;
use crate::semantic::model::{InterfaceCheckedTemplate, InterfaceSemantics};
use crate::wire::WireReader;
use crate::{InterfaceValidationError, InterfaceValidationLimits, ValidatedInterfaceSection};

pub(super) fn decode_template_table<'bytes>(
    section: ValidatedInterfaceSection<'bytes>,
    context: &mut SemanticDecodeContext,
) -> Result<RecordTable<'bytes>, InterfaceValidationError> {
    let mut reader = WireReader::new(section.bytes());
    let format_version = read_u32(&mut reader, crate::InterfaceValidationField::FormatRevision)?;

    if format_version != super::super::DECLARATION_TEMPLATE_FORMAT_VERSION {
        return Err(crate::semantic::codec::malformed(
            crate::InterfaceMalformedCause::ValueMismatch {
                field: crate::InterfaceValidationField::FormatRevision,
                expected: u64::from(super::super::DECLARATION_TEMPLATE_FORMAT_VERSION),
                actual: u64::from(format_version),
            },
        ));
    }

    let templates = RecordTable::read_from(&mut reader, context, section.tag())?;

    validate_record_count(section, [templates.len()])?;
    reader.finish().map_err(map_wire_error)?;

    Ok(templates)
}

pub(super) fn decode_templates(
    section: ValidatedInterfaceSection<'_>,
    context: &mut SemanticDecodeContext,
    semantics: &mut InterfaceSemantics,
) -> Result<(), InterfaceValidationError> {
    semantics.declaration_templates = decode_template_table(section, context)?
        .decode_all(context, decode_value)?
        .into();

    Ok(())
}

pub(crate) fn decode_template_payload(
    bytes: &[u8],
    limits: InterfaceValidationLimits,
) -> Result<InterfaceCheckedTemplate, InterfaceValidationError> {
    let mut reader = WireReader::new(bytes);
    let mut context = SemanticDecodeContext::new(limits);
    let template = decode_value(&mut reader, &mut context)?;

    reader.finish().map_err(map_wire_error)?;

    Ok(template)
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{
        CheckedTemplateDispatch, CheckedTemplateExecution, CheckedTemplateExecutionRequirement,
        CheckedTemplateIndexCall, CheckedTemplateInput, CheckedTemplateInputId, CheckedTemplateKind,
        CheckedTemplateNodeId, CheckedTemplateOperation, CheckedTemplateShortCircuitKind, CheckedTemplateTemporary,
        CheckedTemplateTemporaryId,
    };
    use bray_diagnostics::{DiagnosticInterfaceSemanticSubject as Subject, DiagnosticInterfaceTemplateRule as Rule};
    use bray_symbols::{
        CallableParameterDefaultProviderSymbolId, CallableParameterSymbolId, ConstantSymbolId, ExternalSymbolKey,
        FunctionSymbolId, GenericConstParameterSymbolId, GenericTypeParameterSymbolId, InherentImplementationSymbolId,
        ModuleSymbolId, PackageIdentity, PackageSymbolId, PredicateDefinitionState, PredicateSemanticSummary,
        PredicateSignatureTemplate, PredicateSymbolId, SemanticValueStore, StructSymbolId, SymbolId, SymbolKind,
        SymbolOrdinal, SynthesizedSymbolRole,
    };

    use super::super::decode_semantics;
    use super::super::test_support::{
        Resolver, interface_surface, local_by_kind as symbol_reference, owned_section_views, owned_sections,
        record_range,
    };
    use crate::semantic::codec::encode_semantics;
    use crate::test_support::{module_key as test_module_key, named_key};
    use crate::{
        InterfaceCheckedTemplate, InterfaceCheckedTemplateBehavior, InterfaceCheckedTemplateInputKind,
        InterfaceCheckedTemplateNode, InterfaceCheckedTemplateOperation, InterfaceConstantTerm, InterfaceConstantValue,
        InterfaceConstantValueId, InterfaceConstantValueKind, InterfaceDeclarationTemplate,
        InterfacePredicateDefinition, InterfaceSectionTag, InterfaceSemantics, InterfaceType, InterfaceTypeId,
        InterfaceValidationError, InterfaceValidationLimits,
    };

    #[test]
    fn every_declaration_template_kind_round_trips() {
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

        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let imported = semantics
            .intern(&store, &resolver, &std::collections::BTreeSet::new())
            .unwrap_or_else(|error| panic!("template interning failed: {error:?}"));

        assert_eq!(imported.declaration_templates().len(), 5);
        assert_eq!(imported.predicate_definitions().len(), 1);

        assert!(matches!(
            imported.predicate_definitions()[0].state(),
            PredicateDefinitionState::Defined(_)
        ));

        for template in imported.declaration_templates() {
            assert_eq!(template.kind(), template.template().kind());
            assert_eq!(template.ordinal(), SymbolOrdinal::new(0));
        }
    }

    #[test]
    fn custom_index_dispatch_payloads_preserve_witness_identity_and_missing_bounds() {
        let (surface, semantics) = operation_fixture();

        let original = first_template(&semantics);

        let owner = symbol_reference(&surface, SymbolKind::Function);

        for dispatch in [
            CheckedTemplateDispatch::Implementation(
                symbol_reference(&surface, SymbolKind::InherentImplementation),
                crate::InterfaceGenericSubstitutionId::new(0),
            ),
            CheckedTemplateDispatch::Requirement((InterfaceTypeId::new(2), crate::InterfaceTraitApplicationId::new(3))),
        ] {
            for (lower, upper) in [
                (None, None),
                (Some(CheckedTemplateNodeId::new(1)), None),
                (None, Some(CheckedTemplateNodeId::new(1))),
            ] {
                let mut nodes = original.nodes().to_vec();

                nodes.push(InterfaceCheckedTemplateNode::new(
                    InterfaceCheckedTemplateOperation::Slice {
                        call: Some(std::sync::Arc::new(CheckedTemplateIndexCall {
                            callable: owner.clone(),
                            substitution: crate::InterfaceGenericSubstitutionId::new(0),
                            borrow_kind: bray_symbols::BorrowKind::Mutable,
                            dispatch: dispatch.clone(),
                        })),
                        subject: CheckedTemplateNodeId::new(6),
                        lower,
                        upper,
                    },
                    InterfaceTypeId::new(0),
                ));

                let template = InterfaceCheckedTemplate::from_checked_parts(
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

        let original = first_template(&semantics);

        for raw_bits in 0..=64 {
            let bits = std::num::NonZeroU8::new(raw_bits);

            let template = InterfaceCheckedTemplate::from_checked_parts(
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

        let original = first_template(&semantics);

        let template = InterfaceCheckedTemplate::from_checked_parts(
            original.kind(),
            [],
            [InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Unreachable,
                InterfaceTypeId::new(0),
            )
            .with_unsigned_integer_bits(std::num::NonZeroU8::new(64))],
            [],
            CheckedTemplateNodeId::new(0),
            original.behavior().clone(),
        );

        let mut bytes = crate::semantic::codec::encoding::encode_template_payload(&template);

        // Kind, input count, node count and the presence word precede the width.
        let certificate_offset = 4 * std::mem::size_of::<u32>();

        for invalid in [65, u8::MAX] {
            bytes[certificate_offset] = invalid;

            assert_eq!(
                super::decode_template_payload(&bytes, InterfaceValidationLimits::default()),
                Err(crate::semantic::codec::common::invalid_semantic_value(
                    crate::InterfaceValidationField::Template,
                    bray_diagnostics::DiagnosticSemanticValueDefect::TemplateIntegerWidth,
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
                let template = first_template(&semantics);
                let mut nodes = template.nodes().to_vec();
                let node = &nodes[node_index];
                let ty = node.ty();

                nodes[node_index] = InterfaceCheckedTemplateNode::new(node.operation().clone(), ty)
                    .with_unsigned_integer_bits(std::num::NonZeroU8::new(bits));

                let replacement = InterfaceCheckedTemplate::from_checked_parts(
                    template.kind(),
                    template.inputs().iter().cloned(),
                    nodes,
                    template.temporaries().iter().copied(),
                    template.result(),
                    template.behavior().clone(),
                );

                let malformed = with_first_template(&semantics, replacement);

                assert_eq!(
                    encode_semantics(&malformed, &surface, limits),
                    Err(template_rule(Rule::UnsignedWidthType, Some(Subject::Type(ty.raw()))))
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

        assert_eq!(decode_semantics(&owned_section_views(&owned), &surface, limits), Ok(semantics));

        let (_, semantics) = operation_fixture();

        let resolver = resolver(&surface);

        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let imported = semantics
            .intern(&store, &resolver, &std::collections::BTreeSet::new())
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
        let (surface, semantics) = operation_fixture();

        let original = first_template(&semantics);

        let template = InterfaceCheckedTemplate::from_checked_parts(
            original.kind(),
            original.inputs().iter().cloned(),
            [
                original.nodes()[0].clone(),
                InterfaceCheckedTemplateNode::new(
                    InterfaceCheckedTemplateOperation::construct(
                        None,
                        [
                            (symbol_reference(&surface, SymbolKind::Function), CheckedTemplateNodeId::new(0)),
                            (symbol_reference(&surface, SymbolKind::Constant), CheckedTemplateNodeId::new(0)),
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
    fn template_validation_rejects_forward_nodes() {
        let (surface, semantics) = template_fixture();

        let behavior = InterfaceCheckedTemplateBehavior::new(CheckedTemplateExecution::new([]), []);

        let invalid = InterfaceCheckedTemplate::from_checked_parts(
            first_template(&semantics).kind(),
            [],
            [InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::tuple([CheckedTemplateNodeId::new(0)]),
                InterfaceTypeId::new(0),
            )],
            [],
            CheckedTemplateNodeId::new(0),
            behavior,
        );

        let forward_reference = with_first_template(&semantics, invalid);

        assert_eq!(
            encode_semantics(&forward_reference, &surface, InterfaceValidationLimits::default()),
            Err(template_rule(Rule::NodeNotPrior, None))
        );
    }

    #[test]
    fn template_validation_rejects_invalid_uses_of_memory() {
        let (surface, semantics) = operation_fixture();

        let template = first_template(&semantics);

        let memory = template
            .nodes()
            .iter()
            .position(|node| matches!(node.operation(), InterfaceCheckedTemplateOperation::Memory { .. }))
            .expect("the fixture uses memory");

        let node = |index: usize| {
            CheckedTemplateNodeId::new(
                u32::try_from(index).expect("fixture value must fit the requested representation"),
            )
        };

        let (value, place, stored) = (node(0), node(memory + 1), node(memory + 2));

        let boolean = InterfaceTypeId::new(0);
        let unit = InterfaceTypeId::new(6);

        for (operation, ty, rule) in [
            (
                InterfaceCheckedTemplateOperation::Memory { cells: 1 },
                boolean,
                Rule::MemoryType,
            ),
            (
                InterfaceCheckedTemplateOperation::Cell { cell: 0 },
                boolean,
                Rule::ProjectedValueType,
            ),
            (
                InterfaceCheckedTemplateOperation::Load { memory: value, place },
                boolean,
                Rule::MemoryType,
            ),
            (
                InterfaceCheckedTemplateOperation::Load { memory: stored, place: value },
                boolean,
                Rule::ProjectedValueType,
            ),
            (
                InterfaceCheckedTemplateOperation::Store { memory: stored, place, value },
                boolean,
                Rule::MemoryType,
            ),
            (
                InterfaceCheckedTemplateOperation::Store { memory: stored, place, value: place },
                unit,
                Rule::ProjectedValueType,
            ),
        ] {
            let nodes = template
                .nodes()
                .iter()
                .cloned()
                .chain([InterfaceCheckedTemplateNode::new(operation, ty)]);

            let invalid = InterfaceCheckedTemplate::from_checked_parts(
                template.kind(),
                template.inputs().iter().cloned(),
                nodes,
                template.temporaries().iter().copied(),
                template.result(),
                template.behavior().clone(),
            );

            let semantics = with_first_template(&semantics, invalid);

            assert_eq!(
                encode_semantics(&semantics, &surface, InterfaceValidationLimits::default()),
                Err(template_rule(rule, None))
            );
        }

        let semantics = with_first_template(&semantics, template.clone().with_memory(Some(value)));

        assert_eq!(
            encode_semantics(&semantics, &surface, InterfaceValidationLimits::default()),
            Err(template_rule(Rule::MemoryType, None))
        );
    }

    #[test]
    fn template_validation_rejects_memory_in_a_template_that_runs_no_code() {
        let (surface, semantics) = template_fixture();

        let behavior = InterfaceCheckedTemplateBehavior::new(CheckedTemplateExecution::new([]), []);

        let predicate = semantics
            .declaration_templates()
            .iter()
            .position(|template| template.kind() == CheckedTemplateKind::GenericConstraint)
            .expect("the fixture has a generic constraint");

        let mut declarations = semantics.declaration_templates().to_vec();

        let invalid = InterfaceCheckedTemplate::from_checked_parts(
            CheckedTemplateKind::GenericConstraint,
            [],
            [InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Memory { cells: 0 },
                InterfaceTypeId::new(0),
            )],
            [],
            CheckedTemplateNodeId::new(0),
            behavior,
        );

        declarations[predicate] = InterfaceDeclarationTemplate::new(
            declarations[predicate].owner().clone(),
            declarations[predicate].ordinal(),
            invalid,
        );

        let result = encode_semantics(
            &semantics.clone().with_templates(declarations),
            &surface,
            InterfaceValidationLimits::default(),
        );

        let InterfaceValidationError::Malformed { cause: expected, .. } =
            crate::semantic::codec::broken_template_rule(Rule::MemoryOutsideCode, None)
        else {
            panic!("a broken template rule is a malformed cause");
        };

        assert!(
            matches!(&result, Err(InterfaceValidationError::Malformed { cause, .. }) if *cause == expected),
            "{result:?}"
        );
    }

    #[test]
    fn template_validation_rejects_invalid_tuple_projections() {
        let (surface, semantics) = operation_fixture();

        let template = first_template(&semantics);

        for (subject, index, ty) in [(0, 0, 0), (5, 2, 0), (5, 0, 1)] {
            let mut nodes = template.nodes().to_vec();

            nodes[7] = InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::TupleElement {
                    subject: CheckedTemplateNodeId::new(subject),
                    index: SymbolOrdinal::new(index),
                },
                InterfaceTypeId::new(ty),
            );

            let invalid = InterfaceCheckedTemplate::from_checked_parts(
                template.kind(),
                template.inputs().iter().cloned(),
                nodes,
                template.temporaries().iter().copied(),
                template.result(),
                template.behavior().clone(),
            );

            let semantics = with_first_template(&semantics, invalid);

            assert_eq!(
                encode_semantics(&semantics, &surface, InterfaceValidationLimits::default()),
                Err(template_rule(Rule::ProjectedValueType, None))
            );
        }
    }

    #[test]
    fn template_validation_rejects_missing_and_uninitialized_temporaries() {
        let (surface, semantics) = operation_fixture();

        let template = first_template(&semantics).clone();

        let invalid_semantics = |node_index, operation| {
            let mut nodes = template.nodes().to_vec();

            nodes[node_index] = InterfaceCheckedTemplateNode::new(operation, InterfaceTypeId::new(0));

            let invalid_template = InterfaceCheckedTemplate::from_checked_parts(
                template.kind(),
                template.inputs().iter().cloned(),
                nodes,
                template.temporaries().iter().copied(),
                template.result(),
                template.behavior().clone(),
            );

            with_first_template(&semantics, invalid_template)
        };

        let missing = invalid_semantics(
            10,
            InterfaceCheckedTemplateOperation::Temporary(CheckedTemplateTemporaryId::new(1)),
        );

        assert_eq!(
            encode_semantics(&missing, &surface, InterfaceValidationLimits::default()),
            Err(in_first_template(crate::semantic::codec::missing_slot(
                crate::InterfaceValidationField::TemplateTemporary,
                1,
                1
            )))
        );

        for node in [3, 4] {
            let uninitialized = invalid_semantics(
                node,
                InterfaceCheckedTemplateOperation::Temporary(CheckedTemplateTemporaryId::new(0)),
            );

            assert_eq!(
                encode_semantics(&uninitialized, &surface, InterfaceValidationLimits::default()),
                Err(template_rule(Rule::NodeNotPrior, None))
            );
        }
    }

    #[test]
    fn materialized_temporaries_reuse_earlier_nodes_in_allocation_order() {
        let (surface, semantics) = operation_fixture();

        let template = first_template(&semantics);
        let mut nodes = template.nodes().to_vec();

        nodes.push(InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::Temporary(CheckedTemplateTemporaryId::new(1)),
            InterfaceTypeId::new(0),
        ));

        let template = InterfaceCheckedTemplate::from_checked_parts(
            template.kind(),
            template.inputs().iter().cloned(),
            nodes,
            [
                template.temporaries()[0],
                CheckedTemplateTemporary::new(CheckedTemplateNodeId::new(0), InterfaceTypeId::new(0)),
            ],
            template.result(),
            template.behavior().clone(),
        );

        let expected = with_first_template(&semantics, template);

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
                    field: crate::InterfaceValidationField::SymbolReferenceShape,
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

        let module = symbol_reference(&surface, SymbolKind::Module);

        *runtime = InterfaceDeclarationTemplate::new(module.clone(), runtime.ordinal(), runtime.template().clone());

        declarations.sort();

        let invalid_owner = semantics.clone().with_templates(declarations);

        assert_eq!(
            encode_semantics(&invalid_owner, &surface, limits),
            Err(template_rule(Rule::TemplateOwnerKind, declaration(&module)))
        );

        let template = first_template(&semantics).clone();
        let input = template.inputs()[0].clone();

        let replacement = InterfaceCheckedTemplate::from_checked_parts(
            template.kind(),
            [input.clone(), input],
            template.nodes().iter().cloned(),
            template.temporaries().iter().copied(),
            template.result(),
            template.behavior().clone(),
        );

        let duplicate_input = with_first_template(&semantics, replacement);

        assert_eq!(
            encode_semantics(&duplicate_input, &surface, limits),
            Err(template_rule(Rule::InputKindDuplicate, None))
        );

        let template = first_template(&semantics).clone();
        let constant_parameter = symbol_reference(&surface, SymbolKind::GenericConstParameter);

        let replacement = InterfaceCheckedTemplate::from_checked_parts(
            template.kind(),
            [CheckedTemplateInput::new(
                InterfaceCheckedTemplateInputKind::GenericType(constant_parameter.clone()),
                template.inputs()[0].ty(),
            )],
            template.nodes().iter().cloned(),
            template.temporaries().iter().copied(),
            template.result(),
            template.behavior().clone(),
        );

        let wrong_generic_category = with_first_template(&semantics, replacement);

        assert_eq!(
            encode_semantics(&wrong_generic_category, &surface, limits),
            Err(template_rule(Rule::GenericTypeInputKind, declaration(&constant_parameter)))
        );
    }

    #[test]
    fn template_validation_rejects_calls_to_noncallable_declarations() {
        let (surface, semantics) = operation_fixture();

        let template = first_template(&semantics).clone();
        let mut nodes = template.nodes().to_vec();
        let constant = symbol_reference(&surface, SymbolKind::Constant);

        nodes[3] = InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::call(
                constant.clone(),
                crate::InterfaceGenericSubstitutionId::new(0),
                [CheckedTemplateNodeId::new(0), CheckedTemplateNodeId::new(1)],
                None,
            ),
            InterfaceTypeId::new(0),
        );

        let replacement = InterfaceCheckedTemplate::from_checked_parts(
            template.kind(),
            template.inputs().iter().cloned(),
            nodes,
            template.temporaries().iter().copied(),
            template.result(),
            template.behavior().clone(),
        );

        let invalid = with_first_template(&semantics, replacement);

        assert_eq!(
            encode_semantics(&invalid, &surface, InterfaceValidationLimits::default()),
            Err(template_rule(Rule::CallTargetKind, declaration(&constant)))
        );
    }

    #[test]
    fn template_validation_rejects_invalid_borrows_and_index_selections() {
        let (surface, semantics) = operation_fixture();

        let template = first_template(&semantics).clone();

        let invalid_semantics = |node_index, node| {
            let mut nodes = template.nodes().to_vec();

            nodes[node_index] = node;

            let invalid_template = InterfaceCheckedTemplate::from_checked_parts(
                template.kind(),
                template.inputs().iter().cloned(),
                nodes,
                template.temporaries().iter().copied(),
                template.result(),
                template.behavior().clone(),
            );

            with_first_template(&semantics, invalid_template)
        };

        for (node_index, kind, operand, ty, broken) in [
            (13, bray_symbols::BorrowKind::Shared, 0, 4, Some(Rule::BorrowKind)),
            (14, bray_symbols::BorrowKind::Mutable, 5, 4, Some(Rule::BorrowTarget)),
            (14, bray_symbols::BorrowKind::Mutable, 13, 4, Some(Rule::BorrowTarget)),
            (14, bray_symbols::BorrowKind::Shared, 13, 3, None),
        ] {
            let candidate = invalid_semantics(
                node_index,
                InterfaceCheckedTemplateNode::new(
                    InterfaceCheckedTemplateOperation::Borrow { kind, operand: CheckedTemplateNodeId::new(operand) },
                    InterfaceTypeId::new(ty),
                ),
            );

            let result = encode_semantics(&candidate, &surface, InterfaceValidationLimits::default());

            match broken {
                None => assert!(result.is_ok(), "shared reborrow must encode: {result:?}"),
                Some(rule) => assert_eq!(
                    result,
                    Err(template_rule(rule, None)),
                    "borrow of node {operand} at {node_index}"
                ),
            }
        }

        for (operation, ty, rule) in [
            (
                InterfaceCheckedTemplateOperation::Index {
                    call: None,
                    subject: CheckedTemplateNodeId::new(0),
                    index: CheckedTemplateNodeId::new(1),
                },
                InterfaceTypeId::new(0),
                Rule::ProjectedValueType,
            ),
            (
                InterfaceCheckedTemplateOperation::Index {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    index: CheckedTemplateNodeId::new(15),
                },
                InterfaceTypeId::new(0),
                Rule::NodeNotPrior,
            ),
            (
                InterfaceCheckedTemplateOperation::Index {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    index: CheckedTemplateNodeId::new(1),
                },
                InterfaceTypeId::new(2),
                Rule::ProjectedValueType,
            ),
            (
                InterfaceCheckedTemplateOperation::Slice {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    lower: Some(CheckedTemplateNodeId::new(15)),
                    upper: None,
                },
                InterfaceTypeId::new(5),
                Rule::NodeNotPrior,
            ),
            (
                InterfaceCheckedTemplateOperation::Slice {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    lower: None,
                    upper: Some(CheckedTemplateNodeId::new(u32::MAX)),
                },
                InterfaceTypeId::new(5),
                Rule::NodeNotPrior,
            ),
            (
                InterfaceCheckedTemplateOperation::Slice {
                    call: None,
                    subject: CheckedTemplateNodeId::new(6),
                    lower: None,
                    upper: None,
                },
                InterfaceTypeId::new(0),
                Rule::SliceType,
            ),
        ] {
            let invalid = invalid_semantics(15, InterfaceCheckedTemplateNode::new(operation, ty));

            assert_eq!(
                encode_semantics(&invalid, &surface, InterfaceValidationLimits::default()),
                Err(template_rule(rule, None))
            );
        }

        let function = symbol_reference(&surface, SymbolKind::Function);

        let invalid = invalid_semantics(
            15,
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::Index {
                    subject: CheckedTemplateNodeId::new(6),
                    index: CheckedTemplateNodeId::new(1),
                    call: Some(std::sync::Arc::new(CheckedTemplateIndexCall {
                        callable: function.clone(),
                        substitution: crate::InterfaceGenericSubstitutionId::new(0),
                        borrow_kind: bray_symbols::BorrowKind::Shared,
                        dispatch: CheckedTemplateDispatch::Implementation(
                            function.clone(),
                            crate::InterfaceGenericSubstitutionId::new(0),
                        ),
                    })),
                },
                InterfaceTypeId::new(0),
            ),
        );

        assert_eq!(
            encode_semantics(&invalid, &surface, InterfaceValidationLimits::default()),
            Err(template_rule(Rule::ImplementationReferenceKind, declaration(&function)))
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

        assert!(matches!(decoded, Err(InterfaceValidationError::Truncated { .. })));
    }

    /// Places a validation failure in the context of the first declaration template.
    fn in_first_template(error: InterfaceValidationError) -> InterfaceValidationError {
        let InterfaceValidationError::Malformed { cause, .. } = error else {
            panic!("template validation failures are malformed causes: {error:?}");
        };

        InterfaceValidationError::Malformed {
            context: crate::InterfaceValidationContext::SemanticRecord {
                kind: crate::InterfaceSemanticRecordKind::DeclarationTemplate,
                index: 0,
            },
            cause,
        }
    }

    fn template_rule(rule: Rule, subject: Option<Subject>) -> InterfaceValidationError {
        in_first_template(crate::semantic::codec::broken_template_rule(rule, subject))
    }

    fn declaration(reference: &crate::InterfaceSymbolReference) -> Option<Subject> {
        let crate::InterfaceSymbolReference::Local(symbol) = reference else {
            panic!("fixture subjects are local declarations: {reference:?}");
        };

        Some(Subject::Declaration(symbol.raw()))
    }

    fn first_template(semantics: &InterfaceSemantics) -> &InterfaceCheckedTemplate {
        semantics.declaration_templates()[0].template()
    }

    /// Replaces the first declaration's template.
    fn with_first_template(semantics: &InterfaceSemantics, template: InterfaceCheckedTemplate) -> InterfaceSemantics {
        let mut declarations = semantics.declaration_templates().to_vec();

        declarations[0] =
            InterfaceDeclarationTemplate::new(declarations[0].owner().clone(), declarations[0].ordinal(), template);

        semantics.clone().with_templates(declarations)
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
                    declaration: symbol_reference(surface, SymbolKind::Function),
                    substitution: None,
                    dispatch: None,
                }
            } else {
                InterfaceCheckedTemplateOperation::Input(CheckedTemplateInputId::new(0))
            };

            let behavior = InterfaceCheckedTemplateBehavior::new(CheckedTemplateExecution::new([]), []);

            InterfaceCheckedTemplate::from_checked_parts(
                kind,
                [CheckedTemplateInput::new(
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

        let mut declarations: Vec<_> = templates
            .zip(owners)
            .map(|(template, owner)| InterfaceDeclarationTemplate::new(owner, SymbolOrdinal::new(0), template))
            .collect();

        declarations.sort();

        InterfaceSemantics::new()
            .with_values([InterfaceType::TypeParameter(generic_type.clone())], [], [])
            .with_declarations(
                [],
                [],
                [],
                [InterfacePredicateDefinition::new(
                    PredicateSignatureTemplate::new(symbol_reference(surface, SymbolKind::Predicate), [], false),
                    PredicateDefinitionState::Defined(PredicateSemanticSummary::new()),
                )],
            )
            .with_templates(declarations)
    }

    #[test]
    fn template_validation_rejects_array_elements_outside_their_transform() {
        let (surface, semantics) = operation_fixture();

        let template = first_template(&semantics);
        let mut nodes = template.nodes().to_vec();
        let result = template.result();

        nodes[usize::try_from(result.raw()).expect("fixture value must fit the requested representation")] =
            InterfaceCheckedTemplateNode::new(
                InterfaceCheckedTemplateOperation::ArrayElement { subject: CheckedTemplateNodeId::new(6) },
                InterfaceTypeId::new(0),
            );

        let replacement = InterfaceCheckedTemplate::from_checked_parts(
            template.kind(),
            template.inputs().iter().cloned(),
            nodes,
            template.temporaries().iter().copied(),
            result,
            template.behavior().clone(),
        );

        let invalid = with_first_template(&semantics, replacement);

        assert_eq!(
            encode_semantics(&invalid, &surface, InterfaceValidationLimits::default()),
            Err(template_rule(Rule::ResultUnbound, None)),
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

        let declaration = symbol_reference(surface, SymbolKind::Function);

        let callable = symbol_reference(surface, SymbolKind::Function);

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
                    dispatch: None,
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
            u32::try_from(nodes.len()).expect("fixture value must fit the requested representation"),
        );

        nodes.push(InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::ArrayElement { subject: CheckedTemplateNodeId::new(6) },
            InterfaceTypeId::new(0),
        ));

        let value = CheckedTemplateNodeId::new(
            u32::try_from(nodes.len()).expect("fixture value must fit the requested representation"),
        );

        nodes.push(InterfaceCheckedTemplateNode::new(
            InterfaceCheckedTemplateOperation::Convert { value: element, target: InterfaceTypeId::new(0) },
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
            InterfaceCheckedTemplateOperation::RepeatedArray { value: CheckedTemplateNodeId::new(0) },
            InterfaceTypeId::new(2),
        ));

        let memory = CheckedTemplateNodeId::new(
            u32::try_from(nodes.len()).expect("fixture value must fit the requested representation"),
        );

        let [place, stored] = [1, 2].map(|offset| CheckedTemplateNodeId::new(memory.raw() + offset));

        for (operation, ty) in [
            (InterfaceCheckedTemplateOperation::Memory { cells: 1 }, 6),
            (InterfaceCheckedTemplateOperation::Cell { cell: 0 }, 4),
            (
                InterfaceCheckedTemplateOperation::Store {
                    memory,
                    place,
                    value: CheckedTemplateNodeId::new(0),
                },
                6,
            ),
            (InterfaceCheckedTemplateOperation::Load { memory: stored, place }, 0),
        ] {
            nodes.push(InterfaceCheckedTemplateNode::new(operation, InterfaceTypeId::new(ty)));
        }

        let behavior = InterfaceCheckedTemplateBehavior::new(
            CheckedTemplateExecution::new([CheckedTemplateExecutionRequirement::new(symbol_reference(
                surface,
                SymbolKind::Function,
            ))]),
            [],
        );

        let template = InterfaceCheckedTemplate::from_checked_parts(
            CheckedTemplateKind::RuntimeDefault,
            [CheckedTemplateInput::new(
                InterfaceCheckedTemplateInputKind::Receiver,
                InterfaceTypeId::new(0),
            )],
            nodes,
            [CheckedTemplateTemporary::new(
                CheckedTemplateNodeId::new(4),
                InterfaceTypeId::new(0),
            )],
            CheckedTemplateNodeId::new(14),
            behavior,
        )
        .with_memory(Some(stored));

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
            InterfaceType::Tuple([].into()),
        ];

        InterfaceSemantics::new()
            .with_applications(
                [
                    crate::InterfaceGenericSubstitution::new(symbol_reference(surface, SymbolKind::Function), []),
                    crate::InterfaceGenericSubstitution::new(boolean, []),
                ],
                [],
                [],
                [],
            )
            .with_values(
                types,
                [InterfaceConstantValue::new(
                    InterfaceTypeId::new(0),
                    InterfaceConstantValueKind::Boolean(false),
                )],
                [
                    InterfaceConstantTerm::Value(InterfaceConstantValueId::new(0)),
                    InterfaceConstantTerm::IntegerLiteral {
                        ty: bray_symbols::TargetSizedIntegerType::Usize,
                        value: bray_symbols::IntegerConstant::new(bray_symbols::IntegerSign::NonNegative, [2]),
                    },
                ],
            )
            .with_templates([InterfaceDeclarationTemplate::new(
                symbol_reference(surface, SymbolKind::CallableParameterDefaultProvider),
                SymbolOrdinal::new(0),
                template,
            )])
    }

    fn template_surface() -> crate::PackageInterfaceSurface {
        let module = test_module_key(package_identity(), "templates");
        let function = named_key(module.clone(), SymbolKind::Function, "run");
        let structure = named_key(module.clone(), SymbolKind::Struct, "record");

        let parameter =
            ExternalSymbolKey::ordinal(function.clone(), SymbolKind::CallableParameter, SymbolOrdinal::new(0))
                .unwrap_or_else(|| panic!("test runtime default parameter key must be valid"));

        let runtime_provider = ExternalSymbolKey::synthesized(
            parameter.clone(),
            SynthesizedSymbolRole::CallableParameterDefaultProvider,
            None,
        )
        .unwrap_or_else(|_| panic!("test runtime default provider key must be valid"));

        let generic_type =
            ExternalSymbolKey::ordinal(structure.clone(), SymbolKind::GenericTypeParameter, SymbolOrdinal::new(0))
                .unwrap_or_else(|| panic!("test generic type parameter key must be valid"));

        let generic_constant =
            ExternalSymbolKey::ordinal(structure.clone(), SymbolKind::GenericConstParameter, SymbolOrdinal::new(1))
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
            implementation_key(),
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
                    SymbolKind::CallableParameter => CallableParameterSymbolId::from_symbol_id(id).into(),
                    SymbolKind::CallableParameterDefaultProvider => {
                        CallableParameterDefaultProviderSymbolId::from_symbol_id(id).into()
                    }
                    SymbolKind::GenericTypeParameter => GenericTypeParameterSymbolId::from_symbol_id(id).into(),
                    SymbolKind::GenericConstParameter => GenericConstParameterSymbolId::from_symbol_id(id).into(),
                    SymbolKind::Constant => ConstantSymbolId::from_symbol_id(id).into(),
                    SymbolKind::InherentImplementation => InherentImplementationSymbolId::from_symbol_id(id).into(),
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

        Resolver::new(symbols, keys)
            .with_compiler_known(boolean_key, StructSymbolId::from_symbol_id(SymbolId::new(10_000)).into())
    }

    fn implementation_key() -> ExternalSymbolKey {
        let Some(key) = ExternalSymbolKey::ordinal(
            test_module_key(package_identity(), "templates"),
            SymbolKind::InherentImplementation,
            SymbolOrdinal::new(0),
        ) else {
            panic!("test implementation key must be valid");
        };

        key
    }

    fn package_identity() -> PackageIdentity {
        PackageIdentity::try_new("example.templates").unwrap_or_else(|| panic!("test package identity must be valid"))
    }
}
