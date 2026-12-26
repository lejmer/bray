use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use bray_compilation::ProductEmissionInputs;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticEmissionFailure, DiagnosticIoErrorKind, DiagnosticKind,
    DiagnosticProjectCommandFailure, DiagnosticProjectOperation, SeverityKind,
};
use bray_emitter::{
    ArtifactKind, ArtifactRequirement, EmissionRequest, EmissionStatus, ProductBuildIdentity, ProductBuildIdentityPart,
    ReplacementPolicy, RequestedArtifact, RequestedArtifactDestination,
};
use bray_linker::NativeExternalToolHost;
use bray_symbols::{ProductIdentity, ProductKind};
use bray_target::{TargetIdentity, TargetOutputDescription, TargetOutputKind};
use bray_tooling::{OutputFormat, exit_code_from_diagnostics, load_llvm_compilation, native_linker};

use super::execute::{DriverRunResult, compilation_request, driver_result_from_compilation};
use super::runtime::{join_runtime_resolution, spawn_runtime_resolution};
use crate::command::{DriverBackend, DriverOptions, DriverProductConfiguration, DriverRuntimeSelection};

/// Stages an orchestrator can report while building one product.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BuildPhase {
    /// Collect source and semantic diagnostics.
    Checking,
    /// Resolve the native product and its required source units.
    Planning,
    /// Prepare the package interface requested by the product.
    ExportingInterface,
    /// Generate and publish the requested artifacts.
    Emitting,
}

