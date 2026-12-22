mod clauses;
mod contracts;
mod inputs;

#[cfg(test)]
mod tests;

pub(super) use inputs::DomainPostcondition;
pub(in crate::compilation) use inputs::selected_predicates;
