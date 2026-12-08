use std::path::PathBuf;
use std::process::ExitCode;

use super::super::smoke::smoke_test;
use super::build::{build, readiness_directory};
use super::error::CommandError;
use super::package::Package;
use crate::bundle::{NativeBuildOptions, NativeBuildOptionsBuilder};
use bray_driver::DriverInspectionArtifact;
use bray_target::NativeTarget;
use xtask::workspace;

pub(super) const USAGE: &str = "usage: cargo xtask runtime-artifact \
    <build --output <directory> [--target <triple>] [--profile <profile>] [--inspect <artifact>]...     [--rust-host <directory>] | \
    smoke-test [--output <directory> [--profile <profile>] [--inspect <artifact>]...]>";

pub(crate) fn run(mut arguments: impl Iterator<Item = String>) -> ExitCode {
    let result = match arguments.next().as_deref() {
        Some("build") => build_command(arguments).map(Some),
        Some("smoke-test") => smoke_test_command(arguments).map(|()| None),
        _ => Err(CommandError::Usage),
    };

    match result {
        Ok(Some(package)) => {
            println!("{}", package.metadata.display());

            for component in &package.components {
                println!("{}", component.archive.display());
            }

            ExitCode::SUCCESS
        }
        Ok(None) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");

            ExitCode::FAILURE
        }
    }
}

fn build_command(arguments: impl Iterator<Item = String>) -> Result<Package, CommandError> {
    let options = BuildOptions::parse(arguments)?;

    let target = options
        .native
        .target()
        .or_else(NativeTarget::current)
        .ok_or(CommandError::HostTarget)?;

    let output = options.native.target_output(target);
    let package = build(target, &output, &options.profile, &options.inspections)?;

    if let Some(directory) = &options.rust_host {
        let root = workspace::root().map_err(CommandError::Workspace)?;

        xtask::progress::run("Publishing the Rust host bootstrap", || {
            super::super::bootstrap::publish_rust_host(&root, target, &output, directory)
                .map_err(CommandError::Bootstrap)
        })?;
    }

    Ok(package)
}

fn smoke_test_command(arguments: impl Iterator<Item = String>) -> Result<(), CommandError> {
    let mut arguments = arguments.peekable();

    let options = if arguments.peek().is_some() {
        Some(BuildOptions::parse(arguments)?)
    } else {
        None
    };

    if options.as_ref().is_some_and(|options| options.rust_host.is_some()) {
        return Err(CommandError::UnexpectedArgument("--rust-host".to_owned()));
    }

    let target = NativeTarget::current().ok_or(CommandError::HostTarget)?;

    if options
        .as_ref()
        .and_then(|options| options.native.target())
        .is_some_and(|requested| requested != target)
    {
        return Err(CommandError::HostTarget);
    }

    let root = workspace::root().map_err(CommandError::Workspace)?;

    let output = options.as_ref().map_or_else(
        || readiness_directory(&root, target),
        |options| options.native.target_output(target),
    );

    let profile = options.as_ref().map_or("release", |options| options.profile.as_str());

    let inspections = options.as_ref().map_or(&[][..], |options| options.inspections.as_slice());

    // Persistent smoke inputs use the same freshness checks and rebuild path as
    // ordinary artifact construction. Executables remain isolated per smoke run.
    let package = build(target, &output, profile, inspections)?;

    run_smoke(package, target)
}

fn run_smoke(mut package: Package, target: NativeTarget) -> Result<(), CommandError> {
    let directory =
        xtask::workspace::test_directory("bray-runtime-artifact-smoke-").map_err(CommandError::TemporaryDirectory)?;

    // Checks the standard library bundle that the runtime build above published or reused.
    xtask::progress::run("Checking the standard library bundle", || {
        let bundle = super::super::smoke::standard_library(target)?;

        crate::standard_library::verify_bundle_completeness(bundle.path()).map_err(CommandError::StandardLibraryBundle)
    })?;

    xtask::progress::run("Preparing runtime smoke dependencies", || {
        super::super::smoke::add_package_dependencies(&mut package, target, directory.path())
    })?;

    let result = xtask::progress::run("Running runtime artifact smoke tests", || {
        smoke_test(&package, target, directory.path())
    });

    crate::native_toolchain::retain_failed_artifacts(directory, result)
}

