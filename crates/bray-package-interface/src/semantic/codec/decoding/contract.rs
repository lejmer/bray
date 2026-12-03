use super::common::{decode_tag, validate_record_count};
use crate::semantic::codec::common::{
    SemanticDecodeContext, map_wire_error, read_count, read_optional_u32, read_symbol_reference,
    read_symbol_references, read_u32,
};
use crate::semantic::codec::record::RecordTable;
use crate::semantic::codec::traversal::{decode_optional_values, decode_values};
use crate::semantic::model::{
    InterfaceCallableContract, InterfaceCallableContractClause, InterfaceCallablePhaseBehavior,
    InterfaceConstantTermId, InterfaceConstraint, InterfaceDependencyContract,
    InterfaceDependencyContractId, InterfacePredicateSummary,
    InterfaceSemantics, InterfaceTrustedCapabilityRequirement,
};
use crate::wire::WireReader;
use crate::{
    InterfaceLimit, InterfaceValidationError, InterfaceValidationLimits, ValidatedInterfaceSection,
};
use bray_symbols::{CallableContractClauseKind, SymbolOrdinal};

pub(super) struct ContractRecordTables<'bytes> {
    pub(super) dependencies: RecordTable<'bytes>,
    pub(super) constraints: RecordTable<'bytes>,
    pub(super) callables: RecordTable<'bytes>,
}

pub(super) fn decode_contract_tables<'bytes>(
    section: ValidatedInterfaceSection<'bytes>,
    context: &mut SemanticDecodeContext,
) -> Result<ContractRecordTables<'bytes>, InterfaceValidationError> {
    let mut reader = WireReader::new(section.bytes());

    let dependencies = RecordTable::read_from(&mut reader, context, section.tag())?;
    let constraints = RecordTable::read_from(&mut reader, context, section.tag())?;
    let callables = RecordTable::read_from(&mut reader, context, section.tag())?;

    validate_record_count(
        section,
        [dependencies.len(), constraints.len(), callables.len()],
    )?;

    reader.finish().map_err(map_wire_error)?;

    Ok(ContractRecordTables {
        dependencies,
        constraints,
        callables,
    })
}

pub(super) fn decode_contracts(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    semantics: &mut InterfaceSemantics,
) -> Result<(), InterfaceValidationError> {
    let tables = decode_contract_tables(section, context)?;

    let dependencies = tables.dependencies.decode_all(context, |reader, context| {
        decode_dependency_contract(reader, limits, context)
    })?;

    let constraints = tables.constraints.decode_all(context, decode_constraint)?;

    let callables = tables.callables.decode_all(context, |reader, context| {
        decode_callable_contract(reader, limits, context)
    })?;

    semantics.dependency_contracts = dependencies.into();
    semantics.constraints = constraints.into();
    semantics.callable_contracts = callables.into();

    Ok(())
}

