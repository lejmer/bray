use std::collections::BTreeSet;
use std::ffi::OsString;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;

use bray_diagnostics::{Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, SeverityKind};
use bray_messages::DiagnosticRenderer;
use bray_messages::command_help as help;
use bray_standard_library::PackageSourceAuthority;
use bray_target::TargetOutputKind;
use bray_test_protocol::{TestCaptureLimits, TestCapturePolicy};
use bray_tooling::{
    CommandLineText, OutputFormat, clap_styles, exit_code_from_diagnostics, message_locales, render_styled_text,
};
use clap::error::ErrorKind as ClapErrorKind;
use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::tack::messages::select_messages;
use crate::tack::model::{
    TackCommand, TackInspection, TackInvocation, TackProfileConfiguration, TackProfileMode, TackSelection,
};

/// Error returned when parsing Bray Tack command-line arguments.
#[derive(Debug)]
pub struct TackCliError {
    kind: TackCliErrorKind,
}

#[derive(Debug)]
enum TackCliErrorKind {
    Clap(clap::Error),
    Diagnostics {
        diagnostics: DiagnosticBag,
        output_format: OutputFormat,
        renderer: DiagnosticRenderer,
    },
}

impl TackCliError {
    /// Returns the process exit code for this command-line parse error.
    pub fn exit_code(&self) -> ExitCode {
        match &self.kind {
            TackCliErrorKind::Clap(error) => match error.kind() {
                ClapErrorKind::DisplayHelp
                | ClapErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                | ClapErrorKind::DisplayVersion => ExitCode::SUCCESS,
                _ => ExitCode::FAILURE,
            },
            TackCliErrorKind::Diagnostics { diagnostics, .. } => exit_code_from_diagnostics(diagnostics),
        }
    }

    /// Returns the output format selected before this parse failure.
    pub const fn output_format(&self) -> OutputFormat {
        match &self.kind {
            TackCliErrorKind::Clap(_) => OutputFormat::Text,
            TackCliErrorKind::Diagnostics { output_format, .. } => *output_format,
        }
    }

    /// Returns the renderer selected before this parse failure, or the English renderer.
    pub(crate) const fn renderer(&self) -> DiagnosticRenderer {
        match &self.kind {
            TackCliErrorKind::Clap(_) => DiagnosticRenderer::english(),
            TackCliErrorKind::Diagnostics { renderer, .. } => *renderer,
        }
    }

    /// Converts this parse failure into structured diagnostics when available.
    pub fn into_diagnostics(self) -> DiagnosticBag {
        match self.kind {
            TackCliErrorKind::Clap(_) => DiagnosticBag::new(),
            TackCliErrorKind::Diagnostics { diagnostics, .. } => diagnostics,
        }
    }

    pub(crate) fn into_output(self) -> (DiagnosticBag, String, String) {
        match self.kind {
            TackCliErrorKind::Clap(error) => {
                let output = render_styled_text(&error.render());

                if clap_error_uses_stdout(&error) {
                    (DiagnosticBag::new(), output, String::new())
                } else {
                    (DiagnosticBag::new(), String::new(), output)
                }
            }
            TackCliErrorKind::Diagnostics { diagnostics, .. } => (diagnostics, String::new(), String::new()),
        }
    }
}

impl From<clap::Error> for TackCliError {
    fn from(error: clap::Error) -> Self {
        Self { kind: TackCliErrorKind::Clap(error) }
    }
}

impl TackInvocation {
    /// Parses process arguments into a typed Bray Tack invocation.
    pub fn try_from_arguments<I, T>(arguments: I) -> Result<Self, TackCliError>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        let cli = Cli::try_parse_from(arguments).map_err(TackCliError::from)?;

        cli.into_invocation()
    }
}

fn clap_error_uses_stdout(error: &clap::Error) -> bool {
    matches!(
        error.kind(),
        ClapErrorKind::DisplayHelp
            | ClapErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            | ClapErrorKind::DisplayVersion
    )
}

fn invalid_worker_count() -> DiagnosticBag {
    DiagnosticBag::single(
        Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::ProjectCommandSelectionInvalid,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::project_selection_problem(
            bray_diagnostics::DiagnosticProjectSelectionProblem::WorkerCountZero,
        )),
    )
}

