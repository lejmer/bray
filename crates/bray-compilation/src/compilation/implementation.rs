mod choice;
mod coherence;
mod conformance;
mod dispatch;
mod family;
mod fulfillment;
mod imported;
mod index;
mod iterable;
mod matching;
mod optionality;
mod participation;
mod query;
mod requirements;
mod selection;
mod tuple;
mod type_form;

pub(in crate::compilation) use conformance::{FulfilledMember, entry_checked_requirements, inherited_contract_clauses};
pub(in crate::compilation) use dispatch::witness_callable;
pub(super) use fulfillment::{
    TypeValuedMemberResolution, callable_instance, fulfilled_callable, fulfilled_type,
    implementation_callable_instance, implementation_constant_instance, implementation_fulfillments,
    implementation_instance_requirement, implementation_requirement, instantiate_fulfillment,
    instantiate_implementation_member, matching_implementation_witness, own_implementation_instance, selected_callable,
    selected_predicate, selected_type_fulfillment, selected_type_valued_member,
};
pub(super) use imported::NeededTrait;
pub(super) use index::ImplementationHeader;
pub(in crate::compilation) use index::ImplementationHeaderIndex;
pub(in crate::compilation) use optionality::presents_optional_trait_result;
pub(super) use requirements::ConstraintRequirement;
