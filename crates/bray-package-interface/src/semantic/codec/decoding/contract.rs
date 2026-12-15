use super::common::validate_record_count;
use crate::semantic::codec::common::{SemanticDecodeContext, map_wire_error};
use crate::semantic::codec::record::RecordTable;
use crate::semantic::codec::traversal::decode_value;
use crate::semantic::model::InterfaceSemantics;
use crate::wire::WireReader;
use crate::{InterfaceValidationError, ValidatedInterfaceSection};

pub(super) struct ContractRecordTables<'bytes> {
    pub(super) dependencies: RecordTable<'bytes>,
    pub(super) constraints: RecordTable<'bytes>,
    pub(super) callables: RecordTable<'bytes>,
    pub(super) call_facts: RecordTable<'bytes>,
    pub(super) type_requirements: RecordTable<'bytes>,
}

pub(super) fn decode_contract_tables<'bytes>(
    section: ValidatedInterfaceSection<'bytes>,
    context: &mut SemanticDecodeContext,
) -> Result<ContractRecordTables<'bytes>, InterfaceValidationError> {
    let mut reader = WireReader::new(section.bytes());

    let dependencies = RecordTable::read_from(&mut reader, context, section.tag())?;
    let constraints = RecordTable::read_from(&mut reader, context, section.tag())?;
    let callables = RecordTable::read_from(&mut reader, context, section.tag())?;
    let call_facts = RecordTable::read_from(&mut reader, context, section.tag())?;
    let type_requirements = RecordTable::read_from(&mut reader, context, section.tag())?;

    validate_record_count(
        section,
        [
            dependencies.len(),
            constraints.len(),
            callables.len(),
            call_facts.len(),
            type_requirements.len(),
        ],
    )?;

    reader.finish().map_err(map_wire_error)?;

    Ok(ContractRecordTables {
        dependencies,
        constraints,
        callables,
        call_facts,
        type_requirements,
    })
}

pub(super) fn decode_contracts(
    section: ValidatedInterfaceSection<'_>,
    context: &mut SemanticDecodeContext,
    semantics: &mut InterfaceSemantics,
) -> Result<(), InterfaceValidationError> {
    let tables = decode_contract_tables(section, context)?;

    let dependencies = tables.dependencies.decode_all(context, decode_value)?;

    let constraints = tables.constraints.decode_all(context, decode_value)?;

    let callables = tables.callables.decode_all(context, decode_value)?;

    let call_facts = tables.call_facts.decode_all(context, decode_value)?;

    let type_requirements = tables.type_requirements.decode_all(context, decode_value)?;

    semantics.dependency_contracts = dependencies.into();
    semantics.constraints = constraints.into();
    semantics.callable_contracts = callables.into();
    semantics.call_facts = call_facts.into();
    semantics.type_requirements = type_requirements.into();

    Ok(())
}

#[cfg(test)]
mod tests {
    use bray_symbols::PredicateSemanticSummary;
    use bray_symbols::{
        DependencyCallInput, DependencyProjection, DependencyRequirement, DependencyRequirementKind, DependencySubject,
        DependencySubjectRoot,
    };

    use super::{SemanticDecodeContext, WireReader, decode_value, map_wire_error};
    use crate::InterfaceValidationField;
    use crate::semantic::codec::invalid_discriminant;
    use crate::{InterfaceDependencyContract, InterfaceLimit, InterfaceValidationError, InterfaceValidationLimits};
    use bray_symbols::SymbolOrdinal;

    fn parameter(ordinal: u32) -> DependencySubject<crate::InterfaceIds> {
        DependencySubject::new(DependencySubjectRoot::Parameter(SymbolOrdinal::new(ordinal)), [])
    }

    fn encode(contract: &InterfaceDependencyContract) -> Vec<u8> {
        let mut encoder = crate::wire::WireEncoder::new();

        crate::semantic::codec::traversal::encode_value(&mut encoder, contract);

        encoder.bytes().to_vec()
    }

    fn decode(
        bytes: &[u8],
        limits: InterfaceValidationLimits,
    ) -> Result<InterfaceDependencyContract, InterfaceValidationError> {
        let mut reader = WireReader::new(bytes);
        let mut context = SemanticDecodeContext::new(limits);
        let contract = decode_value(&mut reader, &mut context)?;

        reader.finish().map_err(map_wire_error)?;

        Ok(contract)
    }

    fn decode_words(
        words: &[u32],
        limits: InterfaceValidationLimits,
    ) -> Result<InterfaceDependencyContract, InterfaceValidationError> {
        decode(&words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>(), limits)
    }

