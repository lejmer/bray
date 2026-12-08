use std::path::Path;
use std::process::Command;
use std::time::Instant;

use bray_compilation::CompilationProfileReport;

use super::super::compilation::external_invocation;
use super::super::model::{CompilationKind, ToolInvocationReport};

/// The inputs of one release `bray build` of a matched performance application or library.
///
/// An application build links against the standard library and the runtime artifact. A library build produces a
/// relocatable object and uses neither.
#[derive(Clone, Copy)]
pub(super) struct BuildArguments<'input> {
    pub(super) kind: CompilationKind,
    pub(super) package: &'input str,
    pub(super) product: &'input str,
    pub(super) source: &'input Path,
    pub(super) output: &'input Path,
    pub(super) target: bray_target::NativeTarget,
    pub(super) standard_library: &'input Path,
    pub(super) runtime: &'input Path,
    pub(super) profile: Option<&'input Path>,
    pub(super) linker_map: Option<&'input Path>,
}

impl BuildArguments<'_> {
    pub(super) fn to_arguments(self) -> Vec<String> {
        let application = self.kind == CompilationKind::Application;

        let (product_kind, artifact) = if application {
            ("executable", "executable")
        } else {
            ("library", "relocatable-object")
        };

        let mut arguments = Vec::new();

        if let Some(profile) = self.profile {
            arguments.extend([
                "--profile".to_owned(),
                "summary".to_owned(),
                "--profile-output".to_owned(),
                crate::path::slash_separated(profile),
            ]);
        }

        if application {
            arguments.extend([
                "--standard-library-root".to_owned(),
                crate::path::slash_separated(self.standard_library),
            ]);
        }

        arguments.extend([
            "build".to_owned(),
            "--package".to_owned(),
            self.package.to_owned(),
            "--product".to_owned(),
            self.product.to_owned(),
            "--product-kind".to_owned(),
            product_kind.to_owned(),
            "--target".to_owned(),
            self.target.as_str().to_owned(),
            "--release".to_owned(),
            "--artifact".to_owned(),
            artifact.to_owned(),
        ]);

        if application {
            arguments.extend([
                "--runtime-artifact".to_owned(),
                crate::path::slash_separated(self.runtime),
            ]);
        }

        if let Some(linker_map) = self.linker_map {
            arguments.extend([
                "--linker-map-output".to_owned(),
                crate::path::slash_separated(linker_map),
            ]);
        }

        arguments.extend([
            "--output".to_owned(),
            crate::path::slash_separated(self.output),
            crate::path::slash_separated(self.source),
        ]);

        arguments
    }
}

pub(super) struct TimedBrayCompilerRun {
    pub(super) elapsed_nanoseconds: u64,
    pub(super) invocation: ToolInvocationReport,
}

pub(super) fn run_timed(
    compiler: &Path,
    arguments: Vec<String>,
    description: &str,
) -> Result<TimedBrayCompilerRun, String> {
    let mut command = Command::new(compiler);

    command.args(&arguments);

    let started = Instant::now();

    xtask::command::require_success(command, description)?;

    let elapsed_nanoseconds = super::super::peer::elapsed_nanoseconds(started);

    Ok(TimedBrayCompilerRun {
        elapsed_nanoseconds,
        invocation: external_invocation(
            crate::path::slash_separated(compiler),
            arguments,
            std::collections::BTreeMap::new(),
        ),
    })
}

pub(super) fn run_profiled(
    compiler: &Path,
    arguments: &[String],
    profile: &Path,
    description: &str,
) -> Result<CompilationProfileReport, String> {
    let mut command = Command::new(compiler);

    command.args(arguments);
    xtask::command::require_success(command, description)?;

    let profile_bytes =
        std::fs::read(profile).map_err(|error| format!("could not read {}: {error}", profile.display()))?;

    serde_json::from_slice(&profile_bytes).map_err(|error| format!("could not decode compiler profile: {error}"))
}
