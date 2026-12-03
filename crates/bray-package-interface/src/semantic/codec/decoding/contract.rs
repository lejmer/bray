use bray_symbols::DependencyMutationKind;
use bray_symbols::DependencyStorageEffect;
use super::common::{decode_tag, validate_record_count};
use crate::semantic::codec::common::{
    REFERENCE_ALLOCATION, REFERENCE_BACKING_REGION, REFERENCE_EMPTY, REFERENCE_EXACT, REFERENCE_INPUT_ABSENT, REFERENCE_INPUT_REGIONS, REFERENCE_KIND_SHIFT, REFERENCE_NO_PAYLOAD,
    SemanticDecodeContext, map_wire_error, read_count, read_optional_u32, read_symbol_reference,
    read_symbol_references, read_u32,
};
use crate::semantic::codec::record::RecordTable;
use crate::semantic::model::{
    InterfaceCallableContract, InterfaceCallableContractClause, InterfaceCallablePhaseBehavior,
    InterfaceConstantTermId, InterfaceConstraint, InterfaceDependencyContract,
    InterfaceDependencyContractId, InterfaceDependencyGuard, InterfaceDependencyProjection,
    InterfaceDependencyRequirement, InterfaceDependencyRequirementKind, InterfaceDependencySubject,
    InterfaceDependencySubjectRoot, InterfaceImplementationInstanceId, InterfacePredicateSummary,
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
    let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut synchronous_cleanup = context.allocate_items(reader, count)?;

    for _ in 0..count {
        synchronous_cleanup.push(decode_dependency_requirement(reader, limits, context, 0)?);
    }

    let normal_completion =
        super::common::decode_bool(reader, crate::InterfaceValidationField::Dependency)?;

    let requirements = decode_dependency_requirements(reader, limits, context, 0)?;
    let failure_outcomes = decode_failure_outcomes(reader, limits, context)?;

    let captured_values = super::super::captured::decode_values(reader, limits, context)?;

    let effects = decode_dependency_effects(reader, limits, context)?;

    Ok(InterfaceDependencyContract::new(requirements)
        .with_failure_outcomes(failure_outcomes)
        .with_captured_values(captured_values)
        .with_effects(effects)
        .with_synchronous_cleanup(synchronous_cleanup)
        .with_normal_completion(normal_completion))
}

