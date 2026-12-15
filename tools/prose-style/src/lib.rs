//! Character rules for prose in Markdown documents, Rust comments, pull request descriptions and user-facing messages.

#![forbid(unsafe_code)]

mod prose;

pub use prose::{
    MarkdownProse, ProseFinding, ProseViolation, check_markdown_lines, check_markdown_prose, markdown_prose,
};