/// Runs one typed build request through the compiler driver's normal planning and emission path.
///
/// This entry point is for toolchain-owned orchestrators that already hold validated driver
/// configuration and source paths. The callback receives each stage before it starts.
/// Ordinary command-line builds continue through [`crate::run`].
pub fn run_build_request(
    options: &DriverOptions,
    configuration: DriverProductConfiguration,
    files: Vec<PathBuf>,
    on_phase: impl Fn(BuildPhase),
) -> DriverRunResult {
    let output_format = options.output_format();
    let compilation_configuration = options.compilation();
    let build_target = compilation_configuration.target();
    let native_target = build_target.native();
    let selected_target = bray_compilation::SelectedTarget::for_native(build_target);
    let product = compilation_configuration.product().clone();
    let product_kind = compilation_configuration.product_kind();
    let artifacts = required_artifacts(product_kind, native_target, &configuration);

    let export_interface = artifacts.iter().any(|kind| {
        matches!(
            kind,
            TargetOutputKind::PackageInterface
                | TargetOutputKind::PackageImplementation
                | TargetOutputKind::PackageNativeImplementation
        )
    });

    let linked = artifacts.iter().any(|artifact| is_linked(*artifact));
    let build = native_build_configuration(configuration.build(), linked);

    let requires_codegen = requires_codegen(&artifacts);
    let requires_generation = linked || requires_codegen;

    let request = match compilation_request(options, files, export_interface) {
        Ok(request) => request,
        Err(diagnostics) => {
            let exit_code = exit_code_from_diagnostics(&diagnostics);

            return DriverRunResult::new(exit_code, diagnostics, output_format);
        }
    };

    let runtime =
        requires_generation.then(|| spawn_runtime_resolution(configuration.runtime(), &selected_target, product_kind));

    let compilation = match configuration.backend() {
        DriverBackend::Llvm => load_llvm_compilation(request),
    };

    let compilation = match compilation {
        Ok(compilation) => compilation,
        Err(error) => {
            let diagnostics = DiagnosticBag::single(error.diagnostic(selected_target.profile().identity()));

            // A runtime problem comes first, as it does for front-end errors.
            let diagnostics = match join_runtime_resolution(runtime) {
                Ok(_) => diagnostics,
                Err(runtime) => runtime.merged(&diagnostics),
            };

            return DriverRunResult::new(ExitCode::FAILURE, diagnostics, output_format);
        }
    };

    // The front end runs before the join so the runtime load overlaps it.
    let front_end_failed = compilation.source_diagnostics().has_errors()
        || compilation.syntax_tree_result().diagnostics().has_errors()
        || compilation.imported_diagnostics().has_errors();

    let runtime = join_runtime_resolution(runtime);

    if front_end_failed && let Some(diagnostics) = front_end_errors(&compilation, runtime.as_ref().err()) {
        return driver_result_from_compilation(compilation, diagnostics, output_format, ExitCode::FAILURE);
    }

    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(diagnostics) => {
            return DriverRunResult::new(ExitCode::FAILURE, diagnostics, output_format);
        }
    };

    let linker = if linked || artifacts.contains(&TargetOutputKind::PackageNativeImplementation) {
        // The driver retains its selections while the linker owns its independent output path.
        match native_linker(
            native_target,
            configuration.linker_map_output().cloned(),
            configuration.output_root(),
            Arc::new(NativeExternalToolHost::default()),
        ) {
            Ok(linker) => Some(linker),
            Err(error) => {
                let diagnostics = compilation
                    .check_diagnostics()
                    .merged(&DiagnosticBag::single(error.diagnostic(selected_target.profile().identity())));

                return driver_result_from_compilation(compilation, diagnostics, output_format, ExitCode::FAILURE);
            }
        }
    } else {
        None
    };

    // The check uses all threads. Planning follows calls, so without the check it would compute one body at a time.
    on_phase(BuildPhase::Checking);

    let diagnostics = compilation.check_diagnostics();

    if diagnostics.has_errors() {
        // The driver result owns diagnostics after consuming the profiled compilation.
        let diagnostics = diagnostics.clone();

        return driver_result_from_compilation(compilation, diagnostics, output_format, ExitCode::FAILURE);
    }

    let native = if requires_generation {
        on_phase(BuildPhase::Planning);

        let plan = compilation.native_product_plan(
            product.clone(),
            build,
            runtime,
            configuration.required_capabilities().iter().copied(),
            linker.as_ref().map(|linker| {
                let kind = if artifacts.contains(&TargetOutputKind::SharedLibrary) {
                    bray_linker::LinkedProductKind::SharedLibrary
                } else if product_kind == ProductKind::Library {
                    bray_linker::LinkedProductKind::StaticLibrary
                } else {
                    bray_linker::LinkedProductKind::Executable
                };

                (linker.linker(), kind)
            }),
        );

        match plan {
            Ok(plan) => Some(plan),
            Err(error) => {
                return native_product_failure_result(
                    compilation,
                    output_format,
                    &product,
                    selected_target.profile().identity(),
                    &error,
                );
            }
        }
    } else {
        None
    };

    if export_interface {
        on_phase(BuildPhase::ExportingInterface);

        // Publication reports a failure of the export.
        let _ = compilation.package_interface_export_bundle();
    }

    let test_catalog = if configuration.publishes_test_catalog() {
        match encode_test_catalog(&compilation, &product, selected_target.profile().identity()) {
            Ok(catalog) => Some(catalog),
            Err(error) => {
                let diagnostics = match error {
                    TestCatalogPublicationError::Cancelled => DiagnosticBag::new(),
                    TestCatalogPublicationError::Diagnostic(diagnostic) => DiagnosticBag::single(*diagnostic),
                };

                return driver_result_from_compilation(compilation, diagnostics, output_format, ExitCode::FAILURE);
            }
        }
    } else {
        None
    };

    let target_outputs = target_outputs(native_target, &artifacts, &configuration);

    let request = emission_request(
        product.clone(),
        product_kind,
        &selected_target,
        &artifacts,
        &configuration,
        native.as_ref().and_then(|native| native.executable_host().cloned()),
    );

    let mut inputs = ProductEmissionInputs::new(&target_outputs);

    if let Some(test_catalog) = test_catalog.as_deref() {
        inputs = inputs.with_test_catalog(test_catalog);
    }

    let validate_publication = || match configuration.build_identity() {
        Some(identity) => verify_reusable_build_environment(options, &configuration, identity),
        None => Ok(()),
    };

    if configuration.build_identity().is_some() {
        inputs = inputs.with_publication_validation(&validate_publication);
    }

    match (native.as_ref(), linker.as_ref()) {
        (Some(native), Some(linker)) => {
            inputs = inputs.with_native_product(native, linker.linker());
        }
        (Some(native), None) => {
            inputs = inputs.with_native_codegen(native);
        }
        (None, _) => {}
    }

    on_phase(BuildPhase::Emitting);

    let outcome = compilation.emit_product(request, inputs);

    emission_result(compilation, outcome, output_format)
}

