mod coherence;
mod result;
mod state;
mod subject;

pub(in crate::typing::pattern) use result::effective_pattern_kind;
pub(in crate::typing::pattern) use state::{PatternChecker, available_dependency};
pub(crate) use state::{check_patterns, check_source_patterns};
