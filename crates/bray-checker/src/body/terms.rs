//! The terms that the proof rules know the values of a body by.

mod analysis;
mod reach;
mod renaming;
mod solved;

pub use analysis::{BodyValueName, PredicateCondition, TermAnalysis, TermState};
pub(super) use analysis::{constant_term, value_id};
pub use solved::BodyTerms;
