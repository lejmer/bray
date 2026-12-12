//! Decides conditions with the proof rules from the language specification.

mod facts;
mod graph;
mod interned;
mod order;
mod range;
mod types;

#[cfg(test)]
mod tests;

pub(crate) use facts::{FactGroups, Facts};
pub(crate) use range::Range;
pub(crate) use types::{ScalarType, ValueTypes, any_element};
