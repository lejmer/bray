use bray_diagnostics::DiagnosticBag;
use bray_emitter::{
    ArtifactContribution, ArtifactKind, ArtifactProducer, BackendContributionSet, EmissionOutcome, EmissionPlan,
    EmissionPlanner, EmissionRequest, EmissionStatus, LinkStaging, OutputSinkResolver, ProductLinkInputs,
    PublicationValidator, construct_link_plan, start_link_ahead,
};
use bray_linker::Linker;
use bray_package_interface::encode_package_interface;
use bray_target::TargetOutputDescription;
use std::sync::Arc;

use super::native::{package_native_implementation, product_staging_error, stage_native_link_inputs};
use super::publishing::{package_implementation_contribution, publisher, test_catalog_contribution};
use super::{ProductEmissionError, ProductEmissionErrorKind};
use crate::compilation::{Compilation, EmissionCodegenError, NativeProductPlan};
use crate::fact::{CancellationToken, FactQueryError};

/// Borrowed immutable producer and host inputs for one product emission operation.
#[derive(Clone, Copy)]
pub struct ProductEmissionInputs<'operation> {
    target_outputs: &'operation TargetOutputDescription,
    native: Option<&'operation NativeProductPlan>,
    linking: Option<ProductLinkingInputs<'operation>>,
    test_catalog: Option<&'operation [u8]>,
    sink_resolver: Option<&'operation dyn OutputSinkResolver>,
    publication_validation: Option<&'operation dyn PublicationValidator>,
}

impl<'operation> ProductEmissionInputs<'operation> {
    /// Creates product inputs from host-selected target output configuration.
    pub const fn new(target_outputs: &'operation TargetOutputDescription) -> Self {
        Self {
            target_outputs,
            native: None,
            linking: None,
            test_catalog: None,
            sink_resolver: None,
            publication_validation: None,
        }
    }

    /// Supplies an encoded immutable test catalog for transactional product publication.
    pub const fn with_test_catalog(mut self, catalog: &'operation [u8]) -> Self {
        self.test_catalog = Some(catalog);

        self
    }

    /// Supplies compilation-owned native product inputs and the linker invocation boundary.
    pub const fn with_native_product(
        mut self,
        inputs: &'operation NativeProductPlan,
        linker: &'operation Linker,
    ) -> Self {
        self.native = Some(inputs);

        self.linking = match inputs.link() {
            Some(inputs) => Some(ProductLinkingInputs { linker, inputs }),
            None => None,
        };

        self
    }

    /// Supplies compilation-owned native code generation without final linking.
    pub const fn with_native_codegen(mut self, inputs: &'operation NativeProductPlan) -> Self {
        self.native = Some(inputs);
        self.linking = None;

        self
    }

    /// Supplies selected native link inputs and the linker invocation boundary.
    pub const fn with_linking(mut self, linker: &'operation Linker, inputs: &'operation ProductLinkInputs) -> Self {
        self.linking = Some(ProductLinkingInputs { linker, inputs });

        self
    }

    /// Supplies the transactional resolver for planned indirect output sinks.
    pub const fn with_sink_resolver(mut self, resolver: &'operation dyn OutputSinkResolver) -> Self {
        self.sink_resolver = Some(resolver);

        self
    }

    /// Requires one final host validation after generation and before publication.
    pub const fn with_publication_validation(mut self, validation: &'operation dyn PublicationValidator) -> Self {
        self.publication_validation = Some(validation);

        self
    }
}

#[derive(Clone, Copy)]
struct ProductLinkingInputs<'operation> {
    linker: &'operation Linker,
    inputs: &'operation ProductLinkInputs,
}

impl Compilation {
    /// Plans, realizes, links, and publishes one compiler product.
    pub fn emit_product(
        &self,
        request: EmissionRequest,
        inputs: ProductEmissionInputs<'_>,
    ) -> Result<EmissionOutcome, ProductEmissionError> {
        self.emit_product_with_cancellation(request, inputs, &self.state.cancellation)
    }

