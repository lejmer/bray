//! What the types of values require of them.
//!
//! Each name that terms give a value stands for one that satisfies what its type requires. Only a term that starts from
//! a name and replaces parts can stand for one that doesn't, because the body is still changing it. Every point that
//! uses such a value whole, hands it to other code or gives it a name of its own proves the requirements first.

mod breaks;
mod changed;
mod goals;
mod implied;
mod lifecycle;
mod points;
mod slices;

pub(super) use breaks::{EarlierValue, PathPoint, UnprovenGoal};
pub(super) use changed::{MayBreak, OtherChanges};
pub(super) use goals::{DecidedValues, ValueChecks};
pub(in crate::body) use implied::ImpliedFacts;
pub(super) use implied::or;
pub(super) use points::ValuePoint;
