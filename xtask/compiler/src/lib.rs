#![forbid(unsafe_code)]
#![expect(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "repository tasks report to the terminal of the contributor"
)]

//! Repository tasks that link the Bray compiler. `cargo xtask` runs them through this package's executable.

mod bundle;
mod command;
mod compiler_known;
mod composition;
mod dependency_audit;
mod diagnostic_output;
mod input_identity;
mod link_map;
mod message_catalogs;
mod native_archive;
mod native_package;
mod native_product;
mod native_symbols;
mod native_test_report;
mod native_toolchain;
mod package_interface;
mod path;
mod performance;
mod preparation_tools;
#[cfg(test)]
mod profile_fixture;
mod readiness;
mod runtime_artifact;
mod standard_library;
mod text;
mod windows_crt;

pub use command::run;
pub use native_archive::rust_native_link_argument;
pub use runtime_artifact::build_bootstrap;