/// Collects front-end errors, with any runtime problem first, so a broken toolchain shows
/// every missing part at once.
fn front_end_errors(
    compilation: &bray_compilation::Compilation,
    runtime: Option<&DiagnosticBag>,
) -> Option<DiagnosticBag> {
    let diagnostics = compilation.check_diagnostics();

    if !diagnostics.has_errors() {
        return None;
    }

    Some(match runtime {
        Some(runtime) => runtime.merged(diagnostics),
        None => diagnostics.clone(),
    })
}

fn emission_result(
    compilation: bray_compilation::Compilation,
    outcome: Result<bray_emitter::EmissionOutcome, bray_compilation::ProductEmissionError>,
    output_format: OutputFormat,
) -> DriverRunResult {
    match outcome {
        Ok(outcome) => {
            let diagnostics = outcome.diagnostics().clone();

            let published_artifacts = outcome
                .generation()
                .map(|generation| {
                    outcome
                        .artifacts()
                        .artifacts()
                        .iter()
                        .filter_map(|artifact| generation.published_artifact_path(artifact.id()))
                        .collect()
                })
                .unwrap_or_default();

            let exit_code = match outcome.status() {
                EmissionStatus::Complete => exit_code_from_diagnostics(&diagnostics),
                EmissionStatus::Failed(_) | EmissionStatus::Cancelled => ExitCode::FAILURE,
            };

            driver_result_from_compilation(compilation, diagnostics, output_format, exit_code)
                .with_published_artifacts(published_artifacts)
        }
        Err(error) => {
            driver_result_from_compilation(compilation, error.diagnostics().clone(), output_format, ExitCode::FAILURE)
        }
    }
}

fn encode_test_catalog(
    compilation: &bray_compilation::Compilation,
    product: &ProductIdentity,
    target: &TargetIdentity,
) -> Result<Vec<u8>, TestCatalogPublicationError> {
    let discovery = compilation.test_discovery(product.clone()).map_err(|error| match error {
        bray_compilation::FactQueryError::Cancelled => TestCatalogPublicationError::Cancelled,
        error => TestCatalogPublicationError::Diagnostic(Box::new(test_discovery_failure(error, product, target))),
    })?;

    let (bytes, _) = bray_test_protocol::encode_test_catalog(discovery.value().catalog()).map_err(|error| {
        TestCatalogPublicationError::Diagnostic(Box::new(test_catalog_failure(error, product, target)))
    })?;

    Ok(bytes)
}

enum TestCatalogPublicationError {
    Cancelled,
    Diagnostic(Box<Diagnostic>),
}

fn test_discovery_failure(
    error: bray_compilation::FactQueryError,
    product: &ProductIdentity,
    target: &TargetIdentity,
) -> Diagnostic {
    Diagnostic::new(DiagnosticKind::EmissionFailed, SeverityKind::Error)
        .with_arg(DiagnosticArg::actual_product_identity(bray_diagnostics::DiagnosticName::of(
            &product,
        )))
        .with_arg(DiagnosticArg::target_triple(bray_diagnostics::DiagnosticName::of(target)))
        .with_arg(DiagnosticArg::emission_failure(DiagnosticEmissionFailure::Evaluation(
            error.diagnostic_evaluation_failure(),
        )))
}

fn test_catalog_failure(
    error: bray_test_protocol::TestProtocolError,
    product: &ProductIdentity,
    target: &TargetIdentity,
) -> Diagnostic {
    let bray_test_protocol::TestProtocolError::ResourceLimit(limit) = error else {
        panic!("checked test catalog encoding failed: product={product}, cause={error:?}")
    };

    Diagnostic::new(DiagnosticKind::EmissionFailed, SeverityKind::Error)
        .with_arg(DiagnosticArg::actual_product_identity(bray_diagnostics::DiagnosticName::of(
            &product,
        )))
        .with_arg(DiagnosticArg::target_triple(bray_diagnostics::DiagnosticName::of(target)))
        .with_arg(DiagnosticArg::emission_failure(
            DiagnosticEmissionFailure::TestCatalogCapacityExceeded(limit),
        ))
}

