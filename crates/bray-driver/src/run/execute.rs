use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bray_base::write_file_atomically;
use bray_compilation::{Compilation, CompilationLoadError, CompilationProfileReport, CompilationRequest};
use bray_diagnostics::{
    Diagnostic, DiagnosticArtifactKind, DiagnosticBag, DiagnosticId, DiagnosticProjectCommandFailure,
};
use bray_messages::DiagnosticRenderer;
use bray_tooling::{
    InspectionError, InspectionOutput, OutputFormat, ProductCompilationInputs, SourceInputError,
    exit_code_from_diagnostics, load_compilation, render_bound_inspection, render_declaration_inspection,
    render_lowered_inspection, render_mir_inspection, render_source_inspection, render_symbol_inspection,
    render_syntax_inspection, render_token_inspection, source_inputs_from_file_arguments,
};

use crate::command::{DriverCommand, DriverCommandKind, DriverInvocation, DriverOptions};
use crate::run::diagnostic::artifact_write_failure;
use crate::run::{run_build_request, write_driver_output, write_driver_output_error};

/// Structured result from running the Bray compiler driver.
#[derive(Debug)]
pub struct DriverRunResult {
    exit_code: ExitCode,
    diagnostics: DiagnosticBag,
    compilation: Option<Compilation>,
    output_format: OutputFormat,
    renderer: DiagnosticRenderer,
    stdout: String,
    stderr: String,
    report_file: Option<PathBuf>,
    profile: Option<CompilationProfileReport>,
    profile_output: Option<PathBuf>,
    published_artifacts: Vec<PathBuf>,
    has_only_memory: bool,
}

impl DriverRunResult {
    pub(super) fn new(exit_code: ExitCode, diagnostics: DiagnosticBag, output_format: OutputFormat) -> Self {
        Self::with_output(exit_code, diagnostics, output_format, String::new(), String::new())
    }

    fn with_output(
        exit_code: ExitCode,
        diagnostics: DiagnosticBag,
        output_format: OutputFormat,
        stdout: String,
        stderr: String,
    ) -> Self {
        Self {
            exit_code,
            diagnostics,
            compilation: None,
            output_format,
            renderer: DiagnosticRenderer::english(),
            stdout,
            stderr,
            report_file: None,
            profile: None,
            profile_output: None,
            published_artifacts: Vec::new(),
            has_only_memory: false,
        }
    }

    fn with_compilation(
        exit_code: ExitCode,
        diagnostics: DiagnosticBag,
        output_format: OutputFormat,
        compilation: Compilation,
    ) -> Self {
        let profile = compilation.profile_report();

        Self {
            exit_code,
            diagnostics,
            compilation: Some(compilation),
            output_format,
            renderer: DiagnosticRenderer::english(),
            stdout: String::new(),
            stderr: String::new(),
            report_file: None,
            profile,
            profile_output: None,
            published_artifacts: Vec::new(),
            has_only_memory: false,
        }
    }

    fn with_output_and_compilation(
        exit_code: ExitCode,
        diagnostics: DiagnosticBag,
        output_format: OutputFormat,
        stdout: String,
        compilation: Compilation,
    ) -> Self {
        let mut result = Self::with_compilation(exit_code, diagnostics, output_format, compilation);

        result.stdout = stdout;

        result
    }

    /// Returns the process exit code selected by the driver.
    pub const fn exit_code(&self) -> ExitCode {
        self.exit_code
    }

    /// Returns diagnostics produced by the driver operation.
    pub const fn diagnostics(&self) -> &DiagnosticBag {
        &self.diagnostics
    }

    /// Returns the compilation source store when this result reached source loading.
    pub fn sources(&self) -> Option<&bray_source::SourceStore> {
        self.compilation.as_ref().map(Compilation::sources)
    }

    /// Returns the output format selected for driver-produced output.
    pub const fn output_format(&self) -> OutputFormat {
        self.output_format
    }

    /// Returns the renderer for diagnostics in text output.
    pub const fn renderer(&self) -> DiagnosticRenderer {
        self.renderer
    }

    /// Returns driver-owned stdout text, such as help or version output.
    pub fn stdout(&self) -> &str {
        &self.stdout
    }

    /// Returns driver-owned stderr text, such as command-line parser errors.
    pub fn stderr(&self) -> &str {
        &self.stderr
    }

    /// Returns the destination that should receive a copy of an inspection report.
    pub fn report_file(&self) -> Option<&Path> {
        self.report_file.as_deref()
    }

    /// Returns the immutable compiler profile when profiling was enabled.
    pub const fn profile(&self) -> Option<&CompilationProfileReport> {
        self.profile.as_ref()
    }

    /// Returns the destination for the machine-readable compiler profile.
    pub fn profile_output(&self) -> Option<&Path> {
        self.profile_output.as_deref()
    }

    /// Returns complete stable paths published by a successful build.
    pub fn published_artifacts(&self) -> &[PathBuf] {
        &self.published_artifacts
    }

    /// Returns whether this result carries driver-owned terminal output.
    pub fn has_terminal_output(&self) -> bool {
        !self.stdout.is_empty() || !self.stderr.is_empty()
    }

    const fn with_renderer(mut self, renderer: DiagnosticRenderer) -> Self {
        self.renderer = renderer;

        self
    }

    fn with_report_file(mut self, report_file: Option<PathBuf>) -> Self {
        self.report_file = report_file;

        self
    }

    pub(super) fn with_profile_output(mut self, profile_output: Option<PathBuf>) -> Self {
        self.profile_output = profile_output;

        self
    }

    pub(super) fn with_published_artifacts(mut self, artifacts: Vec<PathBuf>) -> Self {
        self.published_artifacts = artifacts;

        self
    }

    /// States that this result holds memory, and nothing that outlives the process, such as a temporary file.
    fn with_only_memory(mut self) -> Self {
        self.has_only_memory = true;

        self
    }
}

/// Runs the Bray compiler driver for the provided process arguments. A lone compiler request
/// argument reads the ordered arguments from standard input.
pub fn run(arguments: impl IntoIterator<Item = OsString>) -> ExitCode {
    let result = run_request(arguments, io::stdin().lock());
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();

    let exit_code = write_run_result(&result, &mut stdout, &mut stderr);

    // The process ends now, and freeing every part of a large compilation first takes noticeable time.
    if result.has_only_memory {
        std::mem::forget(result);
    }

    exit_code
}

