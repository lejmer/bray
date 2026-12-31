//! Provisioning for the pinned LLVM development toolchain used by Bray.

#![forbid(unsafe_code)]
#![expect(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "the command reports to the terminal of the contributor"
)]

mod command;
mod instrumentation;
mod process;
mod retry;
#[cfg(test)]
mod test_support;
mod workspace;

pub use command::{pinned_version, provision, run, tool_path};
pub use workspace::root as workspace_root;