struct BuildOptions {
    native: NativeBuildOptions,
    profile: String,
    inspections: Vec<DriverInspectionArtifact>,
    /// Receives the bootstrap prepared for linking into a Rust host, such as the runtime tests.
    rust_host: Option<PathBuf>,
}

impl BuildOptions {
    fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Self, CommandError> {
        let mut native = NativeBuildOptionsBuilder::default();
        let mut profile = "release".to_owned();
        let mut inspections = Vec::new();
        let mut rust_host = None;

        while let Some(argument) = arguments.next() {
            if native
                .parse_option(&argument, &mut arguments)
                .map_err(CommandError::BuildOptions)?
            {
                continue;
            }

            match argument.as_str() {
                "--profile" => {
                    profile = required_value(&mut arguments, "--profile")?;
                }
                "--inspect" => {
                    let artifact = required_value(&mut arguments, "--inspect")?;

                    inspections.push(inspection_artifact(&artifact)?);
                }
                "--rust-host" => {
                    rust_host = Some(PathBuf::from(required_value(&mut arguments, "--rust-host")?));
                }
                _ => return Err(CommandError::UnexpectedArgument(argument)),
            }
        }

        let native = native.finish().map_err(CommandError::BuildOptions)?;

        if profile.is_empty() {
            return Err(CommandError::Usage);
        }

        Ok(Self { native, profile, inspections, rust_host })
    }
}

/// Accepts the inspection artifact names that `brayc build --inspect` accepts.
fn inspection_artifact(name: &str) -> Result<DriverInspectionArtifact, CommandError> {
    match name {
        "assembly" => Ok(DriverInspectionArtifact::Assembly),
        "backend-ir" => Ok(DriverInspectionArtifact::BackendIr),
        "unoptimized-backend-ir" => Ok(DriverInspectionArtifact::UnoptimizedBackendIr),
        "backend-bitcode" => Ok(DriverInspectionArtifact::BackendBitcode),
        "relocatable-object" => Ok(DriverInspectionArtifact::RelocatableObject),
        _ => Err(CommandError::UnknownInspection(name.to_owned())),
    }
}

fn required_value(arguments: &mut impl Iterator<Item = String>, option: &'static str) -> Result<String, CommandError> {
    arguments.next().ok_or(CommandError::MissingValue(option))
}

#[cfg(test)]
mod tests {
    use bray_driver::DriverInspectionArtifact;

    use super::{BuildOptions, CommandError};

    #[test]
    fn build_options_require_output_and_accept_an_implicit_host_target() {
        let missing = BuildOptions::parse(std::iter::empty());

        assert!(matches!(
            missing,
            Err(CommandError::BuildOptions(
                crate::bundle::NativeBuildOptionsError::MissingOutput
            ))
        ));

        let options = BuildOptions::parse(
            [
                "--output".to_owned(),
                "runtime".to_owned(),
                "--profile".to_owned(),
                "ci".to_owned(),
            ]
            .into_iter(),
        )
        .unwrap_or_else(|error| panic!("host runtime build options must parse: {error}"));

        assert_eq!(options.native.target(), None);
        assert_eq!(options.native.output(), std::path::Path::new("runtime"));
        assert_eq!(options.profile, "ci");
        assert!(options.inspections.is_empty());
    }

    #[test]
    fn build_options_accept_repeated_inspections_and_reject_unknown_artifacts() {
        let arguments = |inspection: &str| {
            [
                "--output",
                "runtime",
                "--inspect",
                "unoptimized-backend-ir",
                "--inspect",
                inspection,
            ]
            .map(str::to_owned)
            .into_iter()
        };

        let options = BuildOptions::parse(arguments("backend-ir"))
            .unwrap_or_else(|error| panic!("inspected runtime build options must parse: {error}"));

        assert_eq!(
            options.inspections,
            [
                DriverInspectionArtifact::UnoptimizedBackendIr,
                DriverInspectionArtifact::BackendIr,
            ]
        );

        assert!(matches!(
            BuildOptions::parse(arguments("llvm-ir")),
            Err(CommandError::UnknownInspection(artifact)) if artifact == "llvm-ir"
        ));
    }
}