#[derive(Debug, Parser)]
#[command(
    name = "bray",
    version = env!("CARGO_PKG_VERSION"),
    about = help::TACK_ABOUT,
    styles = clap_styles(),
    arg_required_else_help = true
)]
struct Cli {
    #[arg(
        long,
        global = true,
        value_name = "DIRECTORY",
        default_value = ".",
        help = help::WORKSPACE
    )]
    workspace: PathBuf,
    #[arg(
        long = "toolchain-root",
        global = true,
        value_name = "DIRECTORY",
        help = help::TOOLCHAIN_ROOT
    )]
    toolchain_root: Option<PathBuf>,
    #[arg(long = "standard-library-source", global = true, hide = true)]
    standard_library_source: bool,
    #[arg(long = "cpu-count", global = true, value_name = "N", help = help::CPU_COUNT)]
    cpu_count: Option<usize>,
    #[arg(
        long = "format",
        global = true,
        value_enum,
        default_value = "text",
        help = help::OUTPUT_FORMAT
    )]
    output_format: OutputFormat,
    #[arg(long = "locale", global = true, value_name = "TAG", help = help::LOCALE)]
    locales: Vec<CommandLineText>,
    #[arg(short, long, global = true, help = help::VERBOSE)]
    verbose: bool,
    #[arg(long, global = true, value_enum, value_name = "MODE", help = help::PROFILE)]
    profile: Option<CliProfileMode>,
    #[arg(
        long,
        global = true,
        value_name = "DIRECTORY",
        requires = "profile",
        required_if_eq("profile", "trace"),
        help = help::PROFILE_OUTPUT
    )]
    profile_output: Option<PathBuf>,
    #[command(subcommand)]
    command: CliCommand,
}

impl Cli {
    fn into_invocation(self) -> Result<TackInvocation, TackCliError> {
        let output_format = self.output_format;

        let failure = |diagnostics, renderer| TackCliError {
            kind: TackCliErrorKind::Diagnostics { diagnostics, output_format, renderer },
        };

        let command = self.command.into_command();

        // The language comes first, so that a problem with another option is reported in it.
        let (messages, renderer) = message_locales(&self.locales)
            .and_then(|locales| select_messages(self.toolchain_root.as_deref(), locales, command.kind()))
            .map_err(|diagnostics| failure(diagnostics, DiagnosticRenderer::english()))?;

        let worker_count = match self.cpu_count {
            Some(0) => return Err(failure(invalid_worker_count(), renderer)),
            Some(worker_count) => worker_count,
            None => std::thread::available_parallelism().map_or(1, NonZeroUsize::get),
        };

        if self.profile.is_some() && !command.invokes_compiler() {
            return Err(failure(invalid_profile_command(), renderer));
        }

        Ok(TackInvocation::new(
            self.workspace,
            self.toolchain_root,
            if self.standard_library_source {
                PackageSourceAuthority::StandardLibrary
            } else {
                PackageSourceAuthority::Ordinary
            },
            worker_count,
            output_format,
            self.verbose,
            self.profile
                .map(|mode| TackProfileConfiguration::new(mode.into(), self.profile_output)),
            command,
        )
        .with_messages(messages, renderer))
    }
}

