mod borrows;
mod bounds;
mod capabilities;
mod clauses;
mod conditions;
mod constants;
mod declared_inputs;
mod elaboration;
mod end_calls;
mod ended;
mod kept_fields;
mod promises;
mod query;
mod receiver;
mod recursion;
mod reports;
mod requirements;
mod trusted_types;
mod visible;

pub(in crate::compilation) use visible::VisibleBody;

#[cfg(test)]
mod tests;
