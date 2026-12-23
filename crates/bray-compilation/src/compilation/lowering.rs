mod borrow_types;
mod borrows;
mod bounds;
mod callable_stores;
mod callees;
mod clauses;
mod cleanup;
mod conditions;
mod constants;
mod declared_inputs;
mod defaults;
mod elaboration;
mod end_calls;
mod ended;
mod guarded;
mod implementations;
mod index_checks;
mod kept_fields;
mod limited;
mod packed_borrows;
mod promises;
mod proofs;
mod query;
mod raw_moves;
mod receiver;
mod recursion;
mod refinements;
mod reports;
mod requirements;
mod terminal;
mod trait_requirements;
mod trusted_types;
mod visible;

pub(in crate::compilation) use requirements::selected_invocations;
pub(in crate::compilation) use visible::VisibleBody;

#[cfg(test)]
mod tests;