fn invalid_profile_command() -> DiagnosticBag {
    DiagnosticBag::single(
        Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::ProjectCommandSelectionInvalid,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::project_selection_problem(
            bray_diagnostics::DiagnosticProjectSelectionProblem::ProfileRequiresCompilation,
        )),
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum CliProfileMode {
    #[value(help = help::PROFILE_SUMMARY)]
    Summary,
    #[value(help = help::PROFILE_TRACE)]
    Trace,
}

impl From<CliProfileMode> for TackProfileMode {
    fn from(mode: CliProfileMode) -> Self {
        match mode {
            CliProfileMode::Summary => Self::Summary,
            CliProfileMode::Trace => Self::Trace,
        }
    }
}

#[derive(Debug, Subcommand)]
enum CliCommand {
    #[command(about = help::STORAGE)]
    Storage(CliStorage),
    #[command(about = help::CLEAN)]
    Clean(CliClean),
    #[command(about = help::INIT)]
    Init(CliInit),
    #[command(about = help::CHECK)]
    Check(CliSelection),
    #[command(about = help::BUILD)]
    Build(CliBuild),
    #[command(about = help::RUN)]
    Run(CliExecution),
    #[command(about = help::TEST)]
    Test(CliTest),
    #[command(name = "fmt", about = help::FORMAT)]
    Format(CliFormat),
    #[command(about = help::INSPECT)]
    Inspect(CliInspect),
    #[command(about = help::PROFILE_REPORT)]
    Profile(CliProfile),
    #[command(name = "lsp", about = help::LANGUAGE_SERVER)]
    LanguageServer(CliLanguageServer),
    #[command(about = help::VENDOR)]
    Vendor(CliVendor),
}

impl CliCommand {
    fn into_command(self) -> TackCommand {
        match self {
            Self::Storage(options) => TackCommand::Storage {
                options: options.into(),
                action: crate::tack::model::TackStorageAction::Report,
            },
            Self::Clean(clean) => TackCommand::Storage {
                options: clean.options.into(),
                action: if clean.dry_run {
                    crate::tack::model::TackStorageAction::PreviewClean
                } else {
                    crate::tack::model::TackStorageAction::Clean
                },
            },
            Self::Init(init) => TackCommand::Init { directory: init.directory, package: init.package },
            Self::Check(selection) => TackCommand::Check(selection.into()),
            Self::Build(build) => {
                let configuration = build.configuration();

                TackCommand::Build {
                    selection: build.selection.into(),
                    configuration,
                    linker_map: build.linker_map,
                    inspections: build
                        .inspections
                        .into_iter()
                        .map(TargetOutputKind::from)
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect(),
                }
            }
            Self::Run(execution) => {
                let configuration = execution.configuration();

                TackCommand::Run {
                    selection: execution.selection.into(),
                    configuration,
                    arguments: execution.arguments,
                }
            }
            Self::Test(test) => {
                let configuration = build_configuration(test.release);

                let maximum_concurrency = if test.sequential {
                    1
                } else {
                    test.jobs.map_or(usize::MAX, NonZeroUsize::get)
                };

                let capture = if test.no_capture {
                    TestCapturePolicy::Inherited
                } else if test.discard_output {
                    TestCapturePolicy::Discarded
                } else {
                    TestCapturePolicy::Captured(TestCaptureLimits::new(
                        test.capture_limit,
                        test.capture_limit.saturating_mul(2),
                    ))
                };

                TackCommand::Test {
                    selection: test.selection.into(),
                    configuration,
                    no_build: test.no_build,
                    batch_request: test.batch_request,
                    native_link_inputs: test.native_link_inputs,
                    filters: test.filters,
                    maximum_concurrency,
                    timeout_milliseconds: test.timeout_ms,
                    capture,
                    show_output: test.show_output,
                }
            }
            Self::Format(format) => TackCommand::Format {
                check: format.check,
                configuration: format.configuration,
                files: format.files,
            },
            Self::Inspect(inspect) => TackCommand::Inspect {
                selection: inspect.selection.into(),
                inspection: inspect.inspection.into(),
                source_id: inspect.source_id,
                position: inspect.offset,
                source: inspect.source,
            },
            Self::Profile(profile) => profile.into_command(),
            Self::LanguageServer(server) => TackCommand::LanguageServer { target: server.target },
            Self::Vendor(vendor) => vendor.into_command(),
        }
    }
}

#[derive(Args, Debug)]
struct CliProfile {
    #[command(subcommand)]
    command: CliProfileCommand,
}

impl CliProfile {
    fn into_command(self) -> TackCommand {
        match self.command {
            CliProfileCommand::Show { report } => TackCommand::ProfileShow { report },
            CliProfileCommand::Compare { before, after } => TackCommand::ProfileCompare { before, after },
        }
    }
}

#[derive(Debug, Subcommand)]
enum CliProfileCommand {
    #[command(about = help::PROFILE_SHOW)]
    Show {
        #[arg(value_name = "REPORT", help = help::PROFILE_REPORT_PATH)]
        report: PathBuf,
    },
    #[command(about = help::PROFILE_COMPARE)]
    Compare {
        #[arg(value_name = "BEFORE", help = help::PROFILE_BEFORE)]
        before: PathBuf,
        #[arg(value_name = "AFTER", help = help::PROFILE_AFTER)]
        after: PathBuf,
    },
}

#[derive(Args, Debug)]
struct CliInit {
    #[arg(value_name = "DIRECTORY", help = help::INIT_DIRECTORY)]
    directory: Option<PathBuf>,
    #[arg(long, value_name = "IDENTITY", help = help::PACKAGE)]
    package: Option<CommandLineText>,
}

#[derive(Args, Debug)]
struct CliLanguageServer {
    #[arg(long, value_name = "NAME", help = help::LANGUAGE_SERVER_TARGET)]
    target: Option<CommandLineText>,
}

#[derive(Args, Debug)]
struct CliSelection {
    #[arg(long, value_name = "IDENTITY", help = help::PACKAGE)]
    package: Option<CommandLineText>,
    #[arg(long, value_name = "NAME", help = help::PRODUCT)]
    product: Option<CommandLineText>,
    #[arg(long, value_name = "NAME", help = help::TARGET)]
    target: Option<CommandLineText>,
}

#[derive(Args, Debug)]
struct CliBuild {
    #[command(flatten)]
    selection: CliSelection,
    #[arg(long, hide = true)]
    linker_map: bool,
    #[arg(long, help = help::RELEASE)]
    release: bool,
    #[arg(
        long = "inspect",
        value_enum,
        value_name = "ARTIFACT",
        help = help::INSPECTION_ARTIFACT
    )]
    inspections: Vec<CliInspectionArtifact>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum CliInspectionArtifact {
    #[value(help = help::ARTIFACT_ASSEMBLY)]
    Assembly,
    #[value(help = help::ARTIFACT_BACKEND_IR)]
    BackendIr,
    #[value(help = help::ARTIFACT_UNOPTIMIZED_BACKEND_IR)]
    UnoptimizedBackendIr,
    #[value(help = help::ARTIFACT_BACKEND_BITCODE)]
    BackendBitcode,
    #[value(help = help::ARTIFACT_OBJECT)]
    RelocatableObject,
}

