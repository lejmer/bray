//! Detects production code that discards the cause of a failure.

mod replacement;
mod site;
mod source;

pub(crate) use site::check;
pub(super) use site::erases_failure;
