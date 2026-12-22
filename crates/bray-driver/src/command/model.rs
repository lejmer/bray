use std::path::PathBuf;

use bray_compilation::{CompilationOptions, CompilationProfileConfiguration, PackageSourceAuthority, WorkerBudget};
use bray_messages::DiagnosticRenderer;
use bray_standard_library::StandardLibraryRoot;
use bray_tooling::{InspectionTarget, OutputFormat};

use super::{DriverCompilationConfiguration, DriverProductConfiguration};

/// Options shared by all driver commands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DriverOptions {
    worker_budget: WorkerBudget,
    output_format: OutputFormat,
    renderer: DiagnosticRenderer,
    compilation: DriverCompilationConfiguration,
    standard_library_root: Option<StandardLibraryRoot>,
    native_implementations: Vec<PathBuf>,
    package_source_authority: PackageSourceAuthority,
    profile: Option<CompilationProfileConfiguration>,
    profile_output: Option<PathBuf>,
    expected_source_digest: Option<[u8; 32]>,
}

impl DriverOptions {
    /// Creates shared driver options with English text output.
    pub const fn new(
        worker_budget: WorkerBudget,
        output_format: OutputFormat,
        compilation: DriverCompilationConfiguration,
        standard_library_root: Option<StandardLibraryRoot>,
        native_implementations: Vec<PathBuf>,
        package_source_authority: PackageSourceAuthority,
    ) -> Self {
        Self {
            worker_budget,
            output_format,
            renderer: DiagnosticRenderer::english(),
            compilation,
            standard_library_root,
            native_implementations,
            package_source_authority,
            profile: None,
            profile_output: None,
            expected_source_digest: None,
        }
    }

    /// Selects the language of diagnostics in text output.
    pub const fn with_renderer(mut self, renderer: DiagnosticRenderer) -> Self {
        self.renderer = renderer;

        self
    }

    /// Enables compiler profiling and optionally selects a machine-report destination.
    pub fn with_profile(mut self, profile: CompilationProfileConfiguration, output: Option<PathBuf>) -> Self {
        self.profile = Some(profile);
        self.profile_output = output;

        self
    }

    /// Requires the compiler-loaded source inputs to match one caller-provided identity.
    pub const fn with_expected_source_digest(mut self, digest: [u8; 32]) -> Self {
        self.expected_source_digest = Some(digest);

        self
    }

    /// Returns the compiler-owned CPU worker budget.
    pub const fn worker_budget(&self) -> WorkerBudget {
        self.worker_budget
    }

    /// Returns the selected driver output format.
    pub const fn output_format(&self) -> OutputFormat {
        self.output_format
    }

    /// Returns the renderer for diagnostics in text output.
    pub const fn renderer(&self) -> DiagnosticRenderer {
        self.renderer
    }

    /// Returns compilation options derived from driver options.
    pub fn compilation_options(&self) -> CompilationOptions {
        CompilationOptions::new(
            self.worker_budget,
            self.compilation.product_kind(),
            bray_compilation::SelectedTarget::for_native(self.compilation.target()),
        )
        .with_native_link_inputs(self.compilation.native_link_inputs().iter().cloned())
    }

    /// Returns the exact package-product compilation context.
    pub const fn compilation(&self) -> &DriverCompilationConfiguration {
        &self.compilation
    }

    /// Returns the explicitly selected standard-library bundle root.
    pub const fn standard_library_root(&self) -> Option<&StandardLibraryRoot> {
        self.standard_library_root.as_ref()
    }

    /// Returns native dependency artifacts that do not add source imports.
    pub fn native_implementations(&self) -> &[PathBuf] {
        &self.native_implementations
    }

    /// Returns the authority governing source package identities.
    pub const fn package_source_authority(&self) -> PackageSourceAuthority {
        self.package_source_authority
    }

    /// Returns the selected compiler profiling configuration.
    pub const fn profile(&self) -> Option<CompilationProfileConfiguration> {
        self.profile
    }

    /// Returns the selected machine-report destination.
    pub fn profile_output(&self) -> Option<&std::path::Path> {
        self.profile_output.as_deref()
    }

    /// Returns the expected source-input identity supplied by a build orchestrator.
    pub const fn expected_source_digest(&self) -> Option<[u8; 32]> {
        self.expected_source_digest
    }
}