    /// Emits one product while observing caller cancellation at every effectful boundary.
    pub fn emit_product_with_cancellation(
        &self,
        request: EmissionRequest,
        inputs: ProductEmissionInputs<'_>,
        cancellation: &CancellationToken,
    ) -> Result<EmissionOutcome, ProductEmissionError> {
        let span = self
            .state
            .fact_runtime
            .profile()
            .map(|profile| profile.start(bray_profile::ProfileOperation::Emission, None));

        let result = self.emit_product_with_cancellation_inner(request, inputs, cancellation);

        if let Some(span) = span {
            span.finish(match &result {
                Ok(outcome) => match outcome.status() {
                    EmissionStatus::Complete => crate::CompilationProfileOutcome::Completed,
                    EmissionStatus::Failed(_) => crate::CompilationProfileOutcome::Failed,
                    EmissionStatus::Cancelled => crate::CompilationProfileOutcome::Cancelled,
                },
                Err(error) if matches!(error.kind(), ProductEmissionErrorKind::Cancelled) => {
                    crate::CompilationProfileOutcome::Cancelled
                }
                // rust-style: allow(discarded-failure-cause, reason = "the emission returns this failure to its caller, and the profile span records only that the emission failed")
                Err(_) => crate::CompilationProfileOutcome::Failed,
            });
        }

        if let Ok(outcome) = &result
            && let Some(profile) = self.state.fact_runtime.profile()
        {
            let artifacts = outcome.artifacts().artifacts();

            let bytes = artifacts
                .iter()
                .fold(0_u64, |total, artifact| total.saturating_add(artifact.byte_len()));

            profile.record_metric(
                bray_profile::ProfileMetricKind::EmittedArtifacts,
                u64::try_from(artifacts.len()).unwrap_or(u64::MAX),
            );

            profile.record_metric(bray_profile::ProfileMetricKind::EmittedBytes, bytes);
        }

        result
    }

    fn emit_product_with_cancellation_inner(
        &self,
        request: EmissionRequest,
        inputs: ProductEmissionInputs<'_>,
        cancellation: &CancellationToken,
    ) -> Result<EmissionOutcome, ProductEmissionError> {
        let product = request.product().clone();
        let target = request.target().clone();

        self.validate_product_request(&request, inputs.target_outputs)?;

        if cancellation.is_cancelled() {
            return Err(ProductEmissionError::cancelled());
        }

        let ProductEmissionPreparation {
            package_interface,
            package_implementation,
            diagnostics: planning_diagnostics,
        } = self.prepare_product_emission(&request, cancellation)?;

        // The immutable plan owns the selected target and backend inputs past this operation input.
        let planner = EmissionPlanner::new(
            inputs.target_outputs.clone(),
            inputs.native.map(|native| native.backend().clone()),
            package_interface,
        );

        let plan = planner.plan(request).map_err(|error| {
            ProductEmissionError::new(
                ProductEmissionErrorKind::Planning(error),
                planning_diagnostics.clone(),
                &product,
                &target,
            )
        })?;

        let test_catalog = inputs
            .test_catalog
            .map(|catalog| test_catalog_contribution(&plan, catalog))
            .transpose()
            .map_err(|kind| ProductEmissionError::new(kind, planning_diagnostics.clone(), &product, &target))?;

        let codegen = self
            .product_emission_contributions(&plan, inputs, cancellation)
            .map_err(|error| {
                let diagnostics = planning_diagnostics.merged(error.diagnostics());

                ProductEmissionError::new(ProductEmissionErrorKind::Codegen(error), diagnostics, &product, &target)
            })?;

        let diagnostics = planning_diagnostics.merged(&codegen.diagnostics);

        if diagnostics.has_errors() {
            return Err(ProductEmissionError::invalid_compilation(diagnostics, &product, &target));
        }

        let outcome = self
            .publish_product(
                &plan,
                codegen.backend,
                package_implementation,
                test_catalog,
                inputs.linking,
                inputs.native,
                inputs.sink_resolver,
                inputs.publication_validation,
                cancellation,
            )
            .map_err(|kind| crate::compilation::linking::product_emission_error(kind, &diagnostics, &plan))?;

        Ok(outcome.with_prior_diagnostics(&diagnostics))
    }

    fn validate_product_request(
        &self,
        request: &EmissionRequest,
        target_outputs: &TargetOutputDescription,
    ) -> Result<(), ProductEmissionError> {
        if request.product_kind() != self.product_kind()
            || (request.product().package() != self.package_identity()
                && request.product_kind() != bray_symbols::ProductKind::Test)
        {
            return Err(ProductEmissionError::new(
                ProductEmissionErrorKind::ProductMismatch {
                    requested: request.product().clone(),
                    selected_package: self.package_identity().clone(),
                    selected_kind: self.product_kind(),
                },
                DiagnosticBag::new(),
                request.product(),
                request.target(),
            ));
        }

        let selected = self.selected_target().profile().identity();

        if request.target() != selected || target_outputs.profile().identity() != selected {
            // The boundary error owns both Arc-backed identities after the compilation borrow ends.
            return Err(ProductEmissionError::new(
                ProductEmissionErrorKind::TargetMismatch {
                    requested: request.target().clone(),
                    selected: selected.clone(),
                },
                DiagnosticBag::new(),
                request.product(),
                request.target(),
            ));
        }

        Ok(())
    }

