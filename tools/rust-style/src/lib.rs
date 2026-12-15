//! Reusable structural, whitespace and prose conventions for Rust source trees, and the prose rules that Markdown
//! documents share with Rust comments.

#![forbid(unsafe_code)]

mod blank_line;
mod comment;
mod diagnostic;
mod exemption;
mod failure;
mod prose;
mod source;
mod structure;
mod workspace;

pub use prose::{ProseFinding, ProseViolation, check_markdown_prose};
pub use workspace::{check_workspace, fix_workspace};