fn run_request(arguments: impl IntoIterator<Item = OsString>, input: impl io::Read) -> DriverRunResult {
    match crate::command::expand_compiler_request(arguments.into_iter().collect(), input) {
        Ok(arguments) => run_result(arguments),
        Err(error) => invalid_invocation(error),
    }
}

/// Runs the Bray compiler driver and returns its structured outcome.
pub fn run_result(arguments: impl IntoIterator<Item = OsString>) -> DriverRunResult {
    let arguments = arguments.into_iter().collect::<Vec<_>>();

    bray_compilation::with_large_stack(|| run_command(arguments))
}

fn run_command(arguments: Vec<OsString>) -> DriverRunResult {
    let invocation = match DriverInvocation::try_from_arguments(arguments) {
        Ok(invocation) => invocation,
        Err(error) => return invalid_invocation(error),
    };

    let renderer = invocation.options().renderer();

    run_invocation(invocation).with_renderer(renderer)
}

fn run_invocation(invocation: DriverInvocation) -> DriverRunResult {
    let (options, command, report_file) = invocation.into_parts();

    let output_format = options.output_format();
    let profile_output = options.profile_output().map(Path::to_path_buf);

    let command = match command {
        DriverCommand::Build { configuration, files } => {
            return run_build_request(&options, *configuration, files, |_| {}).with_profile_output(profile_output);
        }
        command => command,
    };

    let command_kind = command.kind();
    let unit_inspection_target = command.unit_inspection_target();
    let mir_source_annotations = command.mir_source_annotations();
    let interface_output = command.interface_output().map(Path::to_path_buf);

    let request = match compilation_request(&options, command.into_files(), interface_output.is_some()) {
        Ok(request) => request,
        Err(diagnostics) => {
            let exit_code = exit_code_from_diagnostics(&diagnostics);

            return DriverRunResult::new(exit_code, diagnostics, output_format);
        }
    };

    if command_kind == DriverCommandKind::Check {
        return run_check_command(request, interface_output, output_format, options.compilation().product())
            .with_profile_output(profile_output);
    }

    if command_kind == DriverCommandKind::InspectSource {
        return run_inspect_source_command(request, output_format)
            .with_report_file(report_file)
            .with_profile_output(profile_output);
    }

    if command_kind == DriverCommandKind::InspectTokens {
        return run_inspection_command(request, output_format, render_token_inspection)
            .with_report_file(report_file)
            .with_profile_output(profile_output);
    }

    if command_kind == DriverCommandKind::InspectSyntax {
        return run_inspection_command(request, output_format, render_syntax_inspection)
            .with_report_file(report_file)
            .with_profile_output(profile_output);
    }

    if command_kind == DriverCommandKind::InspectDeclarations {
        return run_inspection_command(request, output_format, render_declaration_inspection)
            .with_report_file(report_file)
            .with_profile_output(profile_output);
    }

    if command_kind == DriverCommandKind::InspectSymbols {
        return run_inspection_command(request, output_format, render_symbol_inspection)
            .with_report_file(report_file)
            .with_profile_output(profile_output);
    }

    if command_kind == DriverCommandKind::InspectBound {
        let Some(target) = unit_inspection_target else {
            unreachable!("bound inspection command must retain its source target");
        };

        return run_inspection_command(request, output_format, |compilation, output_format| {
            render_bound_inspection(compilation, target, output_format)
        })
        .with_report_file(report_file)
        .with_profile_output(profile_output);
    }

    if command_kind == DriverCommandKind::InspectLowered {
        let Some(target) = unit_inspection_target else {
            unreachable!("lowered inspection command must retain its source target");
        };

        return run_inspection_command(request, output_format, |compilation, output_format| {
            render_lowered_inspection(compilation, target, output_format)
        })
        .with_report_file(report_file)
        .with_profile_output(profile_output);
    }

    if command_kind == DriverCommandKind::InspectMir {
        let Some(target) = unit_inspection_target else {
            unreachable!("MIR inspection command must retain its source target");
        };

        return run_inspection_command(request, output_format, |compilation, output_format| {
            render_mir_inspection(compilation, target, output_format, mir_source_annotations)
        })
        .with_report_file(report_file)
        .with_profile_output(profile_output);
    }

    match command_kind {
        DriverCommandKind::Build
        | DriverCommandKind::Check
        | DriverCommandKind::InspectSource
        | DriverCommandKind::InspectTokens
        | DriverCommandKind::InspectSyntax
        | DriverCommandKind::InspectDeclarations
        | DriverCommandKind::InspectSymbols
        | DriverCommandKind::InspectBound
        | DriverCommandKind::InspectLowered
        | DriverCommandKind::InspectMir => {
            unreachable!("handled command kind did not return")
        }
    }
}

fn run_check_command(
    request: CompilationRequest,
    interface_output: Option<PathBuf>,
    output_format: OutputFormat,
    product: &bray_symbols::ProductIdentity,
) -> DriverRunResult {
    let compilation = match load_compilation(request) {
        Ok(compilation) => compilation,
        Err(error) => return compilation_load_failure_result(error, output_format),
    };

    let mut diagnostics = compilation.check_diagnostics().clone();

    let Some(path) = interface_output else {
        return diagnostic_result_from_compilation(compilation, diagnostics, output_format).with_only_memory();
    };

    if !diagnostics.has_errors() {
        let diagnostic_id = DiagnosticId::from_index(diagnostics.len());

        if let Err(error) = publish_package_interface(&compilation, &path, diagnostic_id, product) {
            diagnostics.add_range(error);

            return driver_result_from_compilation(compilation, diagnostics, output_format, ExitCode::FAILURE);
        }
    }

    diagnostic_result_from_compilation(compilation, diagnostics, output_format)
}

fn run_inspect_source_command(request: CompilationRequest, output_format: OutputFormat) -> DriverRunResult {
    let compilation = match load_compilation(request) {
        Ok(compilation) => compilation,
        Err(error) => return compilation_load_failure_result(error, output_format),
    };

    if !compilation.source_diagnostics().is_empty() {
        let diagnostics = compilation.source_diagnostics().clone();

        return diagnostic_result_from_compilation(compilation, diagnostics, output_format);
    }

    let stdout = match render_source_inspection(&compilation, output_format) {
        Ok(stdout) => stdout,
        Err(error) => return inspection_failure_result(error, output_format),
    };

    DriverRunResult::with_output_and_compilation(
        ExitCode::SUCCESS,
        DiagnosticBag::new(),
        output_format,
        stdout,
        compilation,
    )
}

