//! The terms that the proof rules know the values of a body by.

mod analysis;
mod borrowing;
mod construction;
mod exposed;
mod names;
mod reach;
mod renaming;
mod solved;
mod solving;

pub use analysis::{PredicateCondition, TermAnalysis, TermState};
pub use names::BodyValueName;
pub(super) use names::{constant_term, value_id};
pub(super) use reach::{changes, evaluates_default, stops_the_body};
pub use solved::BodyTerms;
pub(super) use solved::{ArgumentTerm, TermsAt};