impl From<CliInspectionArtifact> for TargetOutputKind {
    fn from(inspection: CliInspectionArtifact) -> Self {
        match inspection {
            CliInspectionArtifact::Assembly => Self::Assembly,
            CliInspectionArtifact::BackendIr => Self::BackendIr,
            CliInspectionArtifact::UnoptimizedBackendIr => Self::UnoptimizedBackendIr,
            CliInspectionArtifact::BackendBitcode => Self::BackendBitcode,
            CliInspectionArtifact::RelocatableObject => Self::RelocatableObject,
        }
    }
}

impl CliBuild {
    const fn configuration(&self) -> crate::tack::model::TackBuildConfiguration {
        build_configuration(self.release)
    }
}

impl From<CliSelection> for TackSelection {
    fn from(selection: CliSelection) -> Self {
        Self {
            package: selection.package,
            product: selection.product,
            target: selection.target,
        }
    }
}

#[derive(Args, Debug)]
#[command(trailing_var_arg = true)]
struct CliExecution {
    #[command(flatten)]
    selection: CliSelection,
    #[arg(long, help = help::RELEASE)]
    release: bool,
    #[arg(value_name = "ARG", help = help::PROGRAM_ARGUMENT)]
    arguments: Vec<OsString>,
}

impl CliExecution {
    const fn configuration(&self) -> crate::tack::model::TackBuildConfiguration {
        build_configuration(self.release)
    }
}

#[derive(Args, Debug)]
struct CliTest {
    #[command(flatten)]
    selection: CliSelection,
    #[arg(long, help = help::RELEASE)]
    release: bool,
    #[arg(long, help = help::TEST_NO_BUILD)]
    no_build: bool,
    #[arg(long, conflicts_with = "jobs", help = help::TEST_SEQUENTIAL)]
    sequential: bool,
    #[arg(long, value_name = "N", help = help::TEST_JOBS)]
    jobs: Option<NonZeroUsize>,
    #[arg(long, value_name = "MILLISECONDS", help = help::TEST_TIMEOUT)]
    timeout_ms: Option<u64>,
    #[arg(long, conflicts_with = "discard_output", help = help::TEST_NO_CAPTURE)]
    no_capture: bool,
    #[arg(long, conflicts_with = "no_capture", help = help::TEST_DISCARD_OUTPUT)]
    discard_output: bool,
    #[arg(
        long,
        default_value_t = 1_048_576,
        value_name = "BYTES",
        help = help::TEST_CAPTURE_LIMIT
    )]
    capture_limit: u64,
    #[arg(long, help = help::TEST_SHOW_OUTPUT)]
    show_output: bool,
    #[arg(
        long,
        value_name = "FILE",
        hide = true,
        conflicts_with_all = [
            "sequential",
            "jobs",
            "timeout_ms",
            "no_capture",
            "discard_output",
            "capture_limit",
            "show_output",
            "filters"
        ]
    )]
    batch_request: Option<PathBuf>,
    #[arg(long = "native-link-input", value_name = "NAME=KIND", hide = true)]
    native_link_inputs: Vec<String>,
    #[arg(value_name = "FILTER", help = help::TEST_FILTER)]
    filters: Vec<CommandLineText>,
}

