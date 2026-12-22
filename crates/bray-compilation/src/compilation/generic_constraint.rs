mod candidate;
mod context;
mod evaluation;
mod failed_constants;
mod growth;
mod instantiation;
mod predicate;
mod query;

// rust-style: allow(separate-test-module, reason = "the tests compile whole programs through constraint selection, caching and growth together")
#[cfg(test)]
mod tests;

pub(super) use candidate::ConstraintEvidence;
pub(super) use context::{generic_constraint_scope, lexical_type_equalities};
pub(super) use failed_constants::selected_callables;
