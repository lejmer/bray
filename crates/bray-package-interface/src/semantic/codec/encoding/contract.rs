use bray_symbols::{DependencyProjection, DependencySubject};
use bray_symbols::DependencyMutationKind;
use bray_symbols::DependencyStorageEffect;
use super::bundle::section;
use super::model::EncodedSemanticSection;
use crate::semantic::codec::common::{
    REFERENCE_ALLOCATION, REFERENCE_BACKING_REGION, REFERENCE_EMPTY, REFERENCE_EXACT, REFERENCE_INPUT_ABSENT, REFERENCE_INPUT_REGIONS, REFERENCE_KIND_SHIFT, REFERENCE_NO_PAYLOAD,
    write_count, write_optional_u32, write_symbol_reference, write_symbol_references,
};
use crate::semantic::codec::record::encode_record_table;
use crate::semantic::codec::traversal::{encode_optional_values, encode_value, encode_values};
use crate::semantic::model::{
    InterfaceCallableContractClause, InterfaceCallableContractClauseValue,
    InterfaceCallablePhaseBehavior, InterfaceConstraintKind,
};
use crate::tag::WireTag;
use crate::wire::WireEncoder;
use crate::{InterfaceSectionTag, InterfaceSemantics};

pub(in crate::semantic::codec) fn encode_dependency_effects(
    encoder: &mut WireEncoder,
    effects: &[crate::InterfaceStorageEffect],
) {
    write_count(encoder, effects.len());

    for effect in effects {
        encode_dependency_effect(encoder, effect);
    }
}

fn encode_dependency_effect(encoder: &mut WireEncoder, effect: &crate::InterfaceStorageEffect) {
    match effect {
        DependencyStorageEffect::Invocation(invocation) => {
            encoder.write_u32(11);
            encoder.write_u32(invocation.callable.raw());
            encoder.write_u32(invocation.requirement.0.raw());
            encoder.write_u32(invocation.requirement.1.raw());
            write_count(encoder, invocation.inputs.len());

            for (root, routes) in invocation.inputs.iter() {
                encode_value(encoder, root);
                encode_dependency_effects(encoder, routes);
            }
        }
        DependencyStorageEffect::OrderedRetirement { retirement, discharged } => {
            encoder.write_u32(10);
            encode_dependency_effect(encoder, retirement);
            write_count(encoder, discharged.len());

            for duty in discharged.iter() {
                encode_dependency_effect(encoder, duty);
            }
        }
        DependencyStorageEffect::UnboundedMutation { kind, access_type, ambient } => {
            encoder.write_u32(7);
            encode_mutation(encoder, *kind);
            write_optional_u32(encoder, access_type.map(|ty| ty.raw()));
            encoder.write_u32(u32::from(*ambient));
        }
        DependencyStorageEffect::Unknown => encoder.write_u32(0),
        DependencyStorageEffect::Ambient => encoder.write_u32(6),
        DependencyStorageEffect::Escape => encoder.write_u32(5),
        DependencyStorageEffect::Atomic => encoder.write_u32(4),
        DependencyStorageEffect::Direct { addressed, subject, kind, access_type } => {
            encoder.write_u32(if *addressed { 1 } else { 8 });
            encode_value(encoder, subject);
            encode_mutation(encoder, *kind);
            write_optional_u32(encoder, access_type.map(|ty| ty.raw()));
        }
        DependencyStorageEffect::Indirect { addressed, reads, reference, projections, kind, access_type } => {
            encoder.write_u32(if *addressed { 2 } else { 9 });
            encode_value(encoder, reference);
            write_count(encoder, reads.len());

            for index in reads.iter() {
                encoder.write_u32(*index);
            }

            encode_values(encoder, projections);
            encode_mutation(encoder, *kind);
            write_optional_u32(encoder, access_type.map(|ty| ty.raw()));
        }
    }
}

