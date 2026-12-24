mod owner;

// rust-style: allow(separate-test-module, reason = "the tests cover retiring source claims through the exports, fixtures and state together")
#[cfg(test)]
mod retirement_tests;
#[cfg(test)]
mod testing;

#[cfg(test)]
pub(super) use super::export::bray_runtime_execution_shutdown as shutdown;
#[cfg(any(test, feature = "test-output"))]
pub(super) use owner::native_configuration;
#[cfg(test)]
pub(crate) use owner::retain_current_runtime;
pub(crate) use owner::{RetainedRuntime, retain_runtime, with_cleanup_runtime};
#[cfg(test)]
pub(crate) use testing::initialize;
#[cfg(test)]
pub(crate) use testing::test_runtime_isolation;
