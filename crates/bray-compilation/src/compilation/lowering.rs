mod borrows;
mod bounds;
mod clauses;
mod conditions;
mod constants;
mod elaboration;
mod kept_fields;
mod promises;
mod query;
mod reports;
mod requirements;
mod visible;

pub(in crate::compilation) use visible::VisibleBody;

#[cfg(test)]
mod tests;
