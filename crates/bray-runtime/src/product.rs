// rust-style: allow(separate-test-module, reason = "the tests cover incident retirement through the host control and the execution together")
#[cfg(test)]
mod cleanup;
mod execution;
#[cfg(test)]
mod host;

pub(crate) use execution::acquire as acquire_execution;