    fn prepare_product_emission(
        &self,
        request: &EmissionRequest,
        cancellation: &CancellationToken,
    ) -> Result<ProductEmissionPreparation, ProductEmissionError> {
        let requires_interface = request.artifact(ArtifactKind::PackageInterface).is_some();

        let requires_implementation = request.artifact(ArtifactKind::PackageImplementation).is_some();

        let package_interface =
            self.product_interface_artifacts(requires_interface, requires_implementation, cancellation);

        let diagnostics = cancellation
            .check()
            .and_then(|()| self.check_diagnostics_with_cancellation(cancellation))
            .cloned()
            .map_err(|error| {
                ProductEmissionError::new(
                    product_query_error(error),
                    DiagnosticBag::new(),
                    request.product(),
                    request.target(),
                )
            })?;

        let package_interface = package_interface.map_err(|kind| {
            ProductEmissionError::new(kind, diagnostics.clone(), request.product(), request.target())
        })?;

        Ok(ProductEmissionPreparation {
            package_interface: package_interface.interface,
            package_implementation: package_interface.implementation,
            diagnostics,
        })
    }

    fn product_interface_artifacts(
        &self,
        interface_required: bool,
        implementation_required: bool,
        cancellation: &CancellationToken,
    ) -> Result<ProductInterfaceArtifacts, ProductEmissionErrorKind> {
        if !interface_required && !implementation_required {
            return Ok(ProductInterfaceArtifacts { interface: None, implementation: None });
        }

        if cancellation.is_cancelled() {
            return Err(ProductEmissionErrorKind::Cancelled);
        }

        let Some(bundle) = self.package_interface_export_bundle() else {
            return Err(ProductEmissionErrorKind::PackageInterfaceUnavailable);
        };

        // The error crosses the cached input borrow and therefore retains its Arc-backed identity.
        let bundle = bundle
            .as_ref()
            .map_err(|error| ProductEmissionErrorKind::PackageInterface(error.clone()))?;

        let artifact = encode_package_interface(bundle).map_err(ProductEmissionErrorKind::PackageInterfaceEncoding)?;

        if let Some(profile) = self.state.fact_runtime.profile() {
            profile.record_metric(bray_profile::ProfileMetricKind::InterfaceSections, artifact.section_count());

            profile.record_metric(bray_profile::ProfileMetricKind::InterfaceBytes, artifact.byte_len());
        }

        let implementation = implementation_required.then(|| (artifact.clone(), Arc::clone(bundle)));

        if cancellation.is_cancelled() {
            return Err(ProductEmissionErrorKind::Cancelled);
        }

        Ok(ProductInterfaceArtifacts {
            interface: interface_required.then_some(artifact),
            implementation,
        })
    }

