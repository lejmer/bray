mod clauses;
mod contracts;
mod inputs;

#[cfg(test)]
mod tests;

pub(super) use inputs::{DomainPostcondition, selected_predicates};