fn required_artifacts(
    product_kind: ProductKind,
    target: bray_target::NativeTarget,
    configuration: &DriverProductConfiguration,
) -> Vec<TargetOutputKind> {
    let mut artifacts = if configuration.artifacts().is_empty() {
        match product_kind {
            ProductKind::Library => vec![
                TargetOutputKind::PackageInterface,
                TargetOutputKind::PackageImplementation,
                TargetOutputKind::StaticLibrary,
            ],
            ProductKind::Executable | ProductKind::Test => vec![TargetOutputKind::Executable],
        }
    } else {
        configuration.artifacts().to_vec()
    };

    let needs_debug_companion = configuration.build().requires_linked_debug_companion(target.object_format())
        && artifacts
            .iter()
            .any(|artifact| matches!(artifact, TargetOutputKind::Executable | TargetOutputKind::SharedLibrary));

    if needs_debug_companion && !artifacts.contains(&TargetOutputKind::LinkedCompanion) {
        artifacts.push(TargetOutputKind::LinkedCompanion);
    }

    if configuration.publishes_test_catalog() && !artifacts.contains(&TargetOutputKind::TestCatalog) {
        artifacts.push(TargetOutputKind::TestCatalog);
    }

    artifacts
}

fn requires_codegen(artifacts: &[TargetOutputKind]) -> bool {
    artifacts
        .iter()
        .copied()
        .map(ArtifactKind::from)
        .any(|artifact| artifact.backend_kind().is_some() || artifact == ArtifactKind::PackageNativeImplementation)
}

const fn is_linked(artifact: TargetOutputKind) -> bool {
    matches!(
        artifact,
        TargetOutputKind::Executable
            | TargetOutputKind::StaticLibrary
            | TargetOutputKind::SharedLibrary
            | TargetOutputKind::LinkedCompanion
    )
}

const fn native_build_configuration(
    selected: bray_compilation::BuildConfiguration,
    linked: bool,
) -> bray_compilation::BuildConfiguration {
    match (selected, linked) {
        (bray_compilation::BuildConfiguration::Release, false) => bray_compilation::BuildConfiguration::ObjectRelease,
        _ => selected,
    }
}

fn target_outputs(
    target: bray_target::NativeTarget,
    artifacts: &[TargetOutputKind],
    configuration: &DriverProductConfiguration,
) -> TargetOutputDescription {
    let inspections = configuration
        .inspections()
        .iter()
        .map(|inspection| inspection.target_output_kind());

    TargetOutputDescription::for_native(target, artifacts.iter().copied().chain(inspections))
}

fn emission_request(
    product: ProductIdentity,
    product_kind: ProductKind,
    selected: &bray_compilation::SelectedTarget,
    artifacts: &[TargetOutputKind],
    configuration: &DriverProductConfiguration,
    executable_host: Option<bray_runtime_interface::ExecutableHostContract>,
) -> EmissionRequest {
    let required = artifacts
        .iter()
        .copied()
        .map(|artifact| RequestedArtifact::new(ArtifactKind::from(artifact), ArtifactRequirement::Required));

    let inspections = configuration.inspections().iter().copied().map(|artifact| {
        RequestedArtifact::new(ArtifactKind::from(artifact.target_output_kind()), ArtifactRequirement::Optional)
    });

    let destination = configuration.managed_output_directory().map_or_else(
        || bray_emitter::ManagedFilesystemDestination::at_root(configuration.output_root()),
        |directory| bray_emitter::ManagedFilesystemDestination::new(configuration.output_root(), directory.clone()),
    );

    let request = EmissionRequest::try_new(
        product,
        product_kind,
        executable_host,
        selected.profile().identity().clone(),
        RequestedArtifactDestination::FilesystemDirectory(destination),
        required.chain(inspections),
        ReplacementPolicy::ReplaceExisting,
    )
    .unwrap_or_else(|error| panic!("validated build emission request must be valid: {error:?}"))
    .with_storage_profile(configuration.build().as_str());

    let request = match selected.build_target() {
        Some(target) => request.with_storage_cpu(target.cpu()),
        None => request,
    };

    match configuration.build_identity().cloned() {
        Some(identity) => request.with_build_identity(identity),
        None => request,
    }
}

