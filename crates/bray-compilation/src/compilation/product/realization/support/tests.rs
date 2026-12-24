mod abi;
mod callables;
mod cleanup;
mod destruction;
mod lifecycle_fixtures;
mod lifecycle_instances;
mod representation;
mod represented;
mod runtime_contracts;
mod slots;
mod targets;
mod type_fixtures;

pub(in crate::compilation) use lifecycle_fixtures::composed_lifecycle;
