mod diagnostics;
mod model;

pub(crate) use model::failed_outcome;
pub use model::{LinkFailure, LinkOutcome, LinkStatus, link_selection_failure_diagnostics};
