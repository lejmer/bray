//! Stable native entry adapters for semantic reference-runtime components.

#![deny(unsafe_code)]

#[cfg(any(feature = "scheduler", feature = "event", feature = "test-host"))]
#[macro_use]
mod export;
#[cfg(feature = "event")]
mod event;
#[cfg(feature = "scheduler")]
mod scheduler;
#[cfg(feature = "test-host")]
mod test_entry;
#[cfg(feature = "test-host")]
mod test_host;
