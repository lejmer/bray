#[macro_use]
mod macros;
mod activation;
pub(crate) mod bridge;
mod callback;
#[cfg(test)]
mod entry;
#[cfg(test)]
pub(crate) use entry::bray_runtime_foreign_callback_execution;

// rust-style: allow(separate-test-module, reason = "the tests cover event signalling through the exports and the task resources together")
#[cfg(test)]
mod event_tests;
mod export;

// rust-style: allow(separate-test-module, reason = "the file holds shared fixtures for the tests of several native modules")
#[cfg(test)]
mod fixtures;
mod host;
pub(crate) use host::{NativeCleanupFailure, record_cleanup_failure};
#[doc(hidden)]
pub mod implementation;
mod outgoing;
mod scope;
mod state;
#[cfg(test)]
pub(crate) use state::test_runtime_isolation;
mod static_cleanup;
mod task;

// rust-style: allow(separate-test-module, reason = "the tests cover worker ownership through the exports, fixtures and state together")
#[cfg(test)]
mod workers_tests;

pub(crate) use state::{RetainedRuntime, retain_current_runtime, retain_runtime, with_cleanup_runtime};
pub(crate) use static_cleanup::with_static_cleanup_context;
