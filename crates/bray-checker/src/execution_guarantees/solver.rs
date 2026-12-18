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
#[cfg(test)]
pub(crate) use types::ScalarType;
pub(in crate::execution_guarantees) use types::literal_integer;
pub(crate) use types::{Dependence, Reach, ValueTypes, is_arithmetic, only_type_argument};
