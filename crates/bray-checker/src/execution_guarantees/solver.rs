//! Decides conditions with the proof rules from the language specification.

mod facts;
mod graph;
mod interned;
mod order;
mod range;
mod types;

#[cfg(test)]
mod tests;

pub(crate) use facts::{Facts, FactGroups};
pub(crate) use range::Range;
pub(crate) use types::ValueTypes;
