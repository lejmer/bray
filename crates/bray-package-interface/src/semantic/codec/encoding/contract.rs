use super::bundle::section;
use super::model::EncodedSemanticSection;
use crate::semantic::codec::common::{
    write_count, write_optional_u32, write_symbol_reference, write_symbol_references,
};
use crate::semantic::codec::record::encode_record_table;
use crate::semantic::codec::traversal::{encode_optional_values, encode_values};
use crate::semantic::model::{
    InterfaceCallableContractClause, InterfaceCallableContractClauseValue,
    InterfaceCallablePhaseBehavior, InterfaceConstraintKind,
};
use crate::tag::WireTag;
use crate::wire::WireEncoder;
use crate::{InterfaceSectionTag, InterfaceSemantics};

pub(super) fn encode_contracts(semantics: &InterfaceSemantics) -> EncodedSemanticSection {
    let mut encoder = WireEncoder::new();

    encode_record_table(
        &mut encoder,
        &semantics.dependency_contracts,
        |encoder, contract| {
            encode_values(encoder, &contract.synchronous_cleanup);

            encoder.write_u32(u32::from(contract.normal_completion));
            encode_values(encoder, &contract.requirements);
            encode_optional_values(encoder, contract.failure_outcomes.as_deref());
            encode_values(encoder, &contract.captured_values);
            encode_values(encoder, &contract.effects);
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

    super::super::traversal::encode_values(encoder, &behavior.lifecycle_obligations);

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
