mod entries;
mod inputs;

pub(in crate::compilation::binder::symbol) use entries::checked_bound_predicates;
pub(in crate::compilation) use entries::{ContractClauseEntries, ContractClauseEntry};
pub(in crate::compilation) use inputs::{bind_clause_unit, clause_header};
