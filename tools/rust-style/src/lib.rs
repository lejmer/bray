//! Reusable structural, whitespace and comment prose conventions for Rust source trees.

#![forbid(unsafe_code)]
#![expect(clippy::print_stderr, reason = "the style command reports to the terminal of the contributor")]

mod blank_line;
mod comment;
mod diagnostic;
mod exemption;
mod failure;
mod global_state;
mod module_files;
mod names;
mod policy;
mod source;
mod structure;
mod unsafe_code;
mod workspace;

pub use policy::{Policy, ReservedWord};
pub use workspace::{check_workspace, fix_workspace};