fn run_inspection_command(
    request: CompilationRequest,
    output_format: OutputFormat,
    render: impl FnOnce(&Compilation, OutputFormat) -> Result<InspectionOutput, InspectionError>,
) -> DriverRunResult {
    let compilation = match load_compilation(request) {
        Ok(compilation) => compilation,
        Err(error) => return compilation_load_failure_result(error, output_format),
    };

    if !compilation.source_diagnostics().is_empty() {
        let diagnostics = compilation.source_diagnostics().clone();

        return diagnostic_result_from_compilation(compilation, diagnostics, output_format);
    }

    let output = match render(&compilation, output_format) {
        Ok(output) => output,
        Err(error) => return inspection_failure_result(error, output_format),
    };

    let (stdout, diagnostics) = output.into_parts();

    let exit_code = exit_code_from_diagnostics(&diagnostics);

    DriverRunResult::with_output_and_compilation(exit_code, diagnostics, output_format, stdout, compilation)
}

fn diagnostic_result_from_compilation(
    compilation: Compilation,
    diagnostics: DiagnosticBag,
    output_format: OutputFormat,
) -> DriverRunResult {
    let exit_code = exit_code_from_diagnostics(&diagnostics);

    driver_result_from_compilation(compilation, diagnostics, output_format, exit_code)
}

pub(super) fn driver_result_from_compilation(
    compilation: Compilation,
    diagnostics: DiagnosticBag,
    output_format: OutputFormat,
    exit_code: ExitCode,
) -> DriverRunResult {
    DriverRunResult::with_compilation(exit_code, diagnostics, output_format, compilation)
}

fn compilation_load_failure_result(error: CompilationLoadError, output_format: OutputFormat) -> DriverRunResult {
    DriverRunResult::new(ExitCode::FAILURE, DiagnosticBag::single(error.diagnostic()), output_format)
}

fn inspection_failure_result(error: InspectionError, output_format: OutputFormat) -> DriverRunResult {
    project_command_failure_result(DiagnosticProjectCommandFailure::Inspection(error), output_format)
}

fn project_command_failure_result(
    failure: DiagnosticProjectCommandFailure,
    output_format: OutputFormat,
) -> DriverRunResult {
    let diagnostic = failure.diagnostic(DiagnosticId::new(0));

    DriverRunResult::new(ExitCode::FAILURE, DiagnosticBag::single(diagnostic), output_format)
}

pub(super) fn compilation_request(
    options: &DriverOptions,
    files: Vec<PathBuf>,
    export_interface: bool,
) -> Result<CompilationRequest, DiagnosticBag> {
    let configuration = options.compilation();

    let sources = source_inputs_from_file_arguments(files).map_err(SourceInputError::into_diagnostic_bag)?;

    let inputs = ProductCompilationInputs::new(
        configuration.source_package().clone(),
        options.package_source_authority(),
        options.standard_library_root().cloned(),
        configuration.platform_services().to_vec(),
    );

    let mut request = inputs.compilation_request(sources, options.compilation_options());

    if options
        .expected_source_digest()
        .is_some_and(|expected| request.source_input_digest() != expected)
    {
        return Err(bray_tooling::reusable_build_identity_mismatch_diagnostics(
            configuration.product(),
            bray_emitter::ProductBuildIdentityPart::Inputs,
        ));
    }

    let dependencies = configuration
        .dependencies()
        .iter()
        .map(crate::command::DriverDependencyInterface::input);

    request = request.with_dependency_interfaces(dependencies);
    request = request.with_runtime_roles(configuration.runtime_roles().iter().cloned());

    if let Some(profile) = options.profile() {
        // The request retains immutable package-product identity beyond driver configuration.
        request = request
            .with_profile(profile)
            .with_profile_product(configuration.product().clone());
    }

    request = request.with_native_implementations(
        options
            .native_implementations()
            .iter()
            .map(|path| bray_package_interface::PackageArtifactInput::file(path, None)),
    );

    if export_interface {
        request = request.with_package_interface_export(bray_tooling::package_interface_export_request(
            configuration.product().clone(),
            configuration.package_version(),
        ));
    }

    Ok(request)
}

fn publish_package_interface(
    compilation: &Compilation,
    destination: &Path,
    diagnostic_id: DiagnosticId,
    product: &bray_symbols::ProductIdentity,
) -> Result<(), DiagnosticBag> {
    use bray_compilation::ProductEmissionErrorKind;

    let failure = |kind: ProductEmissionErrorKind| {
        kind.diagnostics(product, compilation.selected_target().target().profile().identity())
    };

    let bundle = compilation
        .package_interface_export_bundle()
        .ok_or_else(|| failure(ProductEmissionErrorKind::PackageInterfaceUnavailable))?
        .as_ref()
        .map_err(|error| failure(ProductEmissionErrorKind::PackageInterface(error.clone())))?;

    let artifact = bray_package_interface::encode_package_interface(bundle)
        .map_err(|error| failure(ProductEmissionErrorKind::PackageInterfaceEncoding(error)))?;

    let implementation = bray_package_interface::PackageImplementationArtifact::try_from_export_bundle(
        &artifact,
        bundle,
        bray_package_interface::InterfaceValidationLimits::default(),
    )
    .map_err(|error| failure(ProductEmissionErrorKind::from(error)))?;

    publish_artifact(
        DiagnosticArtifactKind::PackageInterface,
        destination,
        artifact.bytes(),
        diagnostic_id,
    )
    .map_err(|diagnostic| DiagnosticBag::single(*diagnostic))?;

    implementation
        .verify_all()
        .expect("compiler-produced interface implementation must pass complete publication authentication");

    let implementation_destination = destination.with_extension("brayimpl");

    publish_artifact(
        DiagnosticArtifactKind::PackageImplementation,
        &implementation_destination,
        &implementation
            .shared_bytes()
            .map_err(|error| DiagnosticBag::single(error.into_diagnostic(diagnostic_id)))?,
        diagnostic_id,
    )
    .map_err(|diagnostic| DiagnosticBag::single(*diagnostic))
}
fn publish_artifact(
    artifact: DiagnosticArtifactKind,
    destination: &Path,
    bytes: &[u8],
    diagnostic_id: DiagnosticId,
) -> Result<(), Box<Diagnostic>> {
    write_file_atomically(destination, bytes)
        .map_err(|error| Box::new(artifact_write_failure(diagnostic_id, artifact, destination, error.kind())))
}

fn invalid_invocation(error: crate::command::DriverCliError) -> DriverRunResult {
    let exit_code = error.exit_code();
    let output_format = error.output_format();
    let renderer = error.renderer();

    let (diagnostics, stdout, stderr) = error.into_diagnostics_and_output();

    DriverRunResult::with_output(exit_code, diagnostics, output_format, stdout, stderr).with_renderer(renderer)
}