/// Stable category for a driver command.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DriverCommandKind {
    /// Builds one selected package product.
    Build,
    /// Checks source files.
    Check,
    /// Inspects loaded source snapshots.
    InspectSource,
    /// Inspects lexed source tokens.
    InspectTokens,
    /// Inspects parsed source syntax trees.
    InspectSyntax,
    /// Inspects discovered declarations.
    InspectDeclarations,
    /// Inspects the compilation-wide symbol graph.
    InspectSymbols,
    /// Inspects bound semantic units from one source.
    InspectBound,
    /// Inspects lowered units from one source.
    InspectLowered,
    /// Renders lowered units as MIR notation.
    InspectMir,
}

/// Driver command selected by the CLI.
#[derive(Debug, Eq, PartialEq)]
pub enum DriverCommand {
    /// Builds one selected package product.
    Build {
        /// Typed product configuration.
        configuration: Box<DriverProductConfiguration>,
        /// Source files in the product source graph.
        files: Vec<PathBuf>,
    },
    /// Checks source files.
    Check {
        /// Source files to check.
        files: Vec<PathBuf>,
        /// Destination for the compiled package interface, when requested.
        interface_output: Option<PathBuf>,
    },
    /// Inspects loaded source snapshots.
    InspectSource {
        /// Source files to inspect.
        files: Vec<PathBuf>,
    },
    /// Inspects lexed source tokens.
    InspectTokens {
        /// Source files to inspect.
        files: Vec<PathBuf>,
    },
    /// Inspects parsed source syntax trees.
    InspectSyntax {
        /// Source files to inspect.
        files: Vec<PathBuf>,
    },
    /// Inspects discovered declarations.
    InspectDeclarations {
        /// Source files to inspect.
        files: Vec<PathBuf>,
    },
    /// Inspects the compilation-wide symbol graph.
    InspectSymbols {
        /// Source files to inspect.
        files: Vec<PathBuf>,
    },
    /// Inspects bound semantic units from one source.
    InspectBound {
        /// Source and optional position used to select semantic units.
        target: InspectionTarget,
        /// Source files to inspect.
        files: Vec<PathBuf>,
    },
    /// Inspects lowered units from one source.
    InspectLowered {
        /// Source and optional position used to select semantic units.
        target: InspectionTarget,
        /// Source files to inspect.
        files: Vec<PathBuf>,
    },
    /// Renders lowered units as MIR notation.
    InspectMir {
        /// Source and optional position used to select semantic units.
        target: InspectionTarget,
        /// Source files to inspect.
        files: Vec<PathBuf>,
        /// Whether text notation includes source-anchored comments.
        source: bool,
    },
}

macro_rules! with_command_files {
    ($command:expr, $files:ident => $result:expr) => {
        match $command {
            DriverCommand::Build { files: $files, .. }
            | DriverCommand::Check { files: $files, .. }
            | DriverCommand::InspectSource { files: $files }
            | DriverCommand::InspectTokens { files: $files }
            | DriverCommand::InspectSyntax { files: $files }
            | DriverCommand::InspectDeclarations { files: $files }
            | DriverCommand::InspectSymbols { files: $files }
            | DriverCommand::InspectBound { files: $files, .. }
            | DriverCommand::InspectLowered { files: $files, .. }
            | DriverCommand::InspectMir { files: $files, .. } => $result,
        }
    };
}

impl DriverCommand {
    /// Creates a product build command.
    pub fn build(configuration: DriverProductConfiguration, files: Vec<PathBuf>) -> Self {
        Self::Build { configuration: Box::new(configuration), files }
    }

    /// Creates a check command.
    pub fn check(files: Vec<PathBuf>, interface_output: Option<PathBuf>) -> Self {
        Self::Check { files, interface_output }
    }

    /// Creates an inspect-source command.
    pub fn inspect_source(files: Vec<PathBuf>) -> Self {
        Self::InspectSource { files }
    }

    /// Creates an inspect-tokens command.
    pub fn inspect_tokens(files: Vec<PathBuf>) -> Self {
        Self::InspectTokens { files }
    }

    /// Creates an inspect-syntax command.
    pub fn inspect_syntax(files: Vec<PathBuf>) -> Self {
        Self::InspectSyntax { files }
    }