const fn build_configuration(release: bool) -> crate::tack::model::TackBuildConfiguration {
    if release {
        crate::tack::model::TackBuildConfiguration::Release
    } else {
        crate::tack::model::TackBuildConfiguration::Debug
    }
}

#[derive(Args, Debug)]
struct CliFormat {
    #[arg(long, help = help::FORMAT_CHECK)]
    check: bool,
    #[arg(long = "config", value_name = "FILE", help = help::FORMAT_CONFIG)]
    configuration: Option<PathBuf>,
    #[arg(value_name = "FILE", help = help::SOURCE_FILE)]
    files: Vec<PathBuf>,
}

#[derive(Args, Debug)]
struct CliInspect {
    #[command(flatten)]
    selection: CliSelection,
    #[arg(value_enum, help = help::INSPECTION)]
    inspection: CliInspection,
    #[arg(long, default_value_t = 0, help = help::SOURCE_ID)]
    source_id: u32,
    #[arg(long, help = help::SOURCE_OFFSET)]
    offset: Option<u32>,
    #[arg(long, help = help::MIR_SOURCE)]
    source: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum CliInspection {
    #[value(help = help::INSPECT_PROJECT)]
    Project,
    #[value(help = help::INSPECT_SOURCE)]
    Source,
    #[value(help = help::INSPECT_TOKENS)]
    Tokens,
    #[value(help = help::INSPECT_SYNTAX)]
    Syntax,
    #[value(help = help::INSPECT_DECLARATIONS)]
    Declarations,
    #[value(help = help::INSPECT_SYMBOLS)]
    Symbols,
    #[value(help = help::INSPECT_BOUND)]
    Bound,
    #[value(help = help::INSPECT_LOWERED)]
    Lowered,
    #[value(help = help::INSPECT_MIR)]
    Mir,
}

impl From<CliInspection> for TackInspection {
    fn from(inspection: CliInspection) -> Self {
        match inspection {
            CliInspection::Project => Self::Project,
            CliInspection::Source => Self::Source,
            CliInspection::Tokens => Self::Tokens,
            CliInspection::Syntax => Self::Syntax,
            CliInspection::Declarations => Self::Declarations,
            CliInspection::Symbols => Self::Symbols,
            CliInspection::Bound => Self::Bound,
            CliInspection::Lowered => Self::Lowered,
            CliInspection::Mir => Self::Mir,
        }
    }
}

#[derive(Args, Debug)]
struct CliVendor {
    #[command(subcommand)]
    command: CliVendorCommand,
}

impl CliVendor {
    fn into_command(self) -> TackCommand {
        match self.command {
            CliVendorCommand::Install(install) => {
                TackCommand::VendorInstall { name: install.name, repository: install.repository }
            }
        }
    }
}

#[derive(Debug, Subcommand)]
enum CliVendorCommand {
    #[command(about = help::VENDOR_INSTALL)]
    Install(CliVendorInstall),
}

#[derive(Args, Debug)]
struct CliVendorInstall {
    #[arg(value_name = "NAME", help = help::VENDOR_NAME)]
    name: CommandLineText,
    #[arg(value_name = "GIT_REPOSITORY", help = help::VENDOR_REPOSITORY)]
    repository: String,
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use bray_diagnostics::DiagnosticKind;
    use bray_test_protocol::{TestCaptureLimits, TestCapturePolicy, TestDuration, TestTimeoutPolicy};
    use clap::CommandFactory;

    use crate::tack::model::{TackBuildConfiguration, TackCommand, TackProfileMode};
    use crate::tack::{TackCommandKind, TackInvocation};

    use super::Cli;