pub(super) fn decode_dependency_contract(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceDependencyContract, InterfaceValidationError> {
    let synchronous_cleanup = decode_values(reader, limits, context)?;

    let normal_completion =
        super::common::decode_bool(reader, crate::InterfaceValidationField::Dependency)?;

    let requirements = decode_values(reader, limits, context)?;
    let failure_outcomes = decode_optional_values::<crate::InterfaceFailureOutcome>(reader, limits, context)?;
    let captured_values = decode_values::<crate::InterfaceNormalOutcome>(reader, limits, context)?;
    let effects = decode_values(reader, limits, context)?;

    // Outcome sets decode sorted but unmerged, so validation can reject contradictory duplicates.
    Ok(InterfaceDependencyContract::new(requirements)
        .with_failure_outcomes(failure_outcomes)
        .with_captured_values(captured_values)
        .with_effects(effects)
        .with_synchronous_cleanup(synchronous_cleanup)
        .with_normal_completion(normal_completion))
}

pub(super) fn decode_constraint(
    reader: &mut WireReader<'_>,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceConstraint, InterfaceValidationError> {
    let owner = read_symbol_reference(reader, context)?;
    let ordinal = SymbolOrdinal::new(read_u32(reader)?);
    let raw = read_u32(reader)?;

    match raw {
        1 => Ok(InterfaceConstraint::new(
            owner,
            ordinal,
            decode_predicate_summary(reader)?,
        )),
        2 => Ok(InterfaceConstraint::trait_satisfaction(
            owner,
            ordinal,
            crate::InterfaceTypeId::new(read_u32(reader)?),
            crate::InterfaceTraitApplicationId::new(read_u32(reader)?),
        )),
        3 => Ok(InterfaceConstraint::type_equality(
            owner,
            ordinal,
            crate::InterfaceTypeId::new(read_u32(reader)?),
            crate::InterfaceTypeId::new(read_u32(reader)?),
        )),
        _ => Err(crate::semantic::codec::invalid_discriminant(
            crate::InterfaceValidationField::Dependency,
            raw,
        )),
    }
}

pub(super) fn decode_callable_contract(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceCallableContract, InterfaceValidationError> {
    let owner = read_symbol_reference(reader, context)?;

    let mut decoded_clauses = decode_callable_clauses(
        reader,
        limits,
        context,
        CallableContractClauseKind::Requires,
    )?;

    decoded_clauses.extend(decode_callable_clauses(
        reader,
        limits,
        context,
        CallableContractClauseKind::Static,
    )?);

    decoded_clauses.extend(decode_callable_clauses(
        reader,
        limits,
        context,
        CallableContractClauseKind::Ensures,
    )?);

    let execution_contract = super::execution::decode_execution_contract(reader, limits, context)?;
    let invocation_behavior = decode_callable_behavior(reader, limits, context)?;
    let deferred_execution_behavior_raw = read_u32(reader)?;

    let deferred_execution_behavior = match deferred_execution_behavior_raw {
        0 => None,
        1 => Some(decode_callable_behavior(reader, limits, context)?),
        _ => {
            return Err(crate::semantic::codec::invalid_discriminant(
                crate::InterfaceValidationField::Dependency,
                deferred_execution_behavior_raw,
            ));
        }
    };

    Ok(InterfaceCallableContract::new(
        owner,
        decoded_clauses,
        invocation_behavior,
        deferred_execution_behavior,
    )
    .with_execution_contract(execution_contract))
}

fn decode_callable_clauses(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    kind: CallableContractClauseKind,
) -> Result<Vec<InterfaceCallableContractClause>, InterfaceValidationError> {
    let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut clauses = context.allocate_items(reader, count)?;

    for _ in 0..count {
        let ordinal = SymbolOrdinal::new(read_u32(reader)?);
        let raw = read_u32(reader)?;

        let clause = match raw {
            1 => InterfaceCallableContractClause::new(
                ordinal,
                kind,
                decode_predicate_summary(reader)?,
            ),
            2 if kind == CallableContractClauseKind::Static => {
                InterfaceCallableContractClause::trait_satisfaction(
                    ordinal,
                    crate::InterfaceTypeId::new(read_u32(reader)?),
                    crate::InterfaceTraitApplicationId::new(read_u32(reader)?),
                )
            }
            _ => {
                return Err(crate::semantic::codec::invalid_discriminant(
                    crate::InterfaceValidationField::Dependency,
                    raw,
                ));
            }
        };

        clauses.push(clause);
    }

    Ok(clauses)
}

pub(super) fn decode_callable_behavior(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceCallablePhaseBehavior, InterfaceValidationError> {
    let mut predicate_sets = Vec::with_capacity(2);

    for _ in 0..2 {
        let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
        let mut predicates = context.allocate_items(reader, count)?;

        for _ in 0..count {
            predicates.push(decode_predicate_summary(reader)?);
        }

        predicate_sets.push(predicates);
    }

    let effects = read_symbol_references(reader, limits, context)?;
    let capabilities = read_symbol_references(reader, limits, context)?;
    let execution_requirements = read_symbol_references(reader, limits, context)?;

    let trusted_count = read_count(reader, limits, InterfaceLimit::RecordCount)?;

    let mut trusted_capabilities = context.allocate_items(reader, trusted_count)?;

    for _ in 0..trusted_count {
        trusted_capabilities.push(InterfaceTrustedCapabilityRequirement::new(
            SymbolOrdinal::new(read_u32(reader)?),
            read_symbol_reference(reader, context)?,
        ));
    }

    let lifecycle_obligations = super::super::traversal::decode_values(reader, limits, context)?;

    let dependency_contract = InterfaceDependencyContractId::new(read_u32(reader)?);
    let current_run_cancellation = decode_tag(read_u32(reader)?)?;

    let may_unwind =
        super::common::decode_bool(reader, crate::InterfaceValidationField::Dependency)?;

    let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut receiver_cleanup = context.allocate_items(reader, count)?;

    for _ in 0..count {
        receiver_cleanup.push(crate::InterfaceTypeId::new(read_u32(reader)?));
    }

    let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut execution_properties = context.allocate_items(reader, count)?;

    for _ in 0..count {
        execution_properties.push(decode_tag(read_u32(reader)?)?);
    }

    let mut behavior = InterfaceCallablePhaseBehavior::new(
        effects,
        capabilities,
        trusted_capabilities,
        execution_requirements,
        lifecycle_obligations,
        dependency_contract,
        current_run_cancellation,
    )
    .with_may_unwind(may_unwind)
    .with_receiver_cleanup(receiver_cleanup);

    behavior.predicate_guarantees = predicate_sets
        .pop()
        .expect("two phase predicate sets")
        .into();

    behavior.predicate_requirements = predicate_sets
        .pop()
        .expect("two phase predicate sets")
        .into();

    // Retain wire ordering so validation can reject duplicate or unordered promises.
    behavior.execution_properties = execution_properties.into();

    behavior.execution_domains = super::execution::decode_execution_domains(
        reader,
        limits,
        context,
        decode_predicate_summary,
    )?
    .into();

    Ok(behavior)
}

fn decode_predicate_summary(
    reader: &mut WireReader<'_>,
) -> Result<InterfacePredicateSummary, InterfaceValidationError> {
    let dependency = InterfaceDependencyContractId::new(read_u32(reader)?);
    let condition = read_optional_u32(reader)?.map(InterfaceConstantTermId::new);

    let domain = super::super::common::decode_predicate_domain(
        read_u32(reader)?,
        crate::InterfaceValidationField::Reference,
    )?;

    Ok(InterfacePredicateSummary::new(dependency).with_condition(condition, domain))
}

#[cfg(test)]
mod tests {
    use bray_symbols::{DependencyCallInput, DependencyProjection, DependencyRequirement, DependencyRequirementKind, DependencySubject, DependencySubjectRoot};
    use super::{SemanticDecodeContext, WireReader, decode_dependency_contract, map_wire_error};
    use crate::{
        InterfaceDependencyContract, InterfaceLimit, InterfaceValidationError,
        InterfaceValidationLimits,
    };
    use bray_symbols::SymbolOrdinal;

    fn parameter(ordinal: u32) -> DependencySubject<crate::InterfaceIds> {
        DependencySubject::new(DependencySubjectRoot::Parameter(SymbolOrdinal::new(ordinal)), [])
    }

    fn encode(contract: &InterfaceDependencyContract) -> Vec<u8> {
        use crate::semantic::codec::traversal::{encode_optional_values, encode_values};

        let mut encoder = crate::wire::WireEncoder::new();

        encode_values(&mut encoder, &contract.synchronous_cleanup);
        encoder.write_u32(u32::from(contract.normal_completion));
        encode_values(&mut encoder, &contract.requirements);
        encode_optional_values(&mut encoder, contract.failure_outcomes.as_deref());
        encode_values(&mut encoder, &contract.captured_values);
        encode_values(&mut encoder, &contract.effects);

        encoder.bytes().to_vec()
    }

    fn decode(bytes: &[u8], limits: InterfaceValidationLimits) -> Result<InterfaceDependencyContract, InterfaceValidationError> {
        let mut reader = WireReader::new(bytes);
        let mut context = SemanticDecodeContext::new(limits);
        let contract = decode_dependency_contract(&mut reader, limits, &mut context)?;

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

        let contract = InterfaceDependencyContract::new([])
            .with_captured_values([crate::InterfaceNormalOutcome::new(None, []).with_storage(references, [])]);

        assert_eq!(decode(&encode(&contract), InterfaceValidationLimits::default()), Ok(contract));
    }

    #[test]
    fn reference_origins_that_break_their_invariants_are_rejected() {
        use bray_symbols::{DependencyBorrowRelation, DependencyReferenceKind};

        let relation = DependencyBorrowRelation::new(None, DependencySubject::new(DependencySubjectRoot::Result, []),
            DependencyReferenceKind::Borrow);

        let contract = InterfaceDependencyContract::new([])
            .with_captured_values([crate::InterfaceNormalOutcome::new(None, []).with_storage([relation.clone()], [])]);

        let mut encoder = crate::wire::WireEncoder::new();

        crate::semantic::codec::traversal::encode_value(&mut encoder, &relation);

        let relation_bytes = encoder.bytes().to_vec();
        let mut bytes = encode(&contract);

        let start = bytes.windows(relation_bytes.len()).position(|window| window == relation_bytes)
            .expect("the outcome encodes its relation");

        // The provenance is the relation's last word. An independent origin cannot claim an exact input address.
        let provenance = start + relation_bytes.len() - 4;

        bytes[provenance..provenance + 4].copy_from_slice(&1u32.to_le_bytes());

        assert_eq!(
            decode(&bytes, InterfaceValidationLimits::default()),
            Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency)),
        );
    }

    #[test]
    fn projected_implementation_requirements_are_rejected_in_every_subject() {
        let requirement = DependencySubject::new(
            DependencySubjectRoot::ImplementationRequirement((crate::InterfaceTypeId::new(1), crate::InterfaceTraitApplicationId::new(2))),
            [DependencyProjection::AnyElement],
        );

        let contract = InterfaceDependencyContract::new([])
            .with_captured_values([crate::InterfaceNormalOutcome::new(None, []).with_inactive_payloads([requirement])]);

        assert_eq!(
            decode(&encode(&contract), InterfaceValidationLimits::default()),
            Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency)),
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

        let effect = crate::InterfaceStorageEffect::Invocation(std::sync::Arc::new(bray_symbols::DependencyEffectInvocation {
            callable: crate::InterfaceCallableInstanceId::new(2),
            requirement: (crate::InterfaceTypeId::new(3), crate::InterfaceTraitApplicationId::new(4)),
            inputs: [(DependencySubject::new(DependencySubjectRoot::Receiver, []), [route].into())].into(),
        }));

        let contract = InterfaceDependencyContract::new([]).with_effects([effect]);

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
                    requirements: [DependencyRequirement::direct(parameter(4), DependencyRequirementKind::ValueDependencies)].into(),
                    complete: true,
                }])])
            .with_completion_reports([])
            .with_failure_outcomes(Some([crate::InterfaceFailureOutcome {
                kind: None,
                guard: None,
                effects: None,
                cell_changes: Some([].into()),
                report: Some([report].into()),
                writes: [(parameter(3), bray_symbols::CapturedValueTemplate::Input(crate::InterfaceConstantTermId::new(7)))].into(),
                references: [bray_symbols::DependencyBorrowRelation::new(
                    Some(parameter(3)), parameter(3), bray_symbols::DependencyReferenceKind::Borrow,
                )].into(),
                stored_values: [bray_symbols::DependencyStoredValue::new(path.clone(), [path], true)].into(),
            }]));

        assert_eq!(decode(&encode(&contract), InterfaceValidationLimits::default()), Ok(contract));
    }

    #[test]
    fn unordered_sets_decode_to_their_canonical_form() {
        let effects = crate::InterfaceStorageEffect::opaque_call();

        let contract = InterfaceDependencyContract::new([])
            .with_captured_values([crate::InterfaceNormalOutcome::new(None, []).with_effects(effects.clone())]);

        let mut reversed = contract.clone();

        reversed.captured_values = [crate::InterfaceNormalOutcome::new(None, [])
            .with_effects(effects.into_iter().rev())].into();

        let mut bytes = encode(&contract);
        let reversed_bytes = encode(&reversed);

        assert_eq!(bytes, reversed_bytes, "construction already sorts the set");

        // Swap the two encoded effect words of the outcome so the wire holds them out of order.
        let words = bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().expect("word"))).collect::<Vec<_>>();
        let first = words.windows(3).position(|window| window == [2, 5, 6]).expect("the outcome encodes its effect set");

        bytes[first * 4 + 4..first * 4 + 12].copy_from_slice(&[6u32.to_le_bytes(), 5u32.to_le_bytes()].concat());

        assert_eq!(decode(&bytes, InterfaceValidationLimits::default()), Ok(contract));
    }

    #[test]
    fn predicate_checking_domains_decode_and_reject_unknown_tags() {
        for (tag, domain) in [
            (0u32, bray_symbols::PredicateDomain::Value),
            (1, bray_symbols::PredicateDomain::Trusted),
            (2, bray_symbols::PredicateDomain::Execution),
        ] {
            let predicate =
                crate::InterfacePredicateSummary::new(crate::InterfaceDependencyContractId::new(3))
                    .with_condition(Some(crate::InterfaceConstantTermId::new(7)), domain);

            let mut bytes = [3, 1, 7, tag]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>();

            let mut reader = WireReader::new(&bytes);

            assert_eq!(
                super::decode_predicate_summary(&mut reader)
                    .expect("fixture `super::decode_predicate_summary` call must succeed"),
                predicate
            );

            reader
                .finish()
                .expect("fixture operation must finish successfully");

            let end = bytes.len();

            bytes[end - 4..].copy_from_slice(&3u32.to_le_bytes());

            assert!(super::decode_predicate_summary(&mut WireReader::new(&bytes)).is_err());
        }
    }

    #[test]
    fn synchronous_cleanup_types_decode_with_bounded_counts() {
        let limits = InterfaceValidationLimits::default();

        let decoded = decode_words(&[1, 1, 3, 1, 0, 0, 0, 2, 5, 6], limits)
            .expect("fixture encoded words must decode");

        assert_eq!(
            decoded,
            InterfaceDependencyContract::new([]).with_synchronous_cleanup([
                DependencyRequirement::SynchronousCleanup(
                    crate::InterfaceTypeId::new(3)
                )
            ])
        );

        assert!(matches!(
            decode_words(&[u32::MAX], limits),
            Err(InterfaceValidationError::ResourceLimitExceeded {
                limit: InterfaceLimit::RecordCount,
                ..
            })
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

        let decoded = decode_words(&words, InterfaceValidationLimits::default())
            .expect("fixture encoded words must decode");

        let expected =
            InterfaceDependencyContract::new([DependencyRequirement::result_call(
                crate::InterfaceCallableInstanceId::new(2),
                Some((
                    crate::InterfaceTypeId::new(3),
                    crate::InterfaceTraitApplicationId::new(4),
                )),
                [DependencyCallInput::new(
                    DependencySubjectRoot::Receiver,
                    [DependencyRequirement::direct(
                        DependencySubject::new(
                            DependencySubjectRoot::Parameter(SymbolOrdinal::new(5)),
                            [],
                        ),
                        DependencyRequirementKind::ValueDependencies,
                    )],
                    [DependencyRequirement::direct(
                        DependencySubject::new(
                            DependencySubjectRoot::EvaluationStorage,
                            [],
                        ),
                        DependencyRequirementKind::StorageAlive,
                    )],
                )],
                bray_symbols::DependencyCallOutput::Value,
            )]);

        assert_eq!(decoded, expected);

        assert!(matches!(
            decode_words(
                &words,
                InterfaceValidationLimits::default().with_semantic_type_depth(0)
            ),
            Err(InterfaceValidationError::ResourceLimitExceeded {
                limit: InterfaceLimit::SemanticTypeDepth,
                ..
            })
        ));
    }

    #[test]
    fn witness_dependencies_reject_unbounded_counts() {
        assert!(matches!(
            decode_words(
                &[0, 1, 1, 10, 1, 2, 1, 3, 4, u32::MAX],
                InterfaceValidationLimits::default()
            ),
            Err(InterfaceValidationError::ResourceLimitExceeded {
                limit: InterfaceLimit::RecordCount,
                ..
            }),
        ));
    }
    #[test]
    fn dependency_equations_decode_with_bounded_nesting() {
        let words = [
            0, 1, 1, 6, 1, 1, 7, 0, 0, 1, 7, 0, 0, 0, 0, 2, 5, 6,
        ];

        let variable = DependencyRequirement::variable(0, SymbolOrdinal::new(0));

        let expected =
            InterfaceDependencyContract::new([DependencyRequirement::fixed_point(
                [vec![variable.clone()]],
                [variable],
            )]);

        assert_eq!(
            decode_words(&words, InterfaceValidationLimits::default()),
            Ok(expected)
        );

        assert!(matches!(
            decode_words(
                &words,
                InterfaceValidationLimits::default().with_semantic_type_depth(0)
            ),
            Err(InterfaceValidationError::ResourceLimitExceeded {
                limit: InterfaceLimit::SemanticTypeDepth,
                ..
            })
        ));

        assert!(matches!(
            decode_words(
                &[0, 1, 1, 6, u32::MAX],
                InterfaceValidationLimits::default()
            ),
            Err(InterfaceValidationError::ResourceLimitExceeded {
                limit: InterfaceLimit::RecordCount,
                ..
            })
        ));
    }
}
