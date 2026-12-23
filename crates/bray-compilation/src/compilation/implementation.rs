mod coherence;
mod conformance;
mod dispatch;
mod family;
mod fulfillment;
mod imported;
mod index;
mod iterable;
mod matching;
mod participation;
mod query;
mod requirements;
mod selection;
mod tuple;
mod type_form;

pub(in crate::compilation) use conformance::{FulfilledMember, inherited_contract_clauses};
pub(in crate::compilation) use dispatch::witness_callable;
pub(super) use fulfillment::{
    TypeValuedMemberResolution, callable_instance, fulfilled_callable, fulfilled_type,
    implementation_callable_instance, implementation_constant_instance, implementation_fulfillments,
    implementation_instance_requirement, implementation_requirement, instantiate_fulfillment,
    instantiate_implementation_member, is_nullable_template, matching_implementation_witness,
    own_implementation_instance, presents_optional_trait_result, selected_callable, selected_predicate,
    selected_type_fulfillment, selected_type_valued_member,
};
pub(super) use imported::NeededTrait;
pub(super) use index::ImplementationHeader;
pub(in crate::compilation) use index::ImplementationHeaderIndex;
pub(super) use requirements::ConstraintRequirement;