    #[test]
    fn every_reference_origin_round_trips() {
        use bray_symbols::{DependencyBorrowRelation, DependencyReferenceKind, DependencyReferenceProvenance};

        let result = DependencySubject::new(DependencySubjectRoot::Result, []);

        let references = [
            DependencyBorrowRelation::new(Some(parameter(3)), result.clone(), DependencyReferenceKind::Borrow)
                .with_dereferences(1)
                .with_target_projections([DependencyProjection::AnyElement]),
            DependencyBorrowRelation::new(None, result.clone(), DependencyReferenceKind::Borrow),
            DependencyBorrowRelation::new(None, result.clone(), DependencyReferenceKind::Address)
                .with_provenance(DependencyReferenceProvenance::InputRegions),
            DependencyBorrowRelation::new_backing_region(result.clone(), DependencyReferenceKind::Borrow),
            DependencyBorrowRelation::new_allocation(result.clone(), result.clone(), DependencyReferenceKind::Address)
                .with_provenance(DependencyReferenceProvenance::InputRegions),
            DependencyBorrowRelation::new_empty(result.clone(), DependencyReferenceKind::Address),
            DependencyBorrowRelation::new_no_payload(result, DependencyReferenceKind::Borrow),
        ];

        let contract =
            InterfaceDependencyContract::new([])
                .with_captured_values([crate::InterfaceNormalOutcome::new(None, []).with_storage(references, [])]);

        assert_eq!(decode(&encode(&contract), InterfaceValidationLimits::default()), Ok(contract));
    }

    #[test]
    fn reference_origins_that_break_their_invariants_are_rejected() {
        use bray_symbols::{DependencyBorrowRelation, DependencyReferenceKind};

        let relation = DependencyBorrowRelation::new(
            None,
            DependencySubject::new(DependencySubjectRoot::Result, []),
            DependencyReferenceKind::Borrow,
        );

        let contract =
            InterfaceDependencyContract::new([]).with_captured_values([
                crate::InterfaceNormalOutcome::new(None, []).with_storage([relation.clone()], [])
            ]);

        let mut encoder = crate::wire::WireEncoder::new();

        crate::semantic::codec::traversal::encode_value(&mut encoder, &relation);

        let relation_bytes = encoder.bytes().to_vec();
        let mut bytes = encode(&contract);

        let start = bytes
            .windows(relation_bytes.len())
            .position(|window| window == relation_bytes)
            .expect("the outcome encodes its relation");

        // The provenance is the relation's last word. An independent origin cannot claim an exact input address.
        let provenance = start + relation_bytes.len() - 4;

        bytes[provenance..provenance + 4].copy_from_slice(&1u32.to_le_bytes());

        assert_eq!(
            decode(&bytes, InterfaceValidationLimits::default()),
            Err(crate::semantic::codec::common::invalid_semantic_value(
                crate::InterfaceValidationField::Dependency,
                bray_diagnostics::DiagnosticSemanticValueDefect::ReferenceExactProvenance
            )),
        );
    }

    #[test]
    fn projected_implementation_requirements_are_rejected_in_every_subject() {
        let requirement = DependencySubject::new(
            DependencySubjectRoot::ImplementationRequirement((
                crate::InterfaceTypeId::new(1),
                crate::InterfaceTraitApplicationId::new(2),
            )),
            [DependencyProjection::AnyElement],
        );

        let contract =
            InterfaceDependencyContract::new([]).with_captured_values([
                crate::InterfaceNormalOutcome::new(None, []).with_inactive_payloads([requirement])
            ]);

        assert_eq!(
            decode(&encode(&contract), InterfaceValidationLimits::default()),
            Err(crate::semantic::codec::common::invalid_semantic_value(
                crate::InterfaceValidationField::Dependency,
                bray_diagnostics::DiagnosticSemanticValueDefect::RequirementSubjectProjection
            )),
        );
    }

    #[test]
    fn pending_invocation_effects_round_trip_with_their_input_routes() {
        let route = bray_symbols::DependencyStorageEffect::Indirect {
            addressed: false,
            reference: parameter(1),
            reads: [].into(),
            projections: [DependencyProjection::AnyElement].into(),
            kind: bray_symbols::DependencyMutationKind::Write,
            access_type: None,
        };

        let effect =
            crate::InterfaceStorageEffect::Invocation(std::sync::Arc::new(bray_symbols::DependencyEffectInvocation {
                callable: crate::InterfaceCallableInstanceId::new(2),
                requirement: (crate::InterfaceTypeId::new(3), crate::InterfaceTraitApplicationId::new(4)),
                inputs: [(DependencySubject::new(DependencySubjectRoot::Receiver, []), [route].into())].into(),
            }));

        let contract = InterfaceDependencyContract::new([]).with_possible_effects([effect]);

        assert_eq!(decode(&encode(&contract), InterfaceValidationLimits::default()), Ok(contract));
    }