    #[test]
    fn tack_help_describes_every_public_command_argument_and_value() {
        let mut command = Cli::command();

        bray_testing::assert_complete_command_help(&mut command);

        let help = command.render_long_help().to_string();

        assert!(help.contains("--workspace <DIRECTORY>"));
        assert!(help.contains("project workspace root"));
        assert!(help.contains("--profile <MODE>"));
        assert!(help.contains("compiler timing and unit statistics"));
    }

    #[test]
    fn routes_every_project_command() {
        let cases = [
            (vec!["init"], TackCommandKind::Init),
            (vec!["check"], TackCommandKind::Check),
            (vec!["build"], TackCommandKind::Build),
            (vec!["storage"], TackCommandKind::Storage),
            (vec!["clean"], TackCommandKind::Clean),
            (vec!["run"], TackCommandKind::Run),
            (vec!["test"], TackCommandKind::Test),
            (vec!["fmt"], TackCommandKind::Format),
            (vec!["inspect", "project"], TackCommandKind::Inspect),
            (vec!["profile", "show", "profile.json"], TackCommandKind::Profile),
            (vec!["lsp"], TackCommandKind::LanguageServer),
            (
                vec![
                    "vendor",
                    "install",
                    "math",
                    "https://example.invalid/math.git",
                ],
                TackCommandKind::VendorInstall,
            ),
        ];

        for (arguments, expected) in cases {
            let invocation = TackInvocation::try_from_arguments(std::iter::once("bray").chain(arguments))
                .unwrap_or_else(|error| panic!("command should parse: {error:?}"));

            assert_eq!(invocation.command_kind(), expected);
        }
    }

    #[test]
    fn keeps_workspace_selection_explicit() {
        let invocation = TackInvocation::try_from_arguments([
            "bray",
            "--workspace",
            "project",
            "check",
            "--package",
            "example.application",
            "--product",
            "app",
            "--target",
            "native",
        ])
        .unwrap_or_else(|error| panic!("selection should parse: {error:?}"));

        assert_eq!(invocation.workspace_root(), Path::new("project"));
        assert_eq!(invocation.command_kind(), TackCommandKind::Check);
    }

    #[test]
    fn storage_filters_and_clean_preview_do_not_enable_compiler_profiling() {
        use crate::tack::model::{TackStorageAction, TackStorageOptions};

        for (arguments, expected_action) in [
            (vec!["storage"], TackStorageAction::Report),
            (vec!["clean"], TackStorageAction::Clean),
            (vec!["clean", "--dry-run"], TackStorageAction::PreviewClean),
        ] {
            let invocation = TackInvocation::try_from_arguments(std::iter::once("bray").chain(arguments).chain([
                "--product",
                "inactive.package/app",
                "--target",
                "x86_64-unknown-linux-gnu",
                "--build-profile",
                "release",
                "--toolchain-revision",
                "llvm-test",
                "--kind",
                "caches",
            ]))
            .expect("fixture from arguments must succeed");

            let (_, _, _, _, _, profile, command) = invocation.into_parts();

            let TackCommand::Storage { options, action } = command else {
                panic!("expected storage command");
            };

            assert_eq!(profile, None);
            assert_eq!(action, expected_action);

            assert_eq!(
                options,
                TackStorageOptions {
                    product: Some(crate::test_support::command_line_text("inactive.package/app")),
                    target: Some(crate::test_support::command_line_text("x86_64-unknown-linux-gnu")),
                    profile: Some("release".to_owned()),
                    toolchain: Some("llvm-test".to_owned()),
                    kind: Some(bray_emitter::StorageKind::Caches),
                }
            );
        }
    }

    #[test]
    fn keeps_explicit_toolchain_selection() {
        let invocation = TackInvocation::try_from_arguments(["bray", "--toolchain-root", "toolchain", "check"])
            .unwrap_or_else(|error| panic!("toolchain selection should parse: {error:?}"));

        assert_eq!(invocation.toolchain_root(), Some(Path::new("toolchain")));
    }

    #[test]
    fn keeps_verbose_workflow_selection() {
        let invocation = TackInvocation::try_from_arguments(["bray", "--verbose", "build"])
            .unwrap_or_else(|error| panic!("verbose build should parse: {error:?}"));

        assert!(invocation.verbose());
    }

