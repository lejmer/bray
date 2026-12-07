//! Detects failure handling that loses the cause of a failure.

mod category;

pub(crate) use category::{Policy, check};
