mod application;
mod candidate;
mod condition;
mod context;
mod evaluation;
mod failed_uses;
mod generic_needs;
mod growth;
mod header;
mod instantiation;
mod predicate;
mod query;

// rust-style: allow(separate-test-module, reason = "the tests compile whole programs through constraint selection, caching and growth together")
#[cfg(test)]
mod tests;

pub(super) use candidate::ConstraintEvidence;
pub(super) use condition::KnownConditions;
pub(super) use context::{generic_constraint_scope, lexical_type_equalities};
pub(super) use failed_uses::selected_callables;
pub(super) use generic_needs::WrittenNeeds;
pub(super) use header::{
    enclosing_header_constraints, enclosing_header_type_constraints, implementation_header_constraints,
};
