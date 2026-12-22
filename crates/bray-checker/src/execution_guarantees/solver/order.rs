//! Comparisons and integer arithmetic.

mod differences;
mod levels;
mod limits;
mod terms;

pub(super) use levels::OperationRanges;
pub(super) use limits::{Comparison, Limits};
pub(super) use terms::{Term, Terms};