pub(super) fn encode_contracts(semantics: &InterfaceSemantics) -> EncodedSemanticSection {
    let mut encoder = WireEncoder::new();

    encode_record_table(
        &mut encoder,
        &semantics.dependency_contracts,
        |encoder, contract| {
            encode_values(encoder, &contract.synchronous_cleanup);

            encoder.write_u32(u32::from(contract.normal_completion));
            encode_values(encoder, &contract.requirements);

            encode_failure_outcomes(encoder, contract.failure_outcomes.as_deref());

            super::super::captured::encode_values(encoder, &contract.captured_values);

            encode_dependency_effects(encoder, &contract.effects);
        },
    );

    encode_record_table(
        &mut encoder,
        &semantics.constraints,
        |encoder, constraint| {
            write_symbol_reference(encoder, &constraint.owner);
            encoder.write_u32(constraint.ordinal.raw());

            match constraint.kind {
                InterfaceConstraintKind::Predicate(predicate) => {
                    encoder.write_u32(1);
                    encode_predicate_summary(encoder, predicate);
                }
                InterfaceConstraintKind::TraitSatisfaction {
                    subject,
                    application,
                } => {
                    encoder.write_u32(2);
                    encoder.write_u32(subject.raw());
                    encoder.write_u32(application.raw());
                }
                InterfaceConstraintKind::TypeEquality { left, right } => {
                    encoder.write_u32(3);
                    encoder.write_u32(left.raw());
                    encoder.write_u32(right.raw());
                }
            }
        },
    );

    encode_record_table(
        &mut encoder,
        &semantics.callable_contracts,
        |encoder, contract| {
            write_symbol_reference(encoder, &contract.owner);
            encode_callable_clauses(encoder, &contract.invocation_preconditions);
            encode_callable_clauses(encoder, &contract.static_constraints);
            encode_callable_clauses(encoder, &contract.normal_completion_postconditions);
            super::execution::encode_execution_contract(encoder, &contract.execution_contract);
            encode_callable_behavior(encoder, &contract.invocation_behavior);

            match &contract.deferred_execution_behavior {
                Some(behavior) => {
                    encoder.write_u32(1);
                    encode_callable_behavior(encoder, behavior);
                }
                None => encoder.write_u32(0),
            }
        },
    );

    section(
        InterfaceSectionTag::Contracts,
        semantics.dependency_contracts.len()
            + semantics.constraints.len()
            + semantics.callable_contracts.len(),
        encoder,
    )
}

fn encode_failure_outcomes(encoder: &mut WireEncoder, outcomes: Option<&[crate::InterfaceFailureOutcome]>) {
    encoder.write_u32(u32::from(outcomes.is_some()));

    if let Some(outcomes) = outcomes {
        write_count(encoder, outcomes.len());

        for row in outcomes {
            encoder.write_u32(row.kind.map_or(0, |kind| kind as u32));
            write_optional_u32(encoder, row.guard.map(|term| term.raw()));
            encode_optional_values(encoder, row.report.as_deref());

            encode_optional_effects(encoder, row.effects.as_deref());
            encode_optional_effects(encoder, row.cell_changes.as_deref());
            encode_dependency_storage(encoder, &row.references, &row.stored_values);
            super::super::captured::encode_bindings(encoder, &row.writes);
        }
    }
}

pub(in crate::semantic::codec) fn encode_optional_effects(encoder: &mut WireEncoder, effects: Option<&[crate::InterfaceStorageEffect]>) {
    encoder.write_u32(u32::from(effects.is_some()));

    if let Some(effects) = effects {
        encode_dependency_effects(encoder, effects);
    }
}

fn encode_callable_clauses(encoder: &mut WireEncoder, clauses: &[InterfaceCallableContractClause]) {
    write_count(encoder, clauses.len());

    for clause in clauses {
        encoder.write_u32(clause.ordinal.raw());

        match clause.value {
            InterfaceCallableContractClauseValue::Predicate(predicate) => {
                encoder.write_u32(1);
                encode_predicate_summary(encoder, predicate);
            }
            InterfaceCallableContractClauseValue::TraitSatisfaction {
                subject,
                application,
            } => {
                encoder.write_u32(2);
                encoder.write_u32(subject.raw());
                encoder.write_u32(application.raw());
            }
        }
    }
}