    fn product_emission_contributions(
        &self,
        plan: &EmissionPlan,
        inputs: ProductEmissionInputs<'_>,
        cancellation: &CancellationToken,
    ) -> Result<ProductEmissionContributions, EmissionCodegenError> {
        if plan.backend_requests().is_empty() {
            return Ok(ProductEmissionContributions { backend: None, diagnostics: DiagnosticBag::new() });
        }

        // The planner receives its backend only from this same codegen configuration.
        let codegen = inputs
            .native
            .unwrap_or_else(|| panic!("backend emission plans must retain codegen configuration"));

        if let Some(linking) = inputs.linking {
            start_link_ahead(plan, linking.inputs, linking.linker);
        }

        let result = self.emission_backend_contributions_with_cancellation(
            plan,
            codegen.units(),
            codegen.mappings(),
            codegen.target(),
            codegen.options(),
            cancellation,
        )?;

        let (contributions, diagnostics) = result.into_parts();

        if let Some(profile) = self.state.fact_runtime.profile() {
            profile.record_optimization_inputs(plan.backend_requests(), &contributions);
        }

        Ok(ProductEmissionContributions { backend: Some(contributions), diagnostics })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "product publication combines independent backend, package, catalog, link, native, resolver, and validation inputs"
    )]
    fn publish_product(
        &self,
        plan: &EmissionPlan,
        backend: Option<BackendContributionSet>,
        package_implementation: Option<(
            bray_package_interface::InterfaceArtifact,
            Arc<bray_package_interface::PackageInterfaceExportBundle>,
        )>,
        test_catalog: Option<ArtifactContribution>,
        linking: Option<ProductLinkingInputs<'_>>,
        native: Option<&NativeProductPlan>,
        resolver: Option<&dyn OutputSinkResolver>,
        validation: Option<&dyn PublicationValidator>,
        cancellation: &CancellationToken,
    ) -> Result<EmissionOutcome, ProductEmissionErrorKind> {
        let requires_linking = plan
            .artifacts()
            .iter()
            .any(|artifact| matches!(artifact.producer(), ArtifactProducer::Linker(_)));

        if requires_linking && linking.is_none() {
            return Err(ProductEmissionErrorKind::MissingLinker);
        }

        if !requires_linking && linking.is_some() {
            return Err(ProductEmissionErrorKind::UnexpectedLinker);
        }

        let staging = if requires_linking || plan.staged_artifacts().next().is_some() {
            let staged = backend.iter().flat_map(|contributions| contributions.staged(plan)).cloned();

            Some(
                crate::profile::profile_operation(
                    self.state.fact_runtime.profile(),
                    bray_profile::ProfileOperation::LinkInputStaging,
                    || LinkStaging::prepare(plan, staged, cancellation),
                    crate::profile::result_outcome,
                )
                .map_err(product_staging_error)?,
            )
        } else {
            None
        };

        let linked = if let Some(linking) = linking.filter(|_| requires_linking) {
            let staging = staging.as_ref().expect("linked products must have staging");
            let mut link_inputs = linking.inputs.clone();

            if let Some(native) = native {
                link_inputs = stage_native_link_inputs(plan, native, link_inputs, staging, cancellation)?;
            }

            let link_plan = construct_link_plan(
                plan,
                staging.inputs().iter().cloned(),
                staging.outputs().iter().cloned(),
                &link_inputs,
                linking.linker,
            )
            .map_err(ProductEmissionErrorKind::LinkPlan)?;

            let outcome = crate::profile::profile_operation(
                self.state.fact_runtime.profile(),
                bray_profile::ProfileOperation::EmissionLinking,
                || self.link_product_with_cancellation(linking.linker, &link_plan, cancellation),
                crate::profile::result_outcome,
            )
            .map_err(ProductEmissionErrorKind::Query)?;

            Some((link_plan, outcome))
        } else {
            None
        };

        let publisher = publisher(cancellation, resolver, validation);

        let mut contributions = backend
            .iter()
            .flat_map(|contributions| contributions.published(plan))
            .cloned()
            .chain(test_catalog)
            .collect::<Vec<_>>();

        if let Some((link, outcome)) = &linked
            && !matches!(outcome.status(), bray_linker::LinkStatus::Complete(_))
        {
            return Ok(publisher.publish_linked(plan, contributions, link, outcome));
        }

        if let Some((interface, bundle)) = package_implementation {
            let publishes_native = backend.is_some() && staging.is_some();

            let artifact = match native.filter(|_| publishes_native) {
                Some(native) => crate::profile::profile_operation(
                    self.state.fact_runtime.profile(),
                    bray_profile::ProfileOperation::NativePackageAssembly,
                    || {
                        package_native_implementation(
                            self,
                            plan,
                            staging.as_ref(),
                            native,
                            backend.as_ref(),
                            &interface,
                            &bundle,
                            linking.map(|linking| (linking.linker, linking.inputs)),
                            cancellation,
                        )
                    },
                    crate::profile::result_outcome,
                )?,
                None => {
                    bray_package_interface::PackageImplementationArtifact::try_from_export_bundle(&interface, &bundle)
                        .map_err(ProductEmissionErrorKind::from)?
                }
            };

            contributions.push(package_implementation_contribution(plan, artifact)?);
        }

        crate::profile::profile_operation(
            self.state.fact_runtime.profile(),
            bray_profile::ProfileOperation::ArtifactPublication,
            || {
                Ok(match &linked {
                    Some((link, outcome)) => publisher.publish_linked(plan, contributions, link, outcome),
                    None => publisher.publish(plan, contributions),
                })
            },
            crate::profile::result_outcome,
        )
    }
}

