//! Measures how long the Bray language server takes to answer an editor.
//!
//! The benchmark serves the standard library workspace and replays keystrokes in documents that only the server's
//! memory holds, so it never changes a file.

mod benchmark;
mod client;
mod command;
mod report;

pub(crate) use command::run;
