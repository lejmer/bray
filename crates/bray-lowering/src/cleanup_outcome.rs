mod calls;
mod finalization;
mod model;
mod reports;
mod state;

// rust-style: allow(separate-test-module, reason = "the tests cover cleanup outcomes through their calls, state and finalization together")
#[cfg(test)]
mod tests;

pub(crate) use model::{CleanupFailure, CleanupOutcome};