fn decode_failure_outcomes(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Option<Vec<crate::InterfaceFailureOutcome>>, InterfaceValidationError> {
    if !super::common::decode_bool(reader, crate::InterfaceValidationField::Dependency)? {
        return Ok(None);
    }

    let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut outcomes = context.allocate_items(reader, count)?;

    for _ in 0..count {
        let kind = match read_u32(reader)? {
            0 => None,
            1 => Some(bray_symbols::DependencyFailureKind::Panic),
            2 => Some(bray_symbols::DependencyFailureKind::Cancellation),
            value => return Err(crate::semantic::codec::invalid_discriminant(crate::InterfaceValidationField::Dependency, value)),
        };

        let guard = read_optional_u32(reader)?.map(InterfaceConstantTermId::new);
        let report = decode_optional_requirements(reader, limits, context)?.map(std::sync::Arc::from);

        let effects = decode_optional_effects(reader, limits, context)?;
        let cell_changes = decode_optional_effects(reader, limits, context)?;

        let (references, stored_values) = decode_dependency_storage(reader, limits, context)?;

        let writes = super::super::captured::decode_bindings(reader, limits, context)?;

        outcomes.push(crate::InterfaceFailureOutcome {
            kind, guard, report, effects, cell_changes, writes,
            references: references.into(), stored_values: stored_values.into(),
        });
    }

    Ok(Some(outcomes))
}

pub(in crate::semantic::codec) fn decode_optional_effects(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Option<std::sync::Arc<[crate::InterfaceStorageEffect]>>, InterfaceValidationError> {
    if super::common::decode_bool(reader, crate::InterfaceValidationField::Dependency)? {
        Ok(Some(decode_dependency_effects(reader, limits, context)?.into()))
    } else {
        Ok(None)
    }
}

pub(in crate::semantic::codec) fn decode_dependency_effects(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Vec<crate::InterfaceStorageEffect>, InterfaceValidationError> {
    let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;

    let mut effects = context.allocate_items(reader, count)?;

    for _ in 0..count {
        effects.push(decode_dependency_effect(reader, limits, context, true)?);
    }

    Ok(effects)
}

fn decode_dependency_effect(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    admit_prefix: bool,
) -> Result<crate::InterfaceStorageEffect, InterfaceValidationError> {
    let raw = read_u32(reader)?;

    Ok(match raw {
        10 if admit_prefix => {
            let retirement = decode_dependency_effect(reader, limits, context, false)?;
            let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;

            if count == 0 || !retirement.is_addressed_retirement() {
                return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
            }

            let mut discharged = context.allocate_items(reader, count)?;

            for _ in 0..count {
                let duty = decode_dependency_effect(reader, limits, context, false)?;

                if !duty.is_addressed_discharge() || !duty.is_valid_route() {
                    return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
                }

                discharged.push(duty);
            }

            retirement.with_retirement_discharges(discharged.into())
        }
        11 if admit_prefix => {
            let callable = crate::InterfaceCallableInstanceId::new(read_u32(reader)?);

            let requirement = (
                crate::InterfaceTypeId::new(read_u32(reader)?),
                crate::InterfaceTraitApplicationId::new(read_u32(reader)?),
            );

            let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
            let mut inputs = context.allocate_items(reader, count)?;

            for _ in 0..count {
                let root = decode_dependency_subject(reader, limits, context)?;
                let route_count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
                let mut routes = context.allocate_items(reader, route_count)?;

                for _ in 0..route_count {
                    let route = decode_dependency_effect(reader, limits, context, false)?;

                    if !matches!(route, DependencyStorageEffect::Indirect { .. }) {
                        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
                    }

                    routes.push(route);
                }

                inputs.push((root, routes.into()));
            }

            DependencyStorageEffect::Invocation(std::sync::Arc::new(bray_symbols::DependencyEffectInvocation {
                callable, requirement, inputs: inputs.into(),
            }))
        }
        7 => {
            let kind = decode_mutation(reader)?;
            let access_type = read_optional_u32(reader)?.map(crate::InterfaceTypeId::new);

            let ambient = match read_u32(reader)? {
                0 => false,
                1 => true,
                value => return Err(crate::semantic::codec::invalid_discriminant(crate::InterfaceValidationField::Dependency, value)),
            };

            DependencyStorageEffect::UnboundedMutation { kind, access_type, ambient }
        }
        0 => DependencyStorageEffect::Unknown,
        6 => DependencyStorageEffect::Ambient,
        5 => DependencyStorageEffect::Escape,
        4 => DependencyStorageEffect::Atomic,
        1 | 8 => DependencyStorageEffect::Direct { addressed: raw == 1,
            subject: decode_dependency_subject(reader, limits, context)?,
            kind: decode_mutation(reader)?,
            access_type: read_optional_u32(reader)?.map(crate::InterfaceTypeId::new),
        },
        2 | 9 => DependencyStorageEffect::Indirect { addressed: raw == 2,
            reference: decode_dependency_subject(reader, limits, context)?,
            reads: {
                let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
                let mut reads = context.allocate_items(reader, count)?;

                for _ in 0..count { reads.push(read_u32(reader)?); }

                reads.into()
            },
            projections: decode_dependency_projections(reader, limits, context)?.into(),
            kind: decode_mutation(reader)?,
            access_type: read_optional_u32(reader)?.map(crate::InterfaceTypeId::new),
        },
        _ => {
            return Err(crate::semantic::codec::invalid_discriminant(
                crate::InterfaceValidationField::Dependency,
                raw,
            ));
        }
    })
}

pub(in crate::semantic::codec) fn decode_dependency_storage(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<(
    Vec<bray_symbols::DependencyBorrowRelation<InterfaceDependencySubject, InterfaceDependencyProjection>>,
    Vec<bray_symbols::DependencyStoredValue<InterfaceDependencySubject>>,
), InterfaceValidationError> {
    let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut borrows = context.allocate_items(reader, count)?;

    for _ in 0..count {
        let attributes = read_u32(reader)?;
        let independent = attributes & REFERENCE_INPUT_ABSENT != 0;
        let exact = attributes & REFERENCE_EXACT != 0;

        let regions = attributes & REFERENCE_INPUT_REGIONS != 0;
        let allocation = attributes & REFERENCE_ALLOCATION != 0;
        let empty = attributes & REFERENCE_EMPTY != 0;
        let no_payload = attributes & REFERENCE_NO_PAYLOAD != 0;
        let backing_region = attributes & REFERENCE_BACKING_REGION != 0;

        if exact && (independent || regions) || allocation && (independent || exact)
            || empty && (!independent || exact || regions || allocation)
            || no_payload && (!independent || exact || regions || allocation || empty)
            || backing_region && (!independent || exact || allocation || empty || no_payload) {
            return Err(crate::semantic::codec::invalid_discriminant(
                crate::InterfaceValidationField::Discriminant,
                attributes,
            ));
        }

        let kind = decode_tag((attributes & !REFERENCE_BACKING_REGION) >> REFERENCE_KIND_SHIFT)?;

        let entry = if independent {
            None
        } else {
            Some(decode_dependency_subject(reader, limits, context)?)
        };

        let exit = decode_dependency_subject(reader, limits, context)?;

        let mut relation = if no_payload {
            bray_symbols::DependencyBorrowRelation::new_no_payload(exit, kind)
        } else if backing_region {
            bray_symbols::DependencyBorrowRelation::new_backing_region(exit, kind)
        } else if empty {
            bray_symbols::DependencyBorrowRelation::new_empty(exit, kind)
        } else if allocation {
            if kind != bray_symbols::DependencyReferenceKind::Address {
                return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
            }

            bray_symbols::DependencyBorrowRelation::new_allocation(entry.expect("allocation attributes require their subject"), exit, kind)
        } else { bray_symbols::DependencyBorrowRelation::new(entry, exit, kind) }
            .with_provenance(if regions {
                bray_symbols::DependencyReferenceProvenance::InputRegions
            } else if exact {
                bray_symbols::DependencyReferenceProvenance::Exact
            } else {
                bray_symbols::DependencyReferenceProvenance::Alternatives
            });

        if !independent {
            let dereferences = read_u32(reader)?;

            if allocation && dereferences != 0 {
                return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
            }

            relation = relation
                .with_dereferences(dereferences)
                .with_target_projections(decode_dependency_projections(reader, limits, context)?);
        }

        borrows.push(relation);
    }

    let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut stored_values = context.allocate_items(reader, count)?;

    for _ in 0..count {
        let destination = decode_stored_value_path(reader, limits, context)?;
        let complete = super::common::decode_bool(reader, crate::InterfaceValidationField::Dependency)?;
        let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
        let mut sources = context.allocate_items(reader, count)?;

        for _ in 0..count {
            sources.push(decode_stored_value_path(reader, limits, context)?);
        }

        if sources.windows(2).any(|pair| pair[0] >= pair[1])
            || stored_values.last().is_some_and(|previous: &bray_symbols::DependencyStoredValue<InterfaceDependencySubject>| previous.destination() >= &destination)
        {
            return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
        }

        stored_values.push(bray_symbols::DependencyStoredValue::new(destination, sources, complete));
    }

    Ok((borrows, stored_values))
}

fn decode_stored_value_path(
    reader: &mut WireReader<'_>, limits: InterfaceValidationLimits, context: &mut SemanticDecodeContext,
) -> Result<bray_symbols::DependencyStoredValuePath<InterfaceDependencySubject>, InterfaceValidationError> {
    let subject = decode_dependency_subject(reader, limits, context)?;
    let dereferences = read_u32(reader)?;

    limits.check(InterfaceLimit::SemanticTypeDepth, u64::from(dereferences))?;

    if u64::from(dereferences) > bray_symbols::EXECUTION_CONDITION_WORK_LIMIT as u64 {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
    }

    Ok(bray_symbols::DependencyStoredValuePath::new(subject, dereferences))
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

    let lifecycle_count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut lifecycle_obligations = context.allocate_items(reader, lifecycle_count)?;

    for _ in 0..lifecycle_count {
        lifecycle_obligations.push(decode_tag(read_u32(reader)?)?);
    }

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

pub(super) fn decode_dependency_requirement(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    depth: u64,
) -> Result<InterfaceDependencyRequirement, InterfaceValidationError> {
    limits.check(InterfaceLimit::SemanticTypeDepth, depth)?;

    let raw = read_u32(reader)?;

    match raw {
        10 => {
            let ty = crate::InterfaceTypeId::new(read_u32(reader)?);

            let requirements =
                decode_dependency_requirements(reader, limits, context, depth.saturating_add(1))?;

            Ok(InterfaceDependencyRequirement::cleanup_dependencies(
                ty,
                requirements,
            ))
        }
        7 => Ok(InterfaceDependencyRequirement::synchronous_cleanup(
            crate::InterfaceTypeId::new(read_u32(reader)?),
        )),
        11 => {
            let subject = decode_dependency_subject(reader, limits, context)?;

            Ok(InterfaceDependencyRequirement::synchronous_input_cleanup(
                subject,
                crate::InterfaceTypeId::new(read_u32(reader)?),
            ))
        }
        8 => Ok(InterfaceDependencyRequirement::finalizer_body_cleanup(
            crate::InterfaceTypeId::new(read_u32(reader)?),
        )),
        9 => {
            let provider = read_symbol_reference(reader, context)?;
            let substitution = crate::InterfaceGenericSubstitutionId::new(read_u32(reader)?);

            let contextual_self = read_optional_u32(reader)?
                .map(|subject| {
                    read_symbol_reference(reader, context)
                        .map(|context| (context, crate::InterfaceTypeId::new(subject)))
                })
                .transpose()?;

            Ok(InterfaceDependencyRequirement::default_cleanup(
                provider,
                substitution,
                contextual_self,
            ))
        }
        1 => Ok(InterfaceDependencyRequirement::new(
            decode_dependency_subject(reader, limits, context)?,
            decode_dependency_requirement_kind(reader)?,
        )),
        2 => {
            let guard = decode_dependency_guard(reader, limits, context)?;

            let requirements =
                decode_dependency_requirements(reader, limits, context, depth.saturating_add(1))?;

            Ok(InterfaceDependencyRequirement::guarded(guard, requirements))
        }
        5 => Ok(InterfaceDependencyRequirement::variable(
            read_u32(reader)?,
            SymbolOrdinal::new(read_u32(reader)?),
        )),
        6 => {
            let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
            let mut definitions = context.allocate_items(reader, count)?;

            for _ in 0..count {
                definitions.push(decode_dependency_requirements(
                    reader,
                    limits,
                    context,
                    depth.saturating_add(1),
                )?);
            }

            let result =
                decode_dependency_requirements(reader, limits, context, depth.saturating_add(1))?;

            Ok(InterfaceDependencyRequirement::fixed_point(
                definitions,
                result,
            ))
        }
        3 | 4 => {
            let output = decode_tag(read_u32(reader)?)?;
            let callable = crate::InterfaceCallableInstanceId::new(read_u32(reader)?);

            let requirement = if raw == 3 {
                Some((
                    crate::InterfaceTypeId::new(read_u32(reader)?),
                    crate::InterfaceTraitApplicationId::new(read_u32(reader)?),
                ))
            } else {
                None
            };

            let inputs = decode_dependency_call_inputs(reader, limits, context, depth)?;

            Ok(InterfaceDependencyRequirement::result_call(
                callable,
                requirement,
                inputs,
                output,
            ))
        }
        _ => Err(crate::semantic::codec::invalid_discriminant(
            crate::InterfaceValidationField::Dependency,
            raw,
        )),
    }
}

fn decode_dependency_call_inputs(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    depth: u64,
) -> Result<Vec<crate::InterfaceDependencyCallInput>, InterfaceValidationError> {
    let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut inputs = context.allocate_items(reader, count)?;

    for _ in 0..count {
        let input = decode_dependency_subject(reader, limits, context)?;

        if !input.projections.is_empty() {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Dependency,
            ));
        }

        let values =
            decode_dependency_requirements(reader, limits, context, depth.saturating_add(1))?;

        let storage =
            decode_dependency_requirements(reader, limits, context, depth.saturating_add(1))?;

        inputs.push(crate::InterfaceDependencyCallInput::new(
            input.root, values, storage,
        ));
    }

    Ok(inputs)
}

pub(in crate::semantic::codec) fn decode_optional_requirements(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Option<Vec<InterfaceDependencyRequirement>>, InterfaceValidationError> {
    if super::common::decode_bool(reader, crate::InterfaceValidationField::Dependency)? {
        Ok(Some(decode_dependency_requirements(reader, limits, context, 0)?))
    } else {
        Ok(None)
    }
}

pub(in crate::semantic::codec) fn decode_dependency_requirements(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    depth: u64,
) -> Result<Vec<InterfaceDependencyRequirement>, InterfaceValidationError> {
    let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;
    let mut requirements = context.allocate_items(reader, count)?;

    for _ in 0..count {
        requirements.push(decode_dependency_requirement(
            reader, limits, context, depth,
        )?);
    }

    Ok(requirements)
}

pub(in crate::semantic::codec) fn decode_dependency_subject(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceDependencySubject, InterfaceValidationError> {
    let root_raw = read_u32(reader)?;

    let root = match root_raw {
        1 => InterfaceDependencySubjectRoot::Receiver,
        2 => InterfaceDependencySubjectRoot::Parameter(SymbolOrdinal::new(read_u32(reader)?)),
        3 => InterfaceDependencySubjectRoot::Result,
        8 => InterfaceDependencySubjectRoot::EvaluationStorage,
        4 => {
            InterfaceDependencySubjectRoot::ScopedCapability(SymbolOrdinal::new(read_u32(reader)?))
        }
        5 => InterfaceDependencySubjectRoot::ImplementationWitness(
            InterfaceImplementationInstanceId::new(read_u32(reader)?),
        ),
        9 => InterfaceDependencySubjectRoot::ImplementationRequirement(
            crate::InterfaceTypeId::new(read_u32(reader)?),
            crate::InterfaceTraitApplicationId::new(read_u32(reader)?),
        ),
        6 => InterfaceDependencySubjectRoot::ProductStatic(read_symbol_reference(reader, context)?),
        7 => InterfaceDependencySubjectRoot::ExactThreadStatic(read_symbol_reference(
            reader, context,
        )?),
        10 | 11 => InterfaceDependencySubjectRoot::StaticInstance(
            super::super::captured::decode_static_reference(reader, limits, context)?,
            if root_raw == 10 { bray_symbols::StaticStorageDuration::Product }
            else { bray_symbols::StaticStorageDuration::ExactThread },
        ),
        _ => {
            return Err(crate::semantic::codec::invalid_discriminant(
                crate::InterfaceValidationField::Dependency,
                root_raw,
            ));
        }
    };

    let projections = decode_dependency_projections(reader, limits, context)?;

    Ok(InterfaceDependencySubject::new(root, projections))
}

pub(in crate::semantic::codec) fn decode_dependency_projections(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Vec<InterfaceDependencyProjection>, InterfaceValidationError> {
    let count = read_count(reader, limits, InterfaceLimit::RecordCount)?;

    let mut projections = context.allocate_items(reader, count)?;

    for _ in 0..count {
        let raw = read_u32(reader)?;

        projections.push(match raw {
            1 => {
                InterfaceDependencyProjection::ProductField(read_symbol_reference(reader, context)?)
            }
            2 => InterfaceDependencyProjection::TupleElement(SymbolOrdinal::new(read_u32(reader)?)),
            3 => InterfaceDependencyProjection::Element(InterfaceConstantTermId::new(read_u32(
                reader,
            )?)),
            4 => InterfaceDependencyProjection::NullableValue,
            5 => InterfaceDependencyProjection::UnionPayloadField(read_symbol_reference(
                reader, context,
            )?),
            6 => InterfaceDependencyProjection::OwnedTarget,
            7 => InterfaceDependencyProjection::UninitPayload,
            8 => InterfaceDependencyProjection::AnyElement,
            9 => InterfaceDependencyProjection::AddressTarget,
            _ => {
                return Err(crate::semantic::codec::invalid_discriminant(
                    crate::InterfaceValidationField::Dependency,
                    raw,
                ));
            }
        });
    }

    Ok(projections)
}

pub(super) fn decode_dependency_guard(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceDependencyGuard, InterfaceValidationError> {
    let raw = read_u32(reader)?;

    match raw {
        1 => Ok(InterfaceDependencyGuard::NullablePresent(
            decode_dependency_subject(reader, limits, context)?,
        )),
        2 => Ok(InterfaceDependencyGuard::ActiveUnionVariant {
            subject: decode_dependency_subject(reader, limits, context)?,
            variant: read_symbol_reference(reader, context)?,
        }),
        _ => Err(crate::semantic::codec::invalid_discriminant(
            crate::InterfaceValidationField::Dependency,
            raw,
        )),
    }
}

pub(super) fn decode_dependency_requirement_kind(
    reader: &mut WireReader<'_>,
) -> Result<InterfaceDependencyRequirementKind, InterfaceValidationError> {
    let raw = read_u32(reader)?;

    match raw {
        1 => Ok(InterfaceDependencyRequirementKind::StorageAlive),
        7 => Ok(InterfaceDependencyRequirementKind::ValueDependencies),
        2 => Ok(InterfaceDependencyRequirementKind::StorageInitialized),
        3 => Ok(InterfaceDependencyRequirementKind::ExclusiveMutationAuthority),
        4 => Ok(InterfaceDependencyRequirementKind::BorrowCapabilityActive(
            decode_tag(read_u32(reader)?)?,
        )),
        5 => Ok(InterfaceDependencyRequirementKind::ScopedCapabilityLive),
        6 => Ok(InterfaceDependencyRequirementKind::LifecycleObligation(
            decode_tag(read_u32(reader)?)?,
        )),
        _ => Err(crate::semantic::codec::invalid_discriminant(
            crate::InterfaceValidationField::Dependency,
            raw,
        )),
    }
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

fn decode_mutation(
    reader: &mut WireReader<'_>,
) -> Result<bray_symbols::DependencyMutationKind<crate::InterfaceTypeId>, InterfaceValidationError>
{

    Ok(match read_u32(reader)? {
        1 => DependencyMutationKind::Write,
        2 => DependencyMutationKind::Consume,
        3 => DependencyMutationKind::Retire,
        4 => DependencyMutationKind::Atomic,
        5 => DependencyMutationKind::Replace(crate::InterfaceTypeId::new(read_u32(reader)?)),
        6 => DependencyMutationKind::Clear,
        7 => DependencyMutationKind::Escape,
        8 => DependencyMutationKind::Cleanup(crate::InterfaceTypeId::new(read_u32(reader)?)),
        9 => DependencyMutationKind::Dispose(crate::InterfaceTypeId::new(read_u32(reader)?)),
        10 => DependencyMutationKind::Discharge(crate::InterfaceTypeId::new(read_u32(reader)?)),
        tag @ (11 | 12) => DependencyMutationKind::DisposeCaptured {
            ty: crate::InterfaceTypeId::new(read_u32(reader)?), include_inline: tag == 12,
        },
        raw => {
            return Err(crate::semantic::codec::invalid_discriminant(
                crate::InterfaceValidationField::Dependency,
                raw,
            ));
        }
    })
}

#[cfg(test)]
mod tests {
    use crate::semantic::codec::common::{REFERENCE_EXACT, REFERENCE_INPUT_ABSENT, REFERENCE_INPUT_REGIONS, REFERENCE_KIND_SHIFT};
    use super::{SemanticDecodeContext, WireReader, decode_dependency_contract, map_wire_error};
    use crate::{
        InterfaceDependencyContract, InterfaceDependencyRequirement,
        InterfaceDependencyRequirementKind, InterfaceDependencySubject,
        InterfaceDependencySubjectRoot, InterfaceLimit, InterfaceValidationError,
        InterfaceValidationLimits,
    };
    use bray_symbols::SymbolOrdinal;

    #[test]
    fn independent_reference_origins_cannot_claim_exact_input_identity() {

        let attributes = (2 << REFERENCE_KIND_SHIFT) | REFERENCE_INPUT_ABSENT;
        let mut words = [1, attributes, 3, 0, 0];
        let limits = InterfaceValidationLimits::default();
        let contract = decode_storage_words(&words, limits).expect("fixture encoded words must decode");

        assert_eq!(contract.0.len(), 1);
        assert!(contract.0[0].entry().is_none());
        assert!(!contract.0[0].is_exact());

        words[1] |= REFERENCE_INPUT_REGIONS;

        let contract = decode_storage_words(&words, limits).expect("region provenance must decode");

        assert_eq!(
            contract.0[0].provenance(),
            bray_symbols::DependencyReferenceProvenance::InputRegions
        );

        words[1] |= REFERENCE_EXACT;

        assert!(decode_storage_words(&words, limits).is_err());

        // Physical input independence carries no ordinary borrow lifetime.
        words[1] = (1 << REFERENCE_KIND_SHIFT) | REFERENCE_INPUT_ABSENT;

        let contract = decode_storage_words(&words, limits).expect("independent borrow origin must decode");

        assert_eq!(
            contract.0[0].kind(),
            bray_symbols::DependencyReferenceKind::Borrow
        );

        assert!(contract.0[0].entry().is_none());

        words[1] = (2 << REFERENCE_KIND_SHIFT) | REFERENCE_INPUT_ABSENT
            | crate::semantic::codec::common::REFERENCE_ALLOCATION;

        assert!(decode_storage_words(&words, limits).is_err(), "an allocation requires its producer identity");

        words[1] = attributes | crate::semantic::codec::common::REFERENCE_EMPTY;

        let contract = decode_storage_words(&words, limits).expect("known empty reference must decode");

        assert!(contract.0[0].is_empty_reference());

        for invalid in [REFERENCE_EXACT, REFERENCE_INPUT_REGIONS, crate::semantic::codec::common::REFERENCE_ALLOCATION] {
            words[1] = attributes | crate::semantic::codec::common::REFERENCE_EMPTY | invalid;

            assert!(decode_storage_words(&words, limits).is_err(), "an empty reference has no input or allocation origin");
        }

        words[1] = attributes | crate::semantic::codec::common::REFERENCE_NO_PAYLOAD;

        let contract = decode_storage_words(&words, limits).expect("inactive reference slot must decode");

        assert!(contract.0[0].is_no_payload());
        assert!(!contract.0[0].is_empty_reference());

        for invalid in [REFERENCE_EXACT, REFERENCE_INPUT_REGIONS, crate::semantic::codec::common::REFERENCE_ALLOCATION,
            crate::semantic::codec::common::REFERENCE_EMPTY] {
            words[1] = attributes | crate::semantic::codec::common::REFERENCE_NO_PAYLOAD | invalid;

            assert!(decode_storage_words(&words, limits).is_err(), "inactive slots have no address or input origin");
        }
    }

    #[test]
    fn backing_region_origin_round_trips_without_an_input_address() {
        use crate::semantic::codec::common::{REFERENCE_ALLOCATION, REFERENCE_BACKING_REGION, REFERENCE_EMPTY, REFERENCE_NO_PAYLOAD};
        use bray_symbols::{DependencyBorrowRelation, DependencyReferenceKind};

        let relation = DependencyBorrowRelation::new_backing_region(
            InterfaceDependencySubject::new(InterfaceDependencySubjectRoot::Result, []),
            DependencyReferenceKind::Borrow,
        );

        let mut encoder = crate::wire::WireEncoder::new();

        crate::semantic::codec::encoding::contract::encode_dependency_storage(&mut encoder, std::slice::from_ref(&relation), &[]);

        let mut words = encoder.bytes().chunks_exact(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("the format encodes words")))
            .collect::<Vec<_>>();

        let limits = InterfaceValidationLimits::default();
        let decoded = decode_storage_words(&words, limits).expect("a backing region must survive import");

        assert_eq!(decoded.0, vec![relation]);
        assert!(decoded.1.is_empty());

        let attributes = words[1];

        assert_ne!(attributes & REFERENCE_BACKING_REGION, 0);

        for invalid in [REFERENCE_EXACT, REFERENCE_ALLOCATION, REFERENCE_EMPTY, REFERENCE_NO_PAYLOAD] {
            words[1] = attributes | invalid;

            assert!(decode_storage_words(&words, limits).is_err());
        }

        words[1] = attributes & !REFERENCE_INPUT_ABSENT;

        assert!(decode_storage_words(&words, limits).is_err());
    }

    #[test]
    fn allocation_region_origin_round_trips_without_address_authority() {
        use crate::semantic::codec::common::{REFERENCE_ALLOCATION, REFERENCE_INPUT_REGIONS};
        use bray_symbols::{DependencyBorrowRelation, DependencyReferenceKind, DependencyReferenceProvenance};

        let subject = InterfaceDependencySubject::new(InterfaceDependencySubjectRoot::Result, []);

        let relation = DependencyBorrowRelation::new_allocation(
            subject.clone(), subject, DependencyReferenceKind::Address,
        ).with_provenance(DependencyReferenceProvenance::InputRegions);

        let mut encoder = crate::wire::WireEncoder::new();

        crate::semantic::codec::encoding::contract::encode_dependency_storage(
            &mut encoder, std::slice::from_ref(&relation), &[],
        );

        let words = encoder.bytes().chunks_exact(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("the format encodes words")))
            .collect::<Vec<_>>();

        let attributes = words[1];

        assert_ne!(attributes & REFERENCE_ALLOCATION, 0);
        assert_ne!(attributes & REFERENCE_INPUT_REGIONS, 0);

        let decoded = decode_storage_words(&words, InterfaceValidationLimits::default())
            .expect("an allocation region must survive import without becoming an address");

        assert_eq!(decoded.0, vec![relation]);
        assert!(decoded.1.is_empty());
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
    fn pending_invocation_effects_round_trip_with_their_input_routes() {
        let route = bray_symbols::DependencyStorageEffect::Indirect {
            addressed: false,
            reference: InterfaceDependencySubject::new(InterfaceDependencySubjectRoot::Parameter(SymbolOrdinal::new(1)), []),
            reads: [].into(),
            projections: [crate::InterfaceDependencyProjection::AnyElement].into(),
            kind: bray_symbols::DependencyMutationKind::Write,
            access_type: None,
        };

        let effect = crate::InterfaceStorageEffect::Invocation(std::sync::Arc::new(bray_symbols::DependencyEffectInvocation {
            callable: crate::InterfaceCallableInstanceId::new(2),
            requirement: (crate::InterfaceTypeId::new(3), crate::InterfaceTraitApplicationId::new(4)),
            inputs: [(InterfaceDependencySubject::new(InterfaceDependencySubjectRoot::Receiver, []), [route].into())].into(),
        }));

        let mut encoder = crate::wire::WireEncoder::new();

        crate::semantic::codec::encoding::contract::encode_dependency_effects(&mut encoder, std::slice::from_ref(&effect));

        let limits = InterfaceValidationLimits::default();
        let mut reader = WireReader::new(encoder.bytes());
        let mut context = SemanticDecodeContext::new(limits);

        assert_eq!(super::decode_dependency_effects(&mut reader, limits, &mut context), Ok(vec![effect]));

        reader.finish().expect("a pending invocation consumes its complete encoding");
    }

    fn decode_storage_words(
        words: &[u32],
        limits: InterfaceValidationLimits,
    ) -> Result<(
        Vec<bray_symbols::DependencyBorrowRelation<InterfaceDependencySubject, crate::InterfaceDependencyProjection>>,
        Vec<bray_symbols::DependencyStoredValue<InterfaceDependencySubject>>,
    ), InterfaceValidationError> {
        let bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>();
        let mut reader = WireReader::new(&bytes);
        let mut context = SemanticDecodeContext::new(limits);
        let storage = super::decode_dependency_storage(&mut reader, limits, &mut context)?;

        reader.finish().map_err(map_wire_error)?;

        Ok(storage)
    }

    fn decode_words(
        words: &[u32],
        limits: InterfaceValidationLimits,
    ) -> Result<InterfaceDependencyContract, InterfaceValidationError> {
        let bytes = words
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect::<Vec<_>>();

        let mut reader = WireReader::new(&bytes);
        let mut context = SemanticDecodeContext::new(limits);
        let contract = decode_dependency_contract(&mut reader, limits, &mut context)?;

        reader.finish().map_err(map_wire_error)?;

        Ok(contract)
    }

    #[test]
    fn synchronous_cleanup_types_decode_with_bounded_counts() {
        let limits = InterfaceValidationLimits::default();

        let decoded = decode_words(&[1, 7, 3, 1, 0, 0, 0, 2, 0, 5], limits)
            .expect("fixture encoded words must decode");

        assert_eq!(
            decoded,
            InterfaceDependencyContract::new([]).with_synchronous_cleanup([
                crate::InterfaceDependencyRequirement::synchronous_cleanup(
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
    fn failure_writes_and_reports_decode_with_separate_support() {
        let decoded = decode_words(
            &[
                0, 1, 0, // No synchronous cleanup or explicit result dependencies.
                1, 1, // Known failure outcomes with one row.
                0, 0, // Unspecified failure kind and guard.
                1, 1, 1, 2, 3, 0, 7, // An abnormal report borrowing parameter three.
                0, // Opaque failure effects.
                1, 0, // An explicit empty set of typed cell updates.
                1, 65, 2, 3, 0, 2, 3, 0, 0, 0, // One exact borrowed reference written to parameter three.
                1, 2, 3, 0, 0, 1, 1, 2, 3, 0, 0, // Its complete stored-value dependency.
                1, 2, 3, 0, 0, 7, // One write to parameter three from captured term seven.
                1, // One normal outcome.
                1, 0, // An independent normal report.
                1, 3, 0, 1, 1, 1, 2, 4, 0, 7, // Complete result payload borrowing parameter four.
                2, 0, 5, // Normal effects.
                0, // No normal typed cell updates.
                1, 0, // Empty ownership layout.
                0, 0, 0, 0, 0, 0, // No carriers, references, stored values, inactive slots, guard or writes.
                2, 0, 5, // Possible effects.
            ],
            InterfaceValidationLimits::default(),
        )
        .expect("fixture encoded words must decode");

        assert_eq!(
            decoded,
            InterfaceDependencyContract::new([])
                .with_captured_values([crate::InterfaceNormalOutcome::new(None, [])
                    .with_effects(crate::InterfaceStorageEffect::opaque_call())
                    .with_report_payloads([bray_symbols::CapturedReportPayload {
                        destination: InterfaceDependencySubject::new(InterfaceDependencySubjectRoot::Result, []),
                        requirements: [InterfaceDependencyRequirement::new(
                            InterfaceDependencySubject::new(
                                InterfaceDependencySubjectRoot::Parameter(SymbolOrdinal::new(4)), [],
                            ),
                            InterfaceDependencyRequirementKind::ValueDependencies,
                        )].into(),
                        complete: true,
                    }])])
                .with_completion_reports([])
                .with_failure_outcomes(Some([crate::InterfaceFailureOutcome {
                    kind: None,
                    guard: None,
                    effects: None,
                    cell_changes: Some([].into()),
                    report: Some([InterfaceDependencyRequirement::new(
                        InterfaceDependencySubject::new(InterfaceDependencySubjectRoot::Parameter(SymbolOrdinal::new(3)), []),
                        InterfaceDependencyRequirementKind::ValueDependencies,
                    )].into()),
                    writes: [(
                        InterfaceDependencySubject::new(InterfaceDependencySubjectRoot::Parameter(SymbolOrdinal::new(3)), []),
                        bray_symbols::CapturedValueTemplate::Input(crate::InterfaceConstantTermId::new(7)),
                    )].into(),
                    references: [bray_symbols::DependencyBorrowRelation::new(
                        Some(InterfaceDependencySubject::new(
                            InterfaceDependencySubjectRoot::Parameter(SymbolOrdinal::new(3)),
                            [],
                        )),
                        InterfaceDependencySubject::new(
                            InterfaceDependencySubjectRoot::Parameter(SymbolOrdinal::new(3)),
                            [],
                        ),
                        bray_symbols::DependencyReferenceKind::Borrow,
                    )].into(),
                    stored_values: [bray_symbols::DependencyStoredValue::new(
                        bray_symbols::DependencyStoredValuePath::new(
                            InterfaceDependencySubject::new(
                                InterfaceDependencySubjectRoot::Parameter(SymbolOrdinal::new(3)),
                                [],
                            ),
                            0,
                        ),
                        [bray_symbols::DependencyStoredValuePath::new(
                            InterfaceDependencySubject::new(
                                InterfaceDependencySubjectRoot::Parameter(SymbolOrdinal::new(3)),
                                [],
                            ),
                            0,
                        )],
                        true,
                    )].into(),
                }]))
        );
    }

    #[test]
    fn witness_dependencies_decode_separate_value_and_storage_inputs() {
        let words = [
            0, // No synchronous cleanup obligations.
            1, // Normal completion is possible.
            1, // One result requirement.
            3, 1, 2, 3, 4, 1, // Value-output witness call and one input.
            1, 0, // Receiver input with no projection.
            1, 1, 2, 5, 0, 7, // Values carried by parameter five.
            1, 1, 8, 0, 1, // Evaluation-owned storage.
            0, // No abnormal report output.
            0, // No normal outcome rows.
            2, 0, 5, // Unknown effects and input escapes.
        ];

        let decoded = decode_words(&words, InterfaceValidationLimits::default())
            .expect("fixture encoded words must decode");

        let expected =
            InterfaceDependencyContract::new([InterfaceDependencyRequirement::result_call(
                crate::InterfaceCallableInstanceId::new(2),
                Some((
                    crate::InterfaceTypeId::new(3),
                    crate::InterfaceTraitApplicationId::new(4),
                )),
                [crate::InterfaceDependencyCallInput::new(
                    InterfaceDependencySubjectRoot::Receiver,
                    [InterfaceDependencyRequirement::new(
                        InterfaceDependencySubject::new(
                            InterfaceDependencySubjectRoot::Parameter(SymbolOrdinal::new(5)),
                            [],
                        ),
                        InterfaceDependencyRequirementKind::ValueDependencies,
                    )],
                    [InterfaceDependencyRequirement::new(
                        InterfaceDependencySubject::new(
                            InterfaceDependencySubjectRoot::EvaluationStorage,
                            [],
                        ),
                        InterfaceDependencyRequirementKind::StorageAlive,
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
    fn witness_dependencies_reject_projected_inputs_and_unbounded_counts() {
        assert!(matches!(
            decode_storage_words(
                &[0, 1, 3, 0, u32::MAX],
                InterfaceValidationLimits::default(),
            ),
            Err(InterfaceValidationError::ResourceLimitExceeded { limit: InterfaceLimit::SemanticTypeDepth, .. }),
        ));

        // Two stored-value records may not name the same destination on the wire.
        assert_eq!(
            decode_storage_words(
                &[0, 2, 3, 0, 0, 1, 0, 3, 0, 0, 1, 0],
                InterfaceValidationLimits::default(),
            ),
            Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency)),
        );

        assert_eq!(
            decode_words(
                &[0, 1, 1, 3, 1, 2, 3, 4, 1, 1, 1, 4, 0, 0],
                InterfaceValidationLimits::default()
            ),
            Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Dependency
            )),
        );

        assert!(matches!(
            decode_words(
                &[0, 1, 1, 3, 1, 2, 3, 4, u32::MAX],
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
            0, 1, 1, 6, 1, 1, 5, 0, 0, 1, 5, 0, 0, 0, 0, 2, 0, 5,
        ];

        let variable = InterfaceDependencyRequirement::variable(0, SymbolOrdinal::new(0));

        let expected =
            InterfaceDependencyContract::new([InterfaceDependencyRequirement::fixed_point(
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
