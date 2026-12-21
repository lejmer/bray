//! Sets up editors to use the Bray language server. Each editor has its own command, such as
//! `cargo xtask editor vscode`. VS Code is the only editor so far, and its extension lives in `editors/vscode`.
//!
//! npm runs only for the extension and only through these tasks, so `cargo test` never needs Node.

pub(crate) mod grammar;
mod vscode;

pub(crate) use vscode::run;
