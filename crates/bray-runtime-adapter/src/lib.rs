//! Native entries of the test host, whose code is not written in Bray.

#![deny(unsafe_code)]

#[cfg(feature = "test-host")]
#[macro_use]
mod export;
#[cfg(feature = "test-host")]
mod test_entry;
#[cfg(feature = "test-host")]
mod test_host;