    #[test]
    fn keeps_mir_source_annotations_opt_in() {
        let invocation = TackInvocation::try_from_arguments(["bray", "inspect", "mir", "--source"])
            .unwrap_or_else(|error| panic!("MIR source annotations should parse: {error:?}"));

        let (_, _, _, _, _, _, command) = invocation.into_parts();

        let TackCommand::Inspect { source, .. } = command else {
            panic!("expected MIR inspection command");
        };

        assert!(source);
    }

    #[test]
    fn release_applies_to_every_command_that_builds_products() {
        for command in ["build", "run", "test"] {
            let invocation = TackInvocation::try_from_arguments(["bray", command, "--release"])
                .unwrap_or_else(|error| panic!("release {command} should parse: {error:?}"));

            let (_, _, _, _, _, _, command) = invocation.into_parts();

            let configuration = match command {
                TackCommand::Build { configuration, .. }
                | TackCommand::Run { configuration, .. }
                | TackCommand::Test { configuration, .. } => configuration,
                command => panic!("expected product-building command, got {command:?}"),
            };

            assert_eq!(configuration, TackBuildConfiguration::Release);
        }
    }

    #[test]
    fn test_options_retain_selection_and_bounded_execution_policy() {
        let invocation = TackInvocation::try_from_arguments([
            "bray",
            "test",
            "parser",
            "recovery",
            "--jobs",
            "3",
            "--timeout-ms",
            "250",
            "--capture-limit",
            "2048",
            "--show-output",
        ])
        .unwrap_or_else(|error| panic!("test options should parse: {error:?}"));

        let (_, _, _, _, _, _, command) = invocation.into_parts();

        let TackCommand::Test {
            filters,
            maximum_concurrency,
            timeout_milliseconds,
            capture,
            show_output,
            ..
        } = command
        else {
            panic!("expected test command");
        };

        assert_eq!(filters, ["parser", "recovery"].map(crate::test_support::command_line_text));

        let options = crate::tack::model::TackTestOptions::new(
            Vec::new(),
            maximum_concurrency,
            timeout_milliseconds,
            capture,
            show_output,
        );

        assert_eq!(options.maximum_concurrency, 3);

        assert_eq!(
            options.timeout,
            TestTimeoutPolicy::Limit(TestDuration::from_nanoseconds(250_000_000))
        );

        assert_eq!(options.capture, TestCapturePolicy::Captured(TestCaptureLimits::new(2048, 4096)));

        assert!(options.show_output);
    }

    #[test]
    fn test_jobs_rejects_zero() {
        let result = TackInvocation::try_from_arguments(["bray", "test", "--jobs", "0"]);

        assert!(result.is_err());
    }

    #[test]
    fn test_no_build_selection_is_explicit() {
        let invocation = TackInvocation::try_from_arguments(["bray", "test", "--no-build"])
            .unwrap_or_else(|error| panic!("no-build test selection should parse: {error:?}"));

        let (_, _, _, _, _, _, command) = invocation.into_parts();

        let TackCommand::Test { no_build, .. } = command else {
            panic!("expected test command");
        };

        assert!(no_build);
    }

    #[test]
    fn unexpected_argument_error_names_the_argument() {
        let error = TackInvocation::try_from_arguments(["bray", "--release", "test"])
            .expect_err("unsupported release argument must be rejected");

        let (_, _, stderr) = error.into_output();

        assert!(stderr.contains("--release"));
    }

    #[test]
    fn hidden_test_batch_request_is_retained_and_rejects_individual_plan_options() {
        let invocation = TackInvocation::try_from_arguments([
            "bray",
            "test",
            "--product",
            "api",
            "--batch-request",
            "batch.json",
        ])
        .unwrap_or_else(|error| panic!("batch request should parse: {error:?}"));

        let (_, _, _, _, _, _, command) = invocation.into_parts();

        let TackCommand::Test { batch_request, .. } = command else {
            panic!("expected test command");
        };

        assert_eq!(batch_request, Some(PathBuf::from("batch.json")));

        assert!(
            TackInvocation::try_from_arguments(["bray", "test", "--batch-request", "batch.json", "filter",]).is_err()
        );
    }

    #[test]
    fn hidden_test_native_link_inputs_are_retained() {
        let invocation = TackInvocation::try_from_arguments(["bray", "test", "--native-link-input", "Kernel32=system"])
            .unwrap_or_else(|error| panic!("native link input should parse: {error:?}"));

        let (_, _, _, _, _, _, command) = invocation.into_parts();

        let TackCommand::Test { native_link_inputs, .. } = command else {
            panic!("expected test command");
        };

        assert_eq!(native_link_inputs, ["Kernel32=system"]);
    }