    #[test]
    fn failure_writes_and_reports_round_trip_with_separate_support() {
        let report = DependencyRequirement::direct(parameter(3), DependencyRequirementKind::ValueDependencies);
        let path = bray_symbols::DependencyStoredValuePath::new(parameter(3), 0);

        let contract = InterfaceDependencyContract::new([])
            .with_captured_values([crate::InterfaceNormalOutcome::new(None, [])
                .with_effects(crate::InterfaceStorageEffect::opaque_call())
                .with_report_payloads([bray_symbols::CapturedReportPayload {
                    destination: DependencySubject::new(DependencySubjectRoot::Result, []),
                    requirements: [DependencyRequirement::direct(
                        parameter(4),
                        DependencyRequirementKind::ValueDependencies,
                    )]
                    .into(),
                    complete: true,
                }])])
            .with_completion_reports([])
            .with_failure_outcomes(Some([crate::InterfaceFailureOutcome {
                kind: None,
                guard: None,
                effects: None,
                cell_changes: Some([].into()),
                report: Some([report].into()),
                writes: [(
                    parameter(3),
                    bray_symbols::CapturedValueTemplate::Input(crate::InterfaceConstantTermId::new(7)),
                )]
                .into(),
                references: [bray_symbols::DependencyBorrowRelation::new(
                    Some(parameter(3)),
                    parameter(3),
                    bray_symbols::DependencyReferenceKind::Borrow,
                )]
                .into(),
                stored_values: [bray_symbols::DependencyStoredValue::new(
                    path.clone(),
                    [path],
                    true,
                )]
                .into(),
            }]));

        assert_eq!(decode(&encode(&contract), InterfaceValidationLimits::default()), Ok(contract));
    }

    #[test]
    fn possible_effects_must_cover_every_outcome() {
        let contract =
            InterfaceDependencyContract::new([])
                .with_captured_values([crate::InterfaceNormalOutcome::new(None, [])
                    .with_effects(crate::InterfaceStorageEffect::opaque_call())]);

        let mut bytes = encode(&contract);

        // The contract ends with its two possible effects. Claim that it has none.
        assert_eq!(bytes.split_off(bytes.len() - 12), [2u32, 5, 6].map(u32::to_le_bytes).concat());

        bytes.extend(0u32.to_le_bytes());

        assert_eq!(
            decode(&bytes, InterfaceValidationLimits::default()),
            Err(crate::semantic::codec::common::invalid_semantic_value(
                InterfaceValidationField::Dependency,
                bray_diagnostics::DiagnosticSemanticValueDefect::EffectEnvelope
            ))
        );
    }

    #[test]
    fn unordered_sets_are_rejected() {
        let effects = crate::InterfaceStorageEffect::opaque_call();

        let contract =
            InterfaceDependencyContract::new([])
                .with_captured_values([crate::InterfaceNormalOutcome::new(None, []).with_effects(effects)]);

        let mut bytes = encode(&contract);

        // Swap the two encoded effect words of the outcome so the wire holds them out of order.
        let words = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect::<Vec<_>>();

        let first = words
            .windows(3)
            .position(|window| window == [2, 5, 6])
            .expect("the outcome encodes its effect set");

        bytes[first * 4 + 4..first * 4 + 12].copy_from_slice(&[6u32.to_le_bytes(), 5u32.to_le_bytes()].concat());

        assert_eq!(
            decode(&bytes, InterfaceValidationLimits::default()),
            Err(crate::semantic::codec::common::invalid_semantic_value(
                InterfaceValidationField::Dependency,
                bray_diagnostics::DiagnosticSemanticValueDefect::SetOrder
            ))
        );
    }

    #[test]
    fn predicate_checking_domains_decode_and_reject_unknown_tags() {
        for (tag, domain) in [
            (1, bray_symbols::PredicateDomain::Value),
            (2, bray_symbols::PredicateDomain::Trusted),
            (3, bray_symbols::PredicateDomain::Execution),
        ] {
            let predicate = PredicateSemanticSummary::new(crate::InterfaceDependencyContractId::new(3))
                .with_condition(Some(crate::InterfaceConstantTermId::new(7)), domain);

            let decode = |words: [u32; 5]| {
                let bytes = words.map(u32::to_le_bytes).concat();
                let limits = InterfaceValidationLimits::default();

                crate::semantic::codec::traversal::decode_value::<PredicateSemanticSummary<crate::InterfaceIds>>(
                    &mut WireReader::new(&bytes),
                    &mut SemanticDecodeContext::new(limits),
                )
            };

            // The last word is the absent assertion message.
            assert_eq!(decode([3, 1, 7, tag, 0]), Ok(predicate));

            assert_eq!(
                decode([3, 1, 7, 4, 0]),
                Err(invalid_discriminant(InterfaceValidationField::Declaration, 4))
            );
        }
    }