struct ProductEmissionPreparation {
    package_interface: Option<bray_package_interface::InterfaceArtifact>,
    package_implementation: Option<(
        bray_package_interface::InterfaceArtifact,
        Arc<bray_package_interface::PackageInterfaceExportBundle>,
    )>,
    diagnostics: DiagnosticBag,
}

struct ProductInterfaceArtifacts {
    interface: Option<bray_package_interface::InterfaceArtifact>,
    implementation: Option<(
        bray_package_interface::InterfaceArtifact,
        Arc<bray_package_interface::PackageInterfaceExportBundle>,
    )>,
}

struct ProductEmissionContributions {
    backend: Option<BackendContributionSet>,
    diagnostics: DiagnosticBag,
}

fn product_query_error(error: FactQueryError) -> ProductEmissionErrorKind {
    if error == FactQueryError::Cancelled {
        ProductEmissionErrorKind::Cancelled
    } else {
        ProductEmissionErrorKind::Query(error)
    }
}

#[cfg(test)]
mod tests {
    use bray_emitter::{
        ArtifactKind, ArtifactRequirement, EmissionRequest, EmissionStatus, ReplacementPolicy, RequestedArtifact,
        RequestedArtifactDestination,
    };
    use bray_package_interface::{
        InterfaceLanguageRevision, InterfaceProductIdentity, InterfaceProductKind, PackageInterfaceIdentity,
    };
    use bray_source::{SourceIdentity, SourceInput, SourceVersion};
    use bray_symbols::{PackageIdentity, ProductIdentity, ProductKind};
    use bray_target::{TargetOutputDescription, TargetOutputKind, TargetOutputName};
    use bray_testing::{TemporaryFile, test_executable_host_contract_for};

    use super::{ProductEmissionErrorKind, ProductEmissionInputs};
    use crate::test_support::{compilation_with_product, package_version};
    use crate::{
        CancellationToken, Compilation, CompilationOptions, CompilationRequest, PackageInterfaceExportRequest,
        SelectedTarget, WorkerBudget,
    };

    #[test]
    fn package_interface_emission_reuses_pure_inputs_across_publications() {
        let compilation = compilation("module app;", WorkerBudget::serial());
        let target_outputs = target_outputs();

        let destination = bray_testing::temporary_directory();

        let inputs = ProductEmissionInputs::new(&target_outputs);

        let first = compilation
            .emit_product(emission_request(destination.path()), inputs)
            .unwrap_or_else(|error| panic!("first interface emission must complete: {error:?}"));

        let first_path = first
            .generation()
            .and_then(|generation| generation.artifact_path(first.artifacts().artifacts()[0].id()))
            .unwrap_or_else(|| panic!("first interface generation path must resolve"));

        let first_bytes = std::fs::read(first_path)
            .unwrap_or_else(|error| panic!("first interface output must be readable: {error:?}"));

        let second = compilation
            .emit_product(emission_request(destination.path()), inputs)
            .unwrap_or_else(|error| panic!("repeated interface emission must complete: {error:?}"));

        let second_path = second
            .generation()
            .and_then(|generation| generation.artifact_path(second.artifacts().artifacts()[0].id()))
            .unwrap_or_else(|| panic!("second interface generation path must resolve"));

        let second_bytes = std::fs::read(second_path)
            .unwrap_or_else(|error| panic!("second interface output must be readable: {error:?}"));

        assert!(matches!(first.status(), EmissionStatus::Complete));
        assert!(matches!(second.status(), EmissionStatus::Complete));
        assert_eq!(first_bytes, second_bytes);

        assert_eq!(
            first.artifacts().artifacts()[0].digest(),
            second.artifacts().artifacts()[0].digest(),
        );

        let first_bundle = compilation
            .package_interface_export_bundle()
            .and_then(|result| result.as_ref().ok())
            .unwrap_or_else(|| panic!("interface bundle input must remain published"));

        let second_bundle = compilation
            .package_interface_export_bundle()
            .and_then(|result| result.as_ref().ok())
            .unwrap_or_else(|| panic!("interface bundle input must remain reusable"));

        assert!(std::sync::Arc::ptr_eq(first_bundle, second_bundle));
    }