    #[test]
    fn accepts_formatter_file_and_standard_input_forms() {
        for arguments in [
            vec!["bray", "fmt", "--check", "src/main.bray"],
            vec!["bray", "fmt", "-"],
        ] {
            let invocation = TackInvocation::try_from_arguments(arguments)
                .unwrap_or_else(|error| panic!("format input should parse: {error:?}"));

            assert_eq!(invocation.command_kind(), TackCommandKind::Format);
        }
    }

    #[test]
    fn formatter_configuration_override_is_retained() {
        let invocation = TackInvocation::try_from_arguments([
            "bray",
            "fmt",
            "--config",
            "configuration/brayfmt.json",
            "src/main.bray",
        ])
        .unwrap_or_else(|error| panic!("formatter configuration should parse: {error:?}"));

        let (_, _, _, _, _, _, command) = invocation.into_parts();

        let TackCommand::Format { configuration, .. } = command else {
            panic!("expected formatter command");
        };

        assert_eq!(configuration, Some(PathBuf::from("configuration/brayfmt.json")));
    }

    #[test]
    fn profile_selection_is_forwarded_with_a_distinct_report_directory() {
        let invocation = TackInvocation::try_from_arguments([
            "bray",
            "--profile=trace",
            "--profile-output",
            "profiles",
            "build",
        ])
        .unwrap_or_else(|error| panic!("profile selection should parse: {error:?}"));

        let (_, _, _, _, _, profile, _) = invocation.into_parts();

        let profile = profile.unwrap_or_else(|| panic!("profile selection must be retained"));

        assert_eq!(profile.mode(), TackProfileMode::Trace);
        assert_eq!(profile.output_directory(), Some(Path::new("profiles")));
    }

    #[test]
    fn profiling_rejects_a_no_build_test_rerun() {
        let error = TackInvocation::try_from_arguments(["bray", "--profile=summary", "test", "--no-build"])
            .expect_err("profiling should require compiler work");

        bray_testing::assert_goal_state_diagnostic_kind(
            &error.into_diagnostics(),
            DiagnosticKind::ProjectCommandSelectionInvalid,
        );
    }

    #[test]
    fn trace_requires_a_machine_report_directory() {
        let result = TackInvocation::try_from_arguments(["bray", "--profile=trace", "build"]);

        assert!(result.is_err());
    }
}

#[derive(Args, Debug)]
struct CliStorage {
    #[arg(long, value_name = "PACKAGE/PRODUCT", help = help::STORAGE_PRODUCT)]
    product: Option<CommandLineText>,
    #[arg(long, value_name = "TARGET", help = help::STORAGE_TARGET)]
    target: Option<CommandLineText>,
    #[arg(long = "build-profile", value_name = "PROFILE", help = help::STORAGE_PROFILE)]
    build_profile: Option<String>,
    #[arg(long = "toolchain-revision", value_name = "REVISION", help = help::STORAGE_TOOLCHAIN)]
    toolchain: Option<String>,
    #[arg(long, value_enum, help = help::STORAGE_KIND)]
    kind: Option<CliStorageKind>,
}

#[derive(Args, Debug)]
struct CliClean {
    #[command(flatten)]
    options: CliStorage,
    #[arg(long, help = help::CLEAN_DRY_RUN)]
    dry_run: bool,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliStorageKind {
    #[value(help = help::STORAGE_PRODUCTS)]
    Products,
    #[value(help = help::STORAGE_CACHES)]
    Caches,
    #[value(help = help::STORAGE_INTERMEDIATES)]
    Intermediates,
}

impl From<CliStorage> for crate::tack::model::TackStorageOptions {
    fn from(value: CliStorage) -> Self {
        Self {
            product: value.product,
            target: value.target,
            profile: value.build_profile,
            toolchain: value.toolchain,
            kind: value.kind.map(|kind| match kind {
                CliStorageKind::Products => bray_emitter::StorageKind::Products,
                CliStorageKind::Caches => bray_emitter::StorageKind::Caches,
                CliStorageKind::Intermediates => bray_emitter::StorageKind::Intermediates,
            }),
        }
    }
}