pub(super) fn encode_callable_behavior(
    encoder: &mut WireEncoder,
    behavior: &InterfaceCallablePhaseBehavior,
) {
    for predicates in [
        &behavior.predicate_requirements,
        &behavior.predicate_guarantees,
    ] {
        write_count(encoder, predicates.len());

        for predicate in &**predicates {
            encode_predicate_summary(encoder, *predicate);
        }
    }

    for requirements in [
        &behavior.effects,
        &behavior.capabilities,
        &behavior.execution_requirements,
    ] {
        write_symbol_references(encoder, requirements);
    }

    write_count(encoder, behavior.trusted_capabilities.len());

    for requirement in &*behavior.trusted_capabilities {
        encoder.write_u32(requirement.ordinal.raw());
        write_symbol_reference(encoder, &requirement.capability);
    }

    write_count(encoder, behavior.lifecycle_obligations.len());

    for obligation in &*behavior.lifecycle_obligations {
        encoder.write_u32(obligation.to_wire());
    }

    encoder.write_u32(behavior.dependency_contract.raw());
    encoder.write_u32(behavior.current_run_cancellation.to_wire());
    encoder.write_u32(u32::from(behavior.may_unwind));

    write_count(encoder, behavior.receiver_cleanup.len());

    for ty in &*behavior.receiver_cleanup {
        encoder.write_u32(ty.raw());
    }

    write_count(encoder, behavior.execution_properties.len());

    for property in &*behavior.execution_properties {
        encoder.write_u32(property.to_wire());
    }

    super::execution::encode_execution_domains(
        encoder,
        &behavior.execution_domains,
        |encoder, predicate| encode_predicate_summary(encoder, *predicate),
    );
}

pub(in crate::semantic::codec) fn encode_dependency_storage(
    encoder: &mut WireEncoder,
    references: &[bray_symbols::DependencyBorrowRelation<DependencySubject<crate::InterfaceIds>, DependencyProjection<crate::InterfaceIds>>],
    stored_values: &[bray_symbols::DependencyStoredValue<DependencySubject<crate::InterfaceIds>>],
) {
    write_count(encoder, references.len());

    for relation in references {
        let mut attributes = relation.kind().to_wire() << REFERENCE_KIND_SHIFT;

        if relation.is_exact() {
            attributes |= REFERENCE_EXACT;
        }

        if relation.provenance()
            == bray_symbols::DependencyReferenceProvenance::InputRegions
        {
            attributes |= REFERENCE_INPUT_REGIONS;
        }

        if relation.source_subject().is_none() {
            attributes |= REFERENCE_INPUT_ABSENT;
        }

        if relation.allocation().is_some() { attributes |= REFERENCE_ALLOCATION; }
        if relation.is_empty_reference() { attributes |= REFERENCE_EMPTY; }
        if relation.is_no_payload() { attributes |= REFERENCE_NO_PAYLOAD; }
        if relation.is_backing_region() { attributes |= REFERENCE_BACKING_REGION; }

        encoder.write_u32(attributes);

        if let Some(entry) = relation.source_subject() {
            encode_value(encoder, entry);
        }

        encode_value(encoder, relation.exit());

        if relation.source_subject().is_some() {
            encoder.write_u32(relation.dereferences());
            encode_values(encoder, relation.target_projections());
        }
    }

    write_count(encoder, stored_values.len());

    for value in stored_values {
        encode_value(encoder, value.destination().subject());

        encoder.write_u32(value.destination().dereferences());
        encoder.write_u32(u32::from(value.is_complete()));

        write_count(encoder, value.sources().len());

        for source in value.sources() {
            encode_value(encoder, source.subject());

            encoder.write_u32(source.dereferences());
        }
    }
}

fn encode_mutation(
    encoder: &mut WireEncoder,
    kind: bray_symbols::DependencyMutationKind<crate::InterfaceTypeId>,
) {

    encoder.write_u32(match kind {
        DependencyMutationKind::Write => 1,
        DependencyMutationKind::Consume => 2,
        DependencyMutationKind::Retire => 3,
        DependencyMutationKind::Atomic => 4,
        DependencyMutationKind::Replace(_) => 5,
        DependencyMutationKind::Clear => 6,
        DependencyMutationKind::Escape => 7,
        DependencyMutationKind::Cleanup(_) => 8,
        DependencyMutationKind::Dispose(_) => 9,
        DependencyMutationKind::Discharge(_) => 10,
        DependencyMutationKind::DisposeCaptured { include_inline: false, .. } => 11,
        DependencyMutationKind::DisposeCaptured { include_inline: true, .. } => 12,
    });

    if let Some(ty) = kind.cleanup_type().or(match &kind {
        DependencyMutationKind::Replace(ty) | DependencyMutationKind::Discharge(ty) => Some(ty),
        _ => None,
    }) {
        encoder.write_u32(ty.raw());
    }
}

pub(super) fn encode_predicate_summary(
    encoder: &mut WireEncoder,
    predicate: crate::InterfacePredicateSummary,
) {
    encoder.write_u32(predicate.dependency_contract.raw());
    write_optional_u32(encoder, predicate.condition.map(|term| term.raw()));

    encoder.write_u32(super::super::common::encode_predicate_domain(
        predicate.domain,
    ));
}