fn verify_reusable_build_environment(
    options: &DriverOptions,
    configuration: &DriverProductConfiguration,
    expected: &ProductBuildIdentity,
) -> Result<(), DiagnosticBag> {
    let compiler_path =
        std::env::current_exe().map_err(|error| reusable_identity_io_diagnostics(PathBuf::from("brayc"), error))?;

    let compiler = bray_emitter::path_digest(&compiler_path).map_err(reusable_identity_digest_diagnostics)?;

    if compiler != expected.compiler() {
        return Err(reusable_identity_mismatch_diagnostics(
            options,
            ProductBuildIdentityPart::Compiler,
        ));
    }

    let Some(standard_library_root) = options
        .standard_library_root()
        .map(bray_standard_library::StandardLibraryRoot::path)
    else {
        return Err(reusable_identity_mismatch_diagnostics(
            options,
            ProductBuildIdentityPart::StandardLibrary,
        ));
    };

    let standard_library =
        bray_emitter::build_input_path_digest(standard_library_root).map_err(reusable_identity_digest_diagnostics)?;

    let Some(toolchain_root) = standard_library_root.parent() else {
        return Err(DiagnosticBag::single(
            DiagnosticProjectCommandFailure::MissingParent {
                operation: DiagnosticProjectOperation::ReusableBuildIdentity,
                path: standard_library_root.to_path_buf(),
            }
            .diagnostic(),
        ));
    };

    let toolchain =
        bray_emitter::toolchain_path_digest(toolchain_root).map_err(reusable_identity_digest_diagnostics)?;

    if toolchain != expected.toolchain() {
        return Err(reusable_identity_mismatch_diagnostics(
            options,
            ProductBuildIdentityPart::Toolchain,
        ));
    }

    if standard_library != expected.standard_library() {
        return Err(reusable_identity_mismatch_diagnostics(
            options,
            ProductBuildIdentityPart::StandardLibrary,
        ));
    }

    let Some(DriverRuntimeSelection::Artifact(runtime_metadata)) = configuration.runtime() else {
        return Err(reusable_identity_mismatch_diagnostics(
            options,
            ProductBuildIdentityPart::Runtime,
        ));
    };

    let runtime_root = runtime_metadata.parent().unwrap_or(runtime_metadata);

    let runtime = bray_emitter::build_input_path_digest(runtime_root).map_err(reusable_identity_digest_diagnostics)?;

    if runtime != expected.runtime() {
        return Err(reusable_identity_mismatch_diagnostics(
            options,
            ProductBuildIdentityPart::Runtime,
        ));
    }

    let protocol = bray_test_protocol::protocol_version();

    if protocol != expected.catalog_protocol() {
        return Err(reusable_identity_mismatch_diagnostics(
            options,
            ProductBuildIdentityPart::CatalogProtocol,
        ));
    }

    if protocol != expected.runner_protocol() {
        return Err(reusable_identity_mismatch_diagnostics(
            options,
            ProductBuildIdentityPart::RunnerProtocol,
        ));
    }

    Ok(())
}

fn reusable_identity_io_diagnostics(path: PathBuf, error: std::io::Error) -> DiagnosticBag {
    DiagnosticBag::single(
        DiagnosticProjectCommandFailure::Io {
            operation: DiagnosticProjectOperation::ReusableBuildIdentity,
            path,
            error: DiagnosticIoErrorKind::from(error.kind()),
        }
        .diagnostic(),
    )
}

fn reusable_identity_digest_diagnostics(error: bray_emitter::BuildInputDigestError) -> DiagnosticBag {
    let (path, cause) = error.into_parts();

    reusable_identity_io_diagnostics(path, cause)
}

fn reusable_identity_mismatch_diagnostics(options: &DriverOptions, part: ProductBuildIdentityPart) -> DiagnosticBag {
    bray_tooling::reusable_build_identity_mismatch_diagnostics(options.compilation().product(), part)
}

