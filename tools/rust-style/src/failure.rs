//! Detects failure handling that loses the cause of a failure.

mod category;
mod discard;

pub(crate) use category::{Policy, check as check_categories};
pub(crate) use discard::check as check_discards;