#[cfg(test)]
fn run_with_writers(
    arguments: impl IntoIterator<Item = OsString>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let result = run_result(arguments);

    write_run_result(&result, stdout, stderr)
}

fn write_run_result(result: &DriverRunResult, stdout: &mut impl Write, stderr: &mut impl Write) -> ExitCode {
    match write_driver_output(result, stdout, stderr) {
        Ok(()) => result.exit_code(),
        Err(error) => {
            let _ = write_driver_output_error(error, result.renderer(), result.output_format(), stdout, stderr);

            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::process::ExitCode;

    use bray_compilation::{PackageSourceAuthority, WorkerBudget};
    use bray_diagnostics::DiagnosticKind;
    use bray_runtime_interface::{RuntimeAbiRole, RuntimeRoleSourceBinding};
    use bray_symbols::{PackageIdentity, PackageVersion, ProductIdentity, ProductKind};
    use bray_target::NativeTarget;
    use bray_testing::TemporaryFile;

    use super::{compilation_request, run_request, run_result, run_with_writers, write_run_result};
    use crate::{DriverCompilationConfiguration, DriverOptions, OutputFormat};

    #[test]
    fn compiler_request_runs_the_same_source_identity_check() {
        let file = TemporaryFile::write("main.bray", b"module app;\n");

        let arguments = vec![
            OsString::from("--expected-source-digest"),
            OsString::from(serde_json::to_string(&[0_u8; 32]).expect("fixture data must serialize")),
            OsString::from("check"),
            file.path().as_os_str().to_os_string(),
        ];

        let request = bray_tooling::encode_compiler_request(&arguments);

        let result = run_request(
            [
                OsString::from("brayc"),
                OsString::from(bray_tooling::COMPILER_REQUEST_ARGUMENT),
            ],
            request.as_slice(),
        );

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        bray_testing::assert_goal_state_diagnostic_kind(
            result.diagnostics(),
            DiagnosticKind::ProjectCommandSelectionInvalid,
        );
    }

    #[test]
    fn typed_driver_configuration_is_the_only_runtime_role_authority() {
        let file = TemporaryFile::write("main.bray", b"trusted internal module bray.runtime.bootstrap;\n");

        let package = PackageIdentity::try_new("bray_runtime_bootstrap")
            .unwrap_or_else(|| panic!("test package identity must be valid"));

        let product = ProductIdentity::try_new(package.clone(), "runtime")
            .unwrap_or_else(|| panic!("test product identity must be valid"));

        let binding = RuntimeRoleSourceBinding::try_new(
            RuntimeAbiRole::RuntimeInitialization,
            "bray.runtime.bootstrap.runtime_initialization",
        )
        .unwrap_or_else(|| panic!("test runtime binding must be valid"));

        let configuration = DriverCompilationConfiguration::new(
            product,
            package,
            PackageVersion::try_new("1.0.0").unwrap_or_else(|| panic!("test package version must be valid")),
            ProductKind::Library,
            NativeTarget::X86_64WindowsMsvc,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .with_runtime_roles(vec![binding.clone()]);

        let options = DriverOptions::new(
            WorkerBudget::serial(),
            OutputFormat::Text,
            configuration,
            None,
            Vec::new(),
            PackageSourceAuthority::Ordinary,
        );

        let request = compilation_request(&options, vec![file.path().to_path_buf()], false)
            .unwrap_or_else(|diagnostics| panic!("request must load: {diagnostics:?}"));

        assert_eq!(request.runtime_roles(), [binding]);
    }

    #[test]
    fn malformed_compiler_request_returns_structured_json() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let result = run_request(
            [
                OsString::from("brayc"),
                OsString::from(bray_tooling::COMPILER_REQUEST_ARGUMENT),
            ],
            &b"["[..],
        );

        let result = write_run_result(&result, &mut stdout, &mut stderr);

        let json: serde_json::Value = serde_json::from_slice(&stdout).expect("fixture data must deserialize");

        let rendered = serde_json::to_string(&json).expect("fixture data must serialize");

        assert_eq!(result, ExitCode::FAILURE);
        assert!(rendered.contains("compiler_request"));
        assert!(rendered.contains("unexpected_end"));
    }

    #[test]
    fn interface_publication_preserves_the_export_failure() {
        let package = PackageIdentity::try_new("app").expect("fixture package identity must be valid");

        let product =
            ProductIdentity::try_new(package.clone(), "library").expect("fixture product identity must be valid");

        let compilation =
            bray_compilation::Compilation::load(bray_compilation::CompilationRequest::new(package, Vec::new()))
                .expect("fixture input must load");

        let destination = TemporaryFile::write("output.brayi", b"unchanged");

        let diagnostics = super::publish_package_interface(
            &compilation,
            destination.path(),
            bray_diagnostics::DiagnosticId::new(0),
            &product,
        )
        .expect_err("failed interface publication must retain diagnostics");

        assert!(
            diagnostics
                .iter()
                .flat_map(|diagnostic| diagnostic.args())
                .any(|argument| matches!(
                    argument.value(),
                    bray_diagnostics::DiagnosticArgValue::EmissionFailure(
                        bray_diagnostics::DiagnosticEmissionFailure::PackageInterface(
                            bray_diagnostics::DiagnosticPackageInterfaceFailure::Unavailable
                        )
                    )
                )),
            "{diagnostics:?}"
        );

        assert_eq!(
            std::fs::read(destination.path()).expect("fixture contents must be readable"),
            b"unchanged"
        );
    }

    #[test]
    fn unwritable_package_artifacts_name_their_kind_and_path() {
        let directory = bray_testing::temporary_directory();
        let destination = directory.path().join("missing").join("output.brayimpl");

        let diagnostic = super::publish_artifact(
            bray_diagnostics::DiagnosticArtifactKind::PackageImplementation,
            &destination,
            b"payload",
            bray_diagnostics::DiagnosticId::new(0),
        )
        .expect_err("a destination without a parent directory must fail");

        let diagnostics = bray_diagnostics::DiagnosticBag::single(*diagnostic);

        bray_testing::assert_goal_state_diagnostic_kind(
            &diagnostics,
            bray_diagnostics::DiagnosticKind::PackageArtifactWriteFailed,
        );

        let rendered =
            bray_messages::DiagnosticRenderer::english().render(bray_testing::single_diagnostic(&diagnostics));

        assert!(
            rendered
                .message()
                .starts_with("could not write package implementation artifact "),
            "{}",
            rendered.message()
        );

        assert!(rendered.message().contains("output.brayimpl"), "{}", rendered.message());
    }

    #[test]
    fn check_emits_an_interface_with_a_nullable_pattern_contract() {
        let file = TemporaryFile::write(
            "main.bray",
            b"module app;\nfunc absent(pos value: u32?) requires(value matches none) {}\n",
        );

        let output = file.path().with_extension("brayi");

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("check"),
            OsString::from("--emit-interface"),
            output.as_os_str().to_os_string(),
            file.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{:?}", result.diagnostics());

        assert!(output.is_file());
        assert!(output.with_extension("brayimpl").is_file());
    }
    #[test]
    fn profiling_is_absent_unless_explicitly_requested() {
        let file = TemporaryFile::write("main.bray", b"module app;\n");

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("check"),
            file.path().as_os_str().to_os_string(),
        ]);

        assert!(result.profile().is_none());
    }

    #[test]
    fn expected_source_identity_rejects_different_loaded_inputs() {
        let file = TemporaryFile::write("main.bray", b"module app;\n");

        let expected = serde_json::to_string(&[0_u8; 32])
            .unwrap_or_else(|error| panic!("source identity should serialize: {error:?}"));

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("--expected-source-digest"),
            OsString::from(expected),
            OsString::from("check"),
            file.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        bray_testing::assert_goal_state_diagnostic_kind(
            result.diagnostics(),
            DiagnosticKind::ProjectCommandSelectionInvalid,
        );
    }

    #[test]
    fn summary_profiling_returns_aggregates_without_trace_events() {
        let file = TemporaryFile::write("main.bray", b"module app;\n");

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("--profile=summary"),
            OsString::from("check"),
            file.path().as_os_str().to_os_string(),
        ]);

        let profile = result.profile().unwrap_or_else(|| panic!("requested profile must be returned"));

        assert_eq!(profile.mode, bray_compilation::CompilationProfileMode::Summary);

        assert!(!profile.queries.is_empty());
        assert!(profile.events.is_empty());
    }

    #[test]
    fn trace_profiling_writes_a_versioned_machine_report_and_human_summary() {
        let file = TemporaryFile::write("main.bray", b"module app;\n");
        let report = TemporaryFile::write("profile.json", b"stale");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("--profile=trace"),
                OsString::from("--profile-output"),
                report.path().as_os_str().to_os_string(),
                OsString::from("check"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::SUCCESS);

        let bytes =
            std::fs::read(report.path()).unwrap_or_else(|error| panic!("profile report must be readable: {error:?}"));

        let profile: bray_compilation::CompilationProfileReport = serde_json::from_slice(&bytes)
            .unwrap_or_else(|error| panic!("profile report must match its schema: {error:?}"));

        assert_eq!(profile.schema_revision, bray_profile::COMPILATION_PROFILE_SCHEMA_REVISION);

        assert_eq!(profile.mode, bray_compilation::CompilationProfileMode::Trace);

        assert_eq!(profile.context.product.as_str(), "library");
        assert_eq!(bytes.iter().filter(|byte| **byte == b'\n').count(), 1);
        assert!(!profile.descriptors.operations.is_empty());
        assert!(!profile.descriptors.queries.is_empty());
        assert!(!profile.events.is_empty());
        assert!(profile.events.iter().any(|event| event.subject.is_some()));

        let stderr =
            String::from_utf8(stderr).unwrap_or_else(|error| panic!("profile summary must be UTF-8: {error:?}"));

        assert!(stderr.contains("Compiler profile:"));
        assert!(stderr.contains("Top operations by worker self time"));
        assert!(stderr.contains("Top queries by evaluation self time"));
        assert!(stderr.contains("Trace:"));
    }

    #[test]
    fn profile_output_failures_publish_structured_diagnostics() {
        let file = TemporaryFile::write("main.bray", b"module app;\n");

        let directory = bray_testing::temporary_directory();

        let report = directory.path().join("missing").join("profile.json");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("--format"),
                OsString::from("json"),
                OsString::from("--profile=summary"),
                OsString::from("--profile-output"),
                report.as_os_str().to_os_string(),
                OsString::from("check"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stderr.is_empty());

        let stdout: serde_json::Value =
            serde_json::from_slice(&stdout).unwrap_or_else(|error| panic!("JSON diagnostics should parse: {error:?}"));

        let diagnostic = &stdout["diagnostics"][0];

        let argument_names = diagnostic["args"]
            .as_array()
            .unwrap_or_else(|| panic!("diagnostic arguments must be an array"))
            .iter()
            .map(|argument| {
                argument["name"]
                    .as_str()
                    .unwrap_or_else(|| panic!("diagnostic argument name must be text"))
            })
            .collect::<Vec<_>>();

        assert_eq!(diagnostic["kind"], DiagnosticKind::CompilerProfileWriteFailed.as_str());

        assert_eq!(argument_names, ["project_command_failure"]);
        assert!(!report.exists());
    }

    #[test]
    fn run_result_carries_check_diagnostics() {
        let file = TemporaryFile::write("bad.bray", &[0xff]);

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("check"),
            file.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        assert_eq!(result.diagnostics().by_kind(DiagnosticKind::SourceInvalidUtf8).count(), 1);

        bray_testing::assert_goal_state_diagnostic_kind(result.diagnostics(), DiagnosticKind::SourceInvalidUtf8);
    }

    #[test]
    fn run_result_carries_invalid_worker_budget_diagnostics() {
        let result = run_result([
            OsString::from("brayc"),
            OsString::from("--format"),
            OsString::from("json"),
            OsString::from("--cpu-count"),
            OsString::from("0"),
            OsString::from("check"),
            OsString::from("main.bray"),
        ]);

        assert_eq!(result.exit_code(), ExitCode::FAILURE);
        assert_eq!(result.output_format(), OutputFormat::Json);

        assert_eq!(
            result.diagnostics().by_kind(DiagnosticKind::RequestInvalidWorkerBudget).count(),
            1
        );
    }

    #[test]
    fn run_result_carries_missing_source_input_diagnostics() {
        let result = run_result([OsString::from("brayc"), OsString::from("check")]);

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        assert_eq!(
            result.diagnostics().by_kind(DiagnosticKind::RequestMissingSourceInput).count(),
            1
        );
    }

    #[test]
    fn run_result_carries_file_read_diagnostics() {
        let directory = bray_testing::temporary_directory();
        let missing_path = directory.path().join("missing.bray");

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("check"),
            missing_path.as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        assert_eq!(result.diagnostics().by_kind(DiagnosticKind::SourceFileReadFailed).count(), 1);

        bray_testing::assert_goal_state_diagnostic_kind(result.diagnostics(), DiagnosticKind::SourceFileReadFailed);
    }

    #[test]
    fn check_runs_parser_and_carries_lexical_diagnostics() {
        let file = TemporaryFile::write("bad.bray", b"$");

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("check"),
            file.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        assert_eq!(result.diagnostics().by_kind(DiagnosticKind::LexicalInvalidCharacter).count(), 1);
    }

    #[test]
    fn inspect_source_does_not_run_lexing_or_parsing() {
        let file = TemporaryFile::write("bad.bray", b"$");

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("inspect"),
            OsString::from("source"),
            file.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::SUCCESS);
        assert!(result.diagnostics().is_empty());
        assert!(result.stdout().contains("$"));
    }

    #[test]
    fn run_writes_help_to_stdout() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers([OsString::from("brayc"), OsString::from("--help")], &mut stdout, &mut stderr);

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        assert!(stdout.contains("Compile and inspect explicitly selected Bray source files"));
        assert!(stdout.contains("\x1b[36mUsage:\x1b[0m"));
        assert!(stdout.contains("Usage:"));
        assert!(stdout.contains("check"));
        assert!(stdout.contains("--version"));
    }

    #[test]
    fn run_writes_subcommand_help_to_stdout() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("check"),
                OsString::from("--help"),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        assert!(stdout.contains("Usage:"));
        assert!(stdout.contains("FILE"));
    }

    #[test]
    fn run_writes_help_to_stdout_when_no_arguments_are_provided() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers([OsString::from("brayc")], &mut stdout, &mut stderr);

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());
        assert!(!stdout.is_empty());
    }

    #[test]
    fn run_writes_version_to_stdout() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code =
            run_with_writers([OsString::from("brayc"), OsString::from("--version")], &mut stdout, &mut stderr);

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        assert_eq!(stdout.trim(), format!("brayc {}", env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn run_writes_clap_errors_to_stderr() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code =
            run_with_writers([OsString::from("brayc"), OsString::from("--unknown")], &mut stdout, &mut stderr);

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stdout.is_empty());

        let stderr = match String::from_utf8(stderr) {
            Ok(stderr) => stderr,
            Err(error) => panic!("stderr should be UTF-8: {error:?}"),
        };

        assert!(stderr.contains("\x1b[31merror:\x1b[0m"));
    }

    #[test]
    fn run_writes_text_diagnostics_to_stderr() {
        let file = TemporaryFile::write("bad.bray", &[0xff]);

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("check"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stdout.is_empty());

        let stderr = match String::from_utf8(stderr) {
            Ok(stderr) => stderr,
            Err(error) => panic!("stderr should be UTF-8: {error:?}"),
        };

        assert!(stderr.contains("error E1002"));
        assert!(stderr.contains("file source input 0 at"));
        assert!(stderr.contains("contains invalid UTF-8 starting at byte offset 0"));
        assert!(!stderr.contains("source_invalid_utf8"));
    }

    #[test]
    fn run_writes_lexical_diagnostic_locations_as_source_line_columns() {
        let file = TemporaryFile::write("bad.bray", b"$");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("check"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stdout.is_empty());

        let stderr = match String::from_utf8(stderr) {
            Ok(stderr) => stderr,
            Err(error) => panic!("stderr should be UTF-8: {error:?}"),
        };

        assert!(stderr.contains("bad.bray:1:1"));
        assert!(!stderr.contains("source 0:0..1"));
    }

    #[test]
    fn run_recovers_lone_cr_as_a_line_break_for_later_diagnostics() {
        let file = TemporaryFile::write("bad.bray", b"b\rc\n/* open");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("check"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stdout.is_empty());

        let stderr = match String::from_utf8(stderr) {
            Ok(stderr) => stderr,
            Err(error) => panic!("stderr should be UTF-8: {error:?}"),
        };

        assert!(stderr.contains("bad.bray:1:2"));
        assert!(stderr.contains("bad.bray:3:1..3:7"));
        assert!(!stderr.contains("bad.bray:2:1..2:7"));
    }

    #[test]
    fn run_writes_json_diagnostics_to_stdout() {
        let file = TemporaryFile::write("bad.bray", &[0xff]);

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("--format"),
                OsString::from("json"),
                OsString::from("check"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        assert!(stdout.contains("\"code\": 1002"));
        assert!(stdout.contains("\"kind\": \"source_invalid_utf8\""));
        assert!(!stdout.contains("source input contains invalid UTF-8 at byte offset"));
    }

    #[test]
    fn run_writes_text_source_inspection_to_stdout() {
        let file = TemporaryFile::write("main.bray", b"module main\r\nfunc main() {}\n");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("inspect"),
                OsString::from("source"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        assert!(stdout.contains("kind: source_inspection"));
        assert!(stdout.contains("source_count: 1"));
        assert!(stdout.contains("source_id: 0"));
        assert!(stdout.contains("  origin_kind: file"));
        assert!(stdout.contains("  line_starts: [0, 13, 28]"));
        assert!(stdout.contains("module main\r\nfunc main() {}\n"));
    }

    #[test]
    fn run_writes_json_source_inspection_to_stdout() {
        let file = TemporaryFile::write("main.bray", b"module main\n");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("--format"),
                OsString::from("json"),
                OsString::from("inspect"),
                OsString::from("source"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        let output_json: serde_json::Value = match serde_json::from_str(&stdout) {
            Ok(value) => value,
            Err(error) => panic!("stdout should be source-inspection JSON: {error:?}"),
        };

        assert_eq!(output_json["kind"], "source_inspection");
        assert_eq!(output_json["source_count"], 1);
        assert_eq!(output_json["sources"][0]["origin"]["kind"], "file");
        assert_eq!(output_json["sources"][0]["byte_len"], 12);

        assert_eq!(output_json["sources"][0]["line_starts"], serde_json::json!([0, 12]));

        assert_eq!(output_json["sources"][0]["text"], "module main\n");
    }

    #[test]
    fn run_writes_text_token_inspection_to_stdout() {
        let file = TemporaryFile::write("tokens.bray", b"  func // tail\nmain");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("inspect"),
                OsString::from("tokens"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        assert!(stdout.contains("kind: token_inspection"));
        assert!(stdout.contains("source_count: 1"));
        assert!(stdout.contains("source_unit: file"));
        assert!(stdout.contains("func_keyword"));
        assert!(stdout.contains("\"func\""));
        assert!(stdout.contains("leading=whitespace_trivia"));
        assert!(stdout.contains("line_comment_trivia"));
        assert!(stdout.contains("diagnostics:\n    none"));
    }

    #[test]
    fn run_writes_json_token_inspection_to_stdout() {
        let first = TemporaryFile::write("first.bray", b"func\n");
        let second = TemporaryFile::write("second.bray", b"$");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("--format"),
                OsString::from("json"),
                OsString::from("inspect"),
                OsString::from("tokens"),
                first.path().as_os_str().to_os_string(),
                second.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        let output_json: serde_json::Value = match serde_json::from_str(&stdout) {
            Ok(value) => value,
            Err(error) => panic!("stdout should be token-inspection JSON: {error:?}"),
        };

        assert_eq!(output_json["kind"], "token_inspection");
        assert_eq!(output_json["source_count"], 2);
        assert_eq!(output_json["has_errors"], true);

        assert_eq!(output_json["sources"][0]["tokens"][0]["kind"], "func_keyword");

        assert_eq!(output_json["sources"][1]["tokens"][0]["kind"], "invalid_token");

        assert_eq!(output_json["sources"][1]["diagnostics"][0]["kind"], "lexical_invalid_character");

        assert_eq!(output_json["sources"][1]["diagnostics"][0]["code"], 2001);
    }

    #[test]
    fn run_writes_text_syntax_inspection_to_stdout() {
        let file = TemporaryFile::write("syntax.bray", b"module main\n");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("inspect"),
                OsString::from("syntax"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        assert!(stdout.contains("kind: syntax_inspection"));
        assert!(stdout.contains("source_count: 1"));
        assert!(stdout.contains("source_unit: file"));
        assert!(stdout.contains("└─ source_unit"));
        assert!(stdout.contains("├─ module_keyword"));
        assert!(stdout.contains("semicolon_token"));
        assert!(stdout.contains("[missing]"));
    }

    #[test]
    fn run_writes_json_syntax_inspection_to_stdout() {
        let file = TemporaryFile::write("syntax.bray", b"module main;\n");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("--format"),
                OsString::from("json"),
                OsString::from("inspect"),
                OsString::from("syntax"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        let output_json: serde_json::Value = match serde_json::from_str(&stdout) {
            Ok(value) => value,
            Err(error) => panic!("stdout should be syntax-inspection JSON: {error:?}"),
        };

        assert_eq!(output_json["kind"], "syntax_inspection");
        assert_eq!(output_json["source_count"], 1);
        assert_eq!(output_json["has_errors"], false);
        assert_eq!(output_json["sources"][0]["tree"]["kind"], "source_unit");
    }

    #[test]
    fn run_writes_text_declaration_inspection_to_stdout() {
        let file = TemporaryFile::write(
            "declarations.bray",
            b"module app\n{\n    struct point\n    {\n        x: i32;\n    }\n}\n",
        );

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("inspect"),
                OsString::from("declarations"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        assert!(stdout.contains("kind: declaration_inspection"));
        assert!(stdout.contains("module app [container:"));
        assert!(stdout.contains("module_contribution"));
        assert!(stdout.contains("struct point"));
        assert!(stdout.contains("struct_field x"));
    }

    #[test]
    fn run_writes_json_declaration_inspection_to_stdout() {
        let file = TemporaryFile::write("declarations.bray", b"module app;\n");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("--format"),
                OsString::from("json"),
                OsString::from("inspect"),
                OsString::from("declarations"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        let output_json: serde_json::Value = match serde_json::from_str(&stdout) {
            Ok(value) => value,
            Err(error) => panic!("stdout should be declaration-inspection JSON: {error:?}"),
        };

        assert_eq!(output_json["kind"], "declaration_inspection");
        assert_eq!(output_json["module_part_count"], 1);
        assert_eq!(output_json["root"]["modules"][0]["module_path"], "app");
    }

    #[test]
    fn run_writes_text_symbol_inspection_to_stdout() {
        let file = TemporaryFile::write(
            "symbols.bray",
            b"module app\n{\n    struct point\n    {\n        x: i32;\n    }\n}\n",
        );

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("inspect"),
                OsString::from("symbols"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        assert!(stdout.contains("kind: symbol_inspection"));
        assert!(stdout.contains("package command.line"));
        assert!(stdout.contains("module app"));
        assert!(stdout.contains("struct point"));
        assert!(stdout.contains("fields"));
        assert!(stdout.contains("struct_field x"));
    }

    #[test]
    fn run_writes_json_symbol_inspection_to_stdout() {
        let file = TemporaryFile::write("symbols.bray", b"module app;\n");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("--format"),
                OsString::from("json"),
                OsString::from("inspect"),
                OsString::from("symbols"),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());

        let stdout = match String::from_utf8(stdout) {
            Ok(stdout) => stdout,
            Err(error) => panic!("stdout should be UTF-8: {error:?}"),
        };

        let output_json: serde_json::Value = match serde_json::from_str(&stdout) {
            Ok(value) => value,
            Err(error) => panic!("stdout should be symbol-inspection JSON: {error:?}"),
        };

        assert_eq!(output_json["kind"], "symbol_inspection");
        assert_eq!(output_json["has_errors"], false);
        assert!(output_json["symbol_count"].as_u64().is_some());
    }

    #[test]
    fn symbol_inspection_is_deterministic_across_worker_budgets() {
        let file = TemporaryFile::write(
            "symbols.bray",
            b"module app\n{\n    const first: i32 = 1;\n    const second: i32 = 2;\n}\n",
        );

        let serial = run_result([
            OsString::from("brayc"),
            OsString::from("--cpu-count"),
            OsString::from("1"),
            OsString::from("inspect"),
            OsString::from("symbols"),
            file.path().as_os_str().to_os_string(),
        ]);

        let parallel = run_result([
            OsString::from("brayc"),
            OsString::from("--cpu-count"),
            OsString::from("4"),
            OsString::from("inspect"),
            OsString::from("symbols"),
            file.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(serial.exit_code(), ExitCode::SUCCESS);
        assert_eq!(parallel.exit_code(), ExitCode::SUCCESS);
        assert_eq!(serial.stdout(), parallel.stdout());
    }

    #[test]
    fn run_writes_source_wide_json_bound_inspection_to_stdout() {
        let source = concat!(
            "module app;\n",
            "\n",
            "func main(value: i32) -> i32\n",
            "{\n",
            "    let result: i32 = value;\n",
            "\n",
            "    result;\n",
            "}\n",
        );

        let file = TemporaryFile::write("bound.bray", source.as_bytes());

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("--format"),
            OsString::from("json"),
            OsString::from("inspect"),
            OsString::from("bound"),
            file.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::SUCCESS);

        let output_json: serde_json::Value = match serde_json::from_str(result.stdout()) {
            Ok(value) => value,
            Err(error) => panic!("stdout should be bound-inspection JSON: {error:?}"),
        };

        assert_eq!(output_json["kind"], "bound_inspection");

        assert_eq!(output_json["units"][0]["unit_kind"], "callable_body");

        assert_eq!(output_json["units"][0]["root"]["node_kind"], "callable_body");
    }

    #[test]
    fn bound_inspection_is_deterministic_across_worker_budgets() {
        let source = concat!(
            "module app;\n",
            "\n",
            "func main(value: i32) -> i32\n",
            "{\n",
            "    value;\n",
            "}\n",
        );

        let file = TemporaryFile::write("bound.bray", source.as_bytes());

        let offset = source
            .find("value;")
            .unwrap_or_else(|| panic!("test source must contain selected expression"))
            .to_string();

        let inspect = |cpu_count: &str| {
            run_result([
                OsString::from("brayc"),
                OsString::from("--cpu-count"),
                OsString::from(cpu_count),
                OsString::from("inspect"),
                OsString::from("bound"),
                OsString::from("--offset"),
                OsString::from(&offset),
                file.path().as_os_str().to_os_string(),
            ])
        };

        let serial = inspect("1");
        let parallel = inspect("4");

        assert_eq!(serial.exit_code(), ExitCode::SUCCESS);
        assert_eq!(parallel.exit_code(), ExitCode::SUCCESS);
        assert_eq!(serial.stdout(), parallel.stdout());
    }

    #[test]
    fn run_writes_lowered_and_mir_inspections() {
        let source = concat!("module app;\n", "\n", "func main() -> i32\n", "{\n", "    return 1;\n", "}\n",);

        let file = TemporaryFile::write("main.bray", source.as_bytes());

        let lowered = run_result([
            OsString::from("brayc"),
            OsString::from("--format"),
            OsString::from("json"),
            OsString::from("inspect"),
            OsString::from("lowered"),
            file.path().as_os_str().to_os_string(),
        ]);

        let mir = run_result([
            OsString::from("brayc"),
            OsString::from("inspect"),
            OsString::from("mir"),
            file.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(lowered.exit_code(), ExitCode::SUCCESS);

        assert!(lowered.stdout().contains("\"kind\": \"lowered_inspection\""));

        assert!(lowered.stdout().contains("\"blocks\""));

        assert_eq!(mir.exit_code(), ExitCode::SUCCESS);
        assert!(mir.stdout().contains("mir synchronous unit"));
        assert!(mir.stdout().contains("bb0 entry:"));
    }

    #[test]
    fn lowered_and_mir_inspections_are_deterministic_across_worker_budgets() {
        let source = concat!("module app;\n", "\n", "func main() -> i32\n", "{\n", "    return 1;\n", "}\n",);

        let file = TemporaryFile::write("main.bray", source.as_bytes());

        for command in ["lowered", "mir"] {
            let inspect = |cpu_count: &str| {
                run_result([
                    OsString::from("brayc"),
                    OsString::from("--cpu-count"),
                    OsString::from(cpu_count),
                    OsString::from("inspect"),
                    OsString::from(command),
                    file.path().as_os_str().to_os_string(),
                ])
            };

            let serial = inspect("1");
            let parallel = inspect("4");

            assert_eq!(serial.exit_code(), ExitCode::SUCCESS, "{command}");
            assert_eq!(parallel.exit_code(), ExitCode::SUCCESS, "{command}");
            assert_eq!(serial.stdout(), parallel.stdout(), "{command}");
        }
    }

    #[test]
    fn inspection_report_files_exactly_mirror_stdout_for_text_and_json() {
        let file = TemporaryFile::write("main.bray", b"module app;\n");
        let text_report = TemporaryFile::write("report.txt", b"stale");
        let json_report = TemporaryFile::write("report.json", b"stale");

        for (format, report) in [("text", &text_report), ("json", &json_report)] {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();

            let exit_code = run_with_writers(
                [
                    OsString::from("brayc"),
                    OsString::from("--format"),
                    OsString::from(format),
                    OsString::from("inspect"),
                    OsString::from("source"),
                    OsString::from("--output-file"),
                    report.path().as_os_str().to_os_string(),
                    file.path().as_os_str().to_os_string(),
                ],
                &mut stdout,
                &mut stderr,
            );

            let report_bytes = std::fs::read(report.path())
                .unwrap_or_else(|error| panic!("inspection report should be readable: {error:?}"));

            assert_eq!(exit_code, ExitCode::SUCCESS);
            assert_eq!(report_bytes, stdout);
            assert!(stderr.is_empty());
        }
    }

    #[test]
    fn inspection_report_file_failures_fail_without_publishing_stdout() {
        let file = TemporaryFile::write("main.bray", b"module app;\n");

        let directory = bray_testing::temporary_directory();

        let report = directory.path().join("missing").join("report.txt");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("inspect"),
                OsString::from("source"),
                OsString::from("--output-file"),
                report.as_os_str().to_os_string(),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stdout.is_empty());

        assert!(String::from_utf8_lossy(&stderr).contains("could not write the compiler inspection report at"));

        assert!(!report.exists());
    }

    #[test]
    fn inspection_report_file_failures_publish_structured_json_diagnostics() {
        let file = TemporaryFile::write("main.bray", b"module app;\n");

        let directory = bray_testing::temporary_directory();

        let report = directory.path().join("missing").join("report.json");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_writers(
            [
                OsString::from("brayc"),
                OsString::from("--format"),
                OsString::from("json"),
                OsString::from("inspect"),
                OsString::from("source"),
                OsString::from("--output-file"),
                report.as_os_str().to_os_string(),
                file.path().as_os_str().to_os_string(),
            ],
            &mut stdout,
            &mut stderr,
        );

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stderr.is_empty());

        let stdout =
            String::from_utf8(stdout).unwrap_or_else(|error| panic!("JSON diagnostics should be UTF-8: {error:?}"));

        assert!(stdout.contains(DiagnosticKind::InspectionReportWriteFailed.as_str()));

        assert!(!report.exists());
    }
}