    #[test]
    fn synchronous_cleanup_types_decode_with_bounded_counts() {
        let limits = InterfaceValidationLimits::default();

        let decoded = decode_words(&[1, 1, 3, 1, 0, 0, 0, 2, 5, 6], limits).expect("fixture encoded words must decode");

        assert_eq!(
            decoded,
            InterfaceDependencyContract::new([]).with_synchronous_cleanup([DependencyRequirement::SynchronousCleanup(
                crate::InterfaceTypeId::new(3)
            )])
        );

        assert!(matches!(
            decode_words(&[u32::MAX], limits),
            Err(InterfaceValidationError::ResourceLimitExceeded { limit: InterfaceLimit::RecordCount, .. })
        ));
    }

    #[test]
    fn witness_dependencies_decode_separate_value_and_storage_inputs() {
        let words = [
            0, // No synchronous cleanup obligations.
            1, // Normal completion is possible.
            1, // One result requirement.
            10, 1, 2, 1, 3, 4, 1, // Value-output witness call and one input.
            1, // Receiver input.
            1, 8, 2, 5, 0, 1, // Values carried by parameter five.
            1, 8, 4, 0, 2, // Evaluation-owned storage.
            0, // No abnormal report output.
            0, // No normal outcome rows.
            2, 5, 6, // Unknown effects and input escapes.
        ];

        let decoded =
            decode_words(&words, InterfaceValidationLimits::default()).expect("fixture encoded words must decode");

        let expected = InterfaceDependencyContract::new([DependencyRequirement::result_call(
            crate::InterfaceCallableInstanceId::new(2),
            Some((crate::InterfaceTypeId::new(3), crate::InterfaceTraitApplicationId::new(4))),
            [DependencyCallInput::new(
                DependencySubjectRoot::Receiver,
                [DependencyRequirement::direct(
                    DependencySubject::new(DependencySubjectRoot::Parameter(SymbolOrdinal::new(5)), []),
                    DependencyRequirementKind::ValueDependencies,
                )],
                [DependencyRequirement::direct(
                    DependencySubject::new(DependencySubjectRoot::EvaluationStorage, []),
                    DependencyRequirementKind::StorageAlive,
                )],
            )],
            bray_symbols::DependencyCallOutput::Value,
        )]);

        assert_eq!(decoded, expected);

        assert!(matches!(
            decode_words(&words, InterfaceValidationLimits::default().with_semantic_type_depth(0)),
            Err(InterfaceValidationError::ResourceLimitExceeded { limit: InterfaceLimit::SemanticTypeDepth, .. })
        ));
    }

    #[test]
    fn witness_dependencies_reject_unbounded_counts() {
        assert!(matches!(
            decode_words(&[0, 1, 1, 10, 1, 2, 1, 3, 4, u32::MAX], InterfaceValidationLimits::default()),
            Err(InterfaceValidationError::ResourceLimitExceeded { limit: InterfaceLimit::RecordCount, .. }),
        ));
    }

    #[test]
    fn dependency_equations_decode_with_bounded_nesting() {
        let words = [0, 1, 1, 6, 1, 1, 7, 0, 0, 1, 7, 0, 0, 0, 0, 2, 5, 6];

        let variable = DependencyRequirement::variable(0, SymbolOrdinal::new(0));

        let expected = InterfaceDependencyContract::new([DependencyRequirement::fixed_point(
            [vec![variable.clone()]],
            [variable],
        )]);

        assert_eq!(decode_words(&words, InterfaceValidationLimits::default()), Ok(expected));

        assert!(matches!(
            decode_words(&words, InterfaceValidationLimits::default().with_semantic_type_depth(0)),
            Err(InterfaceValidationError::ResourceLimitExceeded { limit: InterfaceLimit::SemanticTypeDepth, .. })
        ));

        assert!(matches!(
            decode_words(&[0, 1, 1, 6, u32::MAX], InterfaceValidationLimits::default()),
            Err(InterfaceValidationError::ResourceLimitExceeded { limit: InterfaceLimit::RecordCount, .. })
        ));
    }
}
