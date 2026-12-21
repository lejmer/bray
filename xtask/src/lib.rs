#![forbid(unsafe_code)]

//! Repository tasks that do not link the Bray compiler, and helpers shared with `xtask-compiler`.

pub mod command;
mod editor;
mod formatter_reference;
pub mod json;
mod manifests;
pub mod progress;
mod pull_request;
mod source_format;
mod style;
mod testing;
pub mod validation_process;
pub mod workspace;

pub use command::run;
