#![forbid(unsafe_code)]
#![expect(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "repository tasks report to the terminal of the contributor"
)]

//! Repository tasks that do not link the Bray compiler, and helpers shared with `xtask-compiler`.

mod bray_style;
mod build_systems;
mod c_format;
pub mod command;
mod editor;
mod formatter_reference;
mod install;
pub mod json;
mod language_server;
mod manifests;
pub mod progress;
mod pull_request;
pub mod source_format;
mod style;
mod testing;
pub mod validation_process;
pub mod workspace;

pub use command::run;
