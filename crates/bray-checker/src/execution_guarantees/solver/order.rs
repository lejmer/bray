//! Comparisons and integer arithmetic.

mod chains;
mod differences;
mod levels;
mod limits;
mod terms;

pub(super) use levels::{Learned, Limits, LimitsMark};
pub(super) use limits::Comparison;
pub(super) use terms::{Term, Terms};
