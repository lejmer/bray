// rust-style: allow(separate-test-module, reason = "the tests cover cancellation through activation, state, fixtures and the report provider together")
#[cfg(test)]
mod cancellation_tests;
mod context;

// rust-style: allow(separate-test-module, reason = "the tests cover transferred outcomes and run result layouts together")
#[cfg(test)]
mod result;

pub use context::{
    bray_runtime_execution_context_admission, bray_runtime_execution_context_release, bray_runtime_execution_invocation,
};
