use std::process::ExitCode;

const USAGE: &str = "usage: cargo xtask <compiler-known | composition | message-catalogs | package-interface | performance | readiness | runtime-artifact | standard-library> ...";

/// Runs the compiler task selected by process arguments.
pub fn run() -> ExitCode {
    let mut arguments = std::env::args().skip(1);

    match arguments.next().as_deref() {
        Some("composition") => crate::composition::run(arguments),
        Some("compiler-known") => crate::compiler_known::run(arguments),
        Some("message-catalogs") => crate::message_catalogs::run(arguments),
        Some("package-interface") => crate::package_interface::run(arguments),
        Some("performance") => crate::performance::run(arguments),
        Some("readiness") => crate::readiness::run(arguments),
        Some("runtime-artifact") => crate::runtime_artifact::run(arguments),
        Some("standard-library") => crate::standard_library::run(arguments),
        _ => {
            eprintln!("{USAGE}");

            ExitCode::FAILURE
        }
    }
}