fn native_product_failure_result(
    compilation: bray_compilation::Compilation,
    output_format: OutputFormat,
    product: &ProductIdentity,
    target: &TargetIdentity,
    error: &bray_compilation::NativeProductPlanningError,
) -> DriverRunResult {
    let diagnostics = match error {
        error if let Some(diagnostics) = error.diagnostics() => compilation.check_diagnostics().merged(diagnostics),
        error if error.is_cancelled() => compilation.check_diagnostics().clone(),
        error => compilation.check_diagnostics().merged(
            &error
                .diagnostic(product, target)
                .unwrap_or_else(|| panic!("non-cancelled native product failure must publish an exact diagnostic")),
        ),
    };

    driver_result_from_compilation(compilation, diagnostics, output_format, ExitCode::FAILURE)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::process::ExitCode;

    use bray_diagnostics::{DiagnosticArgValue, DiagnosticEmissionFailure, DiagnosticKind};
    use bray_emitter::{ArtifactKind, ArtifactRequirement};
    use bray_symbols::ProductKind;
    use bray_testing::TemporaryFile;

    use super::{emission_request, required_artifacts, test_catalog_failure};
    use crate::command::{DriverBackend, DriverInspectionArtifact, DriverProductConfiguration};
    use crate::run::run_result;

    #[test]
    fn test_catalog_protocol_failures_keep_their_exact_category() {
        let package = bray_symbols::PackageIdentity::try_new("example")
            .unwrap_or_else(|| panic!("test package identity must be valid"));

        let product = bray_symbols::ProductIdentity::try_new(package, "test")
            .unwrap_or_else(|| panic!("test product identity must be valid"));

        let limit = bray_diagnostics::DiagnosticTestProtocolLimitExceeded {
            context: bray_diagnostics::DiagnosticTestProtocolContext::CatalogEntry { index: 3 },
            limit: bray_diagnostics::DiagnosticTestProtocolLimit::Bytes(
                bray_diagnostics::DiagnosticTestProtocolField::TestName,
            ),
            actual: 2_000_000,
            maximum: 1_048_576,
        };

        let diagnostic = test_catalog_failure(
            bray_test_protocol::TestProtocolError::ResourceLimit(limit),
            &product,
            &bray_target::TargetIdentity::try_new("x86_64-pc-windows-msvc").expect("fixture target identity"),
        );

        let failure = diagnostic
            .args()
            .iter()
            .find_map(|argument| match argument.value() {
                DiagnosticArgValue::EmissionFailure(failure) => Some(failure),
                _ => None,
            })
            .unwrap_or_else(|| panic!("test-catalog failure must retain emission context"));

        assert_eq!(failure, &DiagnosticEmissionFailure::TestCatalogCapacityExceeded(limit));
    }

    #[test]
    fn emission_request_keeps_required_product_and_optional_inspections_typed() {
        let configuration = DriverProductConfiguration::new(
            DriverBackend::Llvm,
            bray_compilation::BuildConfiguration::Development,
            None,
            vec![],
            "out".into(),
            false,
            vec![],
            vec![DriverInspectionArtifact::BackendIr],
        );

        let target = bray_compilation::SelectedTarget::baseline();

        let package = bray_symbols::PackageIdentity::try_new("example")
            .unwrap_or_else(|| panic!("test package identity must be valid"));

        let product = bray_symbols::ProductIdentity::try_new(package, "library")
            .unwrap_or_else(|| panic!("test product identity must be valid"));

        let request = emission_request(
            product,
            ProductKind::Library,
            &target,
            &[
                bray_target::TargetOutputKind::PackageInterface,
                bray_target::TargetOutputKind::StaticLibrary,
            ],
            &configuration,
            None,
        );

        assert_eq!(
            request
                .artifact(ArtifactKind::PackageInterface)
                .map(|artifact| artifact.requirement()),
            Some(ArtifactRequirement::Required)
        );

        assert_eq!(
            request.artifact(ArtifactKind::BackendIr).map(|artifact| artifact.requirement()),
            Some(ArtifactRequirement::Optional)
        );
    }

    #[test]
    fn development_executables_request_target_required_debug_companions() {
        let configuration = DriverProductConfiguration::new(
            DriverBackend::Llvm,
            bray_compilation::BuildConfiguration::Development,
            None,
            vec![],
            "out".into(),
            false,
            vec![],
            vec![],
        );

        let artifacts = required_artifacts(
            ProductKind::Executable,
            bray_target::NativeTarget::X86_64WindowsMsvc,
            &configuration,
        );

        assert_eq!(
            artifacts,
            [
                bray_target::TargetOutputKind::Executable,
                bray_target::TargetOutputKind::LinkedCompanion,
            ]
        );

        let artifacts =
            required_artifacts(ProductKind::Executable, bray_target::NativeTarget::Aarch64MacOs, &configuration);

        assert_eq!(
            artifacts,
            [
                bray_target::TargetOutputKind::Executable,
                bray_target::TargetOutputKind::LinkedCompanion,
            ]
        );
    }

    #[test]
    fn test_catalogs_are_required_members_of_test_product_publications() {
        let configuration = DriverProductConfiguration::new(
            DriverBackend::Llvm,
            bray_compilation::BuildConfiguration::Development,
            None,
            vec![],
            "out".into(),
            true,
            vec![],
            vec![],
        );

        let artifacts =
            required_artifacts(ProductKind::Test, bray_target::NativeTarget::X86_64LinuxGnu, &configuration);

        assert!(artifacts.contains(&bray_target::TargetOutputKind::Executable));
        assert!(artifacts.contains(&bray_target::TargetOutputKind::TestCatalog));
    }

    #[test]
    fn library_build_emits_interface_and_static_library() {
        let source = TemporaryFile::write("library.bray", b"module app;");

        let output = source
            .path()
            .parent()
            .unwrap_or_else(|| panic!("temporary source must have a parent"))
            .join("out");

        std::fs::create_dir(&output)
            .unwrap_or_else(|error| panic!("build output directory must be created: {error:?}"));

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("build"),
            OsString::from("--output"),
            output.as_os_str().to_os_string(),
            source.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{:?}", result.diagnostics());

        assert!(result.diagnostics().is_empty());

        let product = command_product("library");

        for kind in [
            ArtifactKind::PackageInterface,
            ArtifactKind::PackageImplementation,
            ArtifactKind::StaticLibrary,
        ] {
            let path = bray_emitter::resolve_published_artifact(&output, &product, kind, 0)
                .unwrap_or_else(|error| panic!("published artifact must resolve: {error:?}"));

            assert!(path.path().is_file(), "{}", path.path().display());
            assert_eq!(path.path().parent(), Some(output.as_path()));
        }

        std::fs::remove_dir_all(&output).unwrap_or_else(|error| panic!("build output must be removed: {error:?}"));
    }

    #[test]
    fn explicit_interface_only_build_does_not_require_native_linking() {
        let source = TemporaryFile::write("library.bray", b"module app;");

        let output = source
            .path()
            .parent()
            .unwrap_or_else(|| panic!("temporary source must have a parent"))
            .join("out");

        std::fs::create_dir(&output)
            .unwrap_or_else(|error| panic!("build output directory must be created: {error:?}"));

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("build"),
            OsString::from("--artifact"),
            OsString::from("package-interface"),
            OsString::from("--output"),
            output.as_os_str().to_os_string(),
            source.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{:#?}", result.diagnostics());

        assert!(result.diagnostics().is_empty());

        let product = command_product("library");

        let interface = bray_emitter::resolve_published_artifact(&output, &product, ArtifactKind::PackageInterface, 0)
            .unwrap_or_else(|error| panic!("published interface must resolve: {error:?}"));

        assert!(interface.path().is_file());

        assert_eq!(
            bray_emitter::resolve_published_artifact(&output, &product, ArtifactKind::StaticLibrary, 0,)
                .expect_err("unpublished static library must be unavailable"),
            bray_emitter::PublishedGenerationReadError::ArtifactUnavailable
        );

        std::fs::remove_dir_all(&output).unwrap_or_else(|error| panic!("build output must be removed: {error:?}"));
    }

    #[test]
    fn release_relocatable_object_build_uses_standalone_native_optimization() {
        let source = TemporaryFile::write(
            "library.bray",
            concat!(
                "module app;\n",
                "\n",
                "func answer() -> i32\n",
                "{\n",
                "    return 42;\n",
                "}\n",
            )
            .as_bytes(),
        );

        let output = source
            .path()
            .parent()
            .unwrap_or_else(|| panic!("temporary source must have a parent"))
            .join("out");

        std::fs::create_dir(&output)
            .unwrap_or_else(|error| panic!("build output directory must be created: {error:?}"));

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("build"),
            OsString::from("--release"),
            OsString::from("--artifact"),
            OsString::from("relocatable-object"),
            OsString::from("--output"),
            output.as_os_str().to_os_string(),
            source.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{:#?}", result.diagnostics());

        assert!(result.diagnostics().is_empty());

        let object = bray_emitter::resolve_published_artifact(
            &output,
            &command_product("library"),
            ArtifactKind::RelocatableObject,
            0,
        )
        .unwrap_or_else(|error| panic!("published object must resolve: {error:?}"));

        assert!(object.path().is_file());

        std::fs::remove_dir_all(&output).unwrap_or_else(|error| panic!("build output must be removed: {error:?}"));
    }

    #[test]
    fn library_build_returns_merged_source_diagnostics() {
        let source = TemporaryFile::write("library.bray", b"$");

        let output = source
            .path()
            .parent()
            .unwrap_or_else(|| panic!("temporary source must have a parent"))
            .join("out");

        std::fs::create_dir(&output)
            .unwrap_or_else(|error| panic!("build output directory must be created: {error:?}"));

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("build"),
            OsString::from("--output"),
            output.as_os_str().to_os_string(),
            source.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        assert_eq!(result.diagnostics().by_kind(DiagnosticKind::LexicalInvalidCharacter).count(), 1);

        assert!(!output.join("library.brayi").exists());

        std::fs::remove_dir(&output)
            .unwrap_or_else(|error| panic!("build output directory must be removed: {error:?}"));
    }

    #[test]
    fn library_build_reports_errors_in_declarations() {
        for (declaration, expected) in [
            ("func measure(pos value: Missing) {}", DiagnosticKind::BindingUnresolvedName),
            (
                "struct Item {}\nimpl ItemMissing = Item(Missing) {}",
                DiagnosticKind::BindingUnresolvedName,
            ),
        ] {
            let source = TemporaryFile::write("library.bray", format!("module library;\n\n{declaration}\n").as_bytes());

            let output = source
                .path()
                .parent()
                .unwrap_or_else(|| panic!("temporary source must have a parent"))
                .join("out");

            let result = run_result([
                OsString::from("brayc"),
                OsString::from("build"),
                OsString::from("--output"),
                output.as_os_str().to_os_string(),
                source.path().as_os_str().to_os_string(),
            ]);

            assert_eq!(result.exit_code(), ExitCode::FAILURE);
            assert_eq!(result.diagnostics().by_kind(expected).count(), 1, "{:#?}", result.diagnostics());
        }
    }

    #[test]
    fn synchronous_executable_build_requires_a_runtime_artifact() {
        // A panic demands the runtime's report construction role.
        let source = TemporaryFile::write(
            "application.bray",
            concat!(
                "module app;\n",
                "\n",
                "func helper()\n",
                "{\n",
                "    panic(\"stop\");\n",
                "}\n",
                "\n",
                "func main()\n",
                "{\n",
                "    if true\n",
                "    {\n",
                "        helper();\n",
                "    }\n",
                "}\n",
            )
            .as_bytes(),
        );

        let output = source
            .path()
            .parent()
            .unwrap_or_else(|| panic!("temporary source must have a parent"))
            .join("out");

        std::fs::create_dir(&output)
            .unwrap_or_else(|error| panic!("build output directory must be created: {error:?}"));

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("build"),
            OsString::from("--product-kind"),
            OsString::from("executable"),
            OsString::from("--output"),
            output.as_os_str().to_os_string(),
            OsString::from("--inspect"),
            OsString::from("relocatable-object"),
            source.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        assert_eq!(
            result
                .diagnostics()
                .by_kind(DiagnosticKind::NativeProductPreparationFailed)
                .count(),
            1,
            "{:#?}",
            result.diagnostics()
        );

        std::fs::remove_dir_all(&output).unwrap_or_else(|error| panic!("build output must be removed: {error:?}"));
    }

    #[test]
    fn unavailable_runtime_profile_reports_unsupported_product_emission() {
        let source = TemporaryFile::write("application.bray", b"module app;");

        let output = source
            .path()
            .parent()
            .unwrap_or_else(|| panic!("temporary source must have a parent"))
            .join("out");

        let result = run_result([
            OsString::from("brayc"),
            OsString::from("build"),
            OsString::from("--product-kind"),
            OsString::from("executable"),
            OsString::from("--runtime-profile"),
            OsString::from("unavailable"),
            OsString::from("--output"),
            output.into_os_string(),
            source.path().as_os_str().to_os_string(),
        ]);

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        bray_testing::assert_goal_state_diagnostic_kind(
            result.diagnostics(),
            DiagnosticKind::RequestUnsupportedProductEmission,
        );

        let diagnostic = bray_testing::single_diagnostic(result.diagnostics());

        let rendered = bray_messages::DiagnosticRenderer::english().render(diagnostic);

        assert!(
            rendered
                .message()
                .ends_with("because no runtime is installed for runtime profile 'unavailable'"),
            "{}",
            rendered.message()
        );
    }

    fn command_product(name: &str) -> bray_symbols::ProductIdentity {
        let package = bray_symbols::PackageIdentity::try_new("command.line")
            .unwrap_or_else(|| panic!("test package identity must be valid"));

        bray_symbols::ProductIdentity::try_new(package, name)
            .unwrap_or_else(|| panic!("test product identity must be valid"))
    }
}