    /// Creates an inspect-declarations command.
    pub fn inspect_declarations(files: Vec<PathBuf>) -> Self {
        Self::InspectDeclarations { files }
    }

    /// Creates an inspect-symbols command.
    pub fn inspect_symbols(files: Vec<PathBuf>) -> Self {
        Self::InspectSymbols { files }
    }

    /// Creates an inspect-bound command.
    pub fn inspect_bound(target: InspectionTarget, files: Vec<PathBuf>) -> Self {
        Self::InspectBound { target, files }
    }

    /// Creates an inspect-lowered command.
    pub fn inspect_lowered(target: InspectionTarget, files: Vec<PathBuf>) -> Self {
        Self::InspectLowered { target, files }
    }

    /// Creates an inspect-MIR command.
    pub fn inspect_mir(target: InspectionTarget, files: Vec<PathBuf>, source: bool) -> Self {
        Self::InspectMir { target, files, source }
    }

    /// Returns this command's stable category.
    pub const fn kind(&self) -> DriverCommandKind {
        match self {
            Self::Build { .. } => DriverCommandKind::Build,
            Self::Check { .. } => DriverCommandKind::Check,
            Self::InspectSource { .. } => DriverCommandKind::InspectSource,
            Self::InspectTokens { .. } => DriverCommandKind::InspectTokens,
            Self::InspectSyntax { .. } => DriverCommandKind::InspectSyntax,
            Self::InspectDeclarations { .. } => DriverCommandKind::InspectDeclarations,
            Self::InspectSymbols { .. } => DriverCommandKind::InspectSymbols,
            Self::InspectBound { .. } => DriverCommandKind::InspectBound,
            Self::InspectLowered { .. } => DriverCommandKind::InspectLowered,
            Self::InspectMir { .. } => DriverCommandKind::InspectMir,
        }
    }

    /// Returns the command's source file paths.
    pub fn files(&self) -> &[PathBuf] {
        with_command_files!(self, files => files)
    }

    /// Returns the source and optional position selected for semantic-unit inspection.
    pub const fn unit_inspection_target(&self) -> Option<InspectionTarget> {
        match self {
            Self::InspectBound { target, .. }
            | Self::InspectLowered { target, .. }
            | Self::InspectMir { target, .. } => Some(*target),
            _ => None,
        }
    }

    /// Returns whether MIR notation should include source-anchored comments.
    pub const fn mir_source_annotations(&self) -> bool {
        match self {
            Self::InspectMir { source, .. } => *source,
            _ => false,
        }
    }

    /// Returns the selected product configuration for a build command.
    pub const fn product_configuration(&self) -> Option<&DriverProductConfiguration> {
        match self {
            Self::Build { configuration, .. } => Some(configuration),
            _ => None,
        }
    }

    pub(crate) fn into_files(self) -> Vec<PathBuf> {
        with_command_files!(self, files => files)
    }

    /// Returns the package-interface destination requested by a check command.
    pub fn interface_output(&self) -> Option<&std::path::Path> {
        match self {
            Self::Check { interface_output, .. } => interface_output.as_deref(),
            _ => None,
        }
    }
}

/// Parsed driver invocation.
#[derive(Debug, Eq, PartialEq)]
pub struct DriverInvocation {
    options: DriverOptions,
    command: DriverCommand,
    output_file: Option<PathBuf>,
}

impl DriverInvocation {
    /// Creates a parsed driver invocation from options and a command.
    pub const fn new(options: DriverOptions, command: DriverCommand, output_file: Option<PathBuf>) -> Self {
        Self { options, command, output_file }
    }

    /// Returns shared driver options.
    pub const fn options(&self) -> &DriverOptions {
        &self.options
    }

    /// Returns the selected driver command.
    pub const fn command(&self) -> &DriverCommand {
        &self.command
    }

    /// Returns the inspection report destination, when one was requested.
    pub fn output_file(&self) -> Option<&std::path::Path> {
        self.output_file.as_deref()
    }

    /// Consumes this invocation into options, command, and report destination.
    pub fn into_parts(self) -> (DriverOptions, DriverCommand, Option<PathBuf>) {
        (self.options, self.command, self.output_file)
    }
}