    #[test]
    fn cancellation_before_planning_preserves_existing_output() {
        let compilation = compilation("module app;", WorkerBudget::serial());
        let target_outputs = target_outputs();
        let destination = TemporaryFile::write("library.brayi", b"unchanged");
        let cancellation = CancellationToken::new();

        cancellation.cancel();

        let inputs = ProductEmissionInputs::new(&target_outputs);

        let result =
            compilation.emit_product_with_cancellation(emission_request(destination.path()), inputs, &cancellation);

        assert!(matches!(
            result,
            Err(error) if error.kind() == &ProductEmissionErrorKind::Cancelled
        ));

        assert_eq!(
            std::fs::read(destination.path())
                .unwrap_or_else(|error| panic!("existing output must be readable: {error:?}")),
            b"unchanged",
        );
    }

    #[test]
    fn test_product_emission_can_use_a_public_package_identity() {
        let compilation = compilation_with_product("module tests;\n", ProductKind::Test);

        let public_package = PackageIdentity::try_new("public.package")
            .unwrap_or_else(|| panic!("public test package identity must be valid"));

        let product = ProductIdentity::try_new(public_package, "tests")
            .unwrap_or_else(|| panic!("public test product identity must be valid"));

        let selected = compilation.selected_target().profile().clone();

        let host = test_executable_host_contract_for(product.clone(), selected.identity().clone());

        let request = EmissionRequest::try_new(
            product,
            ProductKind::Test,
            Some(host),
            selected.identity().clone(),
            RequestedArtifactDestination::FilesystemFile("tests".into()),
            [RequestedArtifact::new(
                ArtifactKind::Executable,
                ArtifactRequirement::Required,
            )],
            ReplacementPolicy::RequireAbsent,
        )
        .unwrap_or_else(|error| panic!("test emission request must be valid: {error:?}"));

        let name = TargetOutputName::try_new(TargetOutputKind::Executable, "", "")
            .unwrap_or_else(|error| panic!("test executable name must be valid: {error:?}"));

        let outputs = TargetOutputDescription::try_new(selected, [name])
            .unwrap_or_else(|error| panic!("test target outputs must be valid: {error:?}"));

        assert_eq!(compilation.validate_product_request(&request, &outputs), Ok(()));
    }

    fn compilation(source: &str, workers: WorkerBudget) -> Compilation {
        let package = package_identity();

        let product = InterfaceProductIdentity::try_new("library")
            .unwrap_or_else(|| panic!("test interface product identity must be valid"));

        let identity = PackageInterfaceIdentity::try_new(
            package.clone(),
            package_version(),
            product,
            InterfaceProductKind::Library,
            "public-v1",
        )
        .unwrap_or_else(|| panic!("test package interface identity must be valid"));

        let export = PackageInterfaceExportRequest::new(identity, InterfaceLanguageRevision::new(0));

        let source = SourceInput::virtual_text(SourceIdentity::new(0), "library.bray", SourceVersion::new(0), source);

        let options = CompilationOptions::new(workers, ProductKind::Library, SelectedTarget::default());

        let request =
            CompilationRequest::with_options(package, vec![source], options).with_package_interface_export(export);

        Compilation::load(request)
    }

    fn emission_request(destination: &std::path::Path) -> EmissionRequest {
        EmissionRequest::try_new(
            ProductIdentity::try_new(package_identity(), "library")
                .unwrap_or_else(|| panic!("test product identity must be valid")),
            ProductKind::Library,
            None,
            SelectedTarget::default().profile().identity().clone(),
            RequestedArtifactDestination::FilesystemDirectory(destination.to_path_buf().into()),
            [RequestedArtifact::new(
                ArtifactKind::PackageInterface,
                ArtifactRequirement::Required,
            )],
            ReplacementPolicy::ReplaceExisting,
        )
        .unwrap_or_else(|error| panic!("test emission request must be valid: {error:?}"))
    }

    fn target_outputs() -> TargetOutputDescription {
        let name = TargetOutputName::try_new(TargetOutputKind::PackageInterface, "", ".brayi")
            .unwrap_or_else(|error| panic!("test output name must be valid: {error:?}"));

        TargetOutputDescription::try_new(SelectedTarget::default().profile().clone(), [name])
            .unwrap_or_else(|error| panic!("test target outputs must be valid: {error:?}"))
    }

    fn package_identity() -> PackageIdentity {
        PackageIdentity::try_new("example.package").unwrap_or_else(|| panic!("test package identity must be valid"))
    }
}
