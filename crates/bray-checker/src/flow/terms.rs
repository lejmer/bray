//! The terms that the proof rules know the values of a body by.

mod analysis;
mod borrowing;
mod changes;
mod construction;
mod ends;
mod exposed;
mod indices;
mod named;
mod names;
mod needed;
mod operands;
mod reach;
mod reached;
mod renaming;
mod solved;
mod solving;
mod storage;
mod supports;
mod written;

pub(super) use analysis::calculates_exactly;
pub use analysis::{PredicateCondition, TermAnalysis, TermState};
pub(super) use changes::WrittenPlace;
pub(super) use construction::{RANGE_BOUNDS, created_from, created_parts};
pub(super) use indices::indices_by_location;
pub(super) use named::{NamePoint, NamedValue, value_name};
pub use names::BodyValueName;
pub(super) use names::{absent, constant_term, value_id};
pub(super) use reach::{calls_constant, changes, evaluates_default, is_constant_callable, stops_the_body};
pub use solved::BodyTerms;
pub(super) use solved::{ArgumentTerm, Holder, MetEdge, TermsAt};
