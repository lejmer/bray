#[macro_use]
mod macros;
mod callable_type;
mod clause;
mod clause_inputs;
mod default;
mod dependency;
mod lookup;
mod predicate;
mod shared;

pub(in crate::compilation) use callable_type::{
    callable_clause_conditions, callable_clause_header, callable_postcondition_sources, callable_requirement_source,
    checked_callable_type_contracts, clauses_in_force,
};
pub(in crate::compilation) use clause::ContractClauseEntries;
pub(super) use clause::checked_bound_predicates;
pub(in crate::compilation) use clause_inputs::{bind_clause_unit, clause_header};
pub(in crate::compilation) use dependency::extend_dependency_contract_with_statics;
pub(in crate::compilation) use dependency::static_dependency_root;
pub(super) use lookup::runtime_default_provider;
pub(super) use shared::{CheckedSourcePredicateSequence, checked_source_predicate_sequence};

pub(in crate::compilation) use default::default_dependency_contract;
pub(in crate::compilation) use shared::checked_source_expression;
