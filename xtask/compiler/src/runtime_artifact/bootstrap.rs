use std::fs;
use std::path::{Path, PathBuf};

use bray_compilation::{
    BuildConfiguration, Compilation, CompilationOptions, CompilationRequest, DependencyInterfaceInput, SelectedTarget,
    WorkerBudget,
};
use bray_driver::{
    BuildPhase, DriverBackend, DriverCompilationConfiguration, DriverDependencyInterface, DriverInspectionArtifact,
    DriverOptions, DriverProductConfiguration, OutputFormat, run_build_request,
};
use bray_emitter::ArtifactKind;
use bray_package_interface::InterfaceProductIdentity;
use bray_project::{PackageRole, ProjectGraph, ProjectPackage, ProjectProduct, load_project_graph};
use bray_runtime_interface::{RuntimeAbiRole, RuntimeRoleSourceBinding};
use bray_standard_library::{PackageSourceAuthority, StandardLibraryRoot};
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};

#[derive(Clone, Copy)]
pub(super) enum BrayRuntimeComponent {
    Bootstrap,
    Observation,
    TestHost,
}

impl BrayRuntimeComponent {
    pub(super) const ALL: [Self; 3] = [Self::Bootstrap, Self::Observation, Self::TestHost];

    pub(super) const fn package(self) -> &'static str {
        match self {
            Self::Bootstrap => "bray_runtime_bootstrap",
            Self::Observation => "bray_runtime_observation",
            Self::TestHost => "bray_runtime_test_host",
        }
    }

    pub(super) const fn product(self) -> &'static str {
        match self {
            Self::Bootstrap => "runtime",
            Self::Observation => "observation",
            Self::TestHost => "test_host",
        }
    }

    pub(super) const fn archive_kind(self) -> super::command::RuntimeArchiveKind {
        match self {
            Self::Bootstrap => super::command::RuntimeArchiveKind::Bootstrap,
            Self::Observation => super::command::RuntimeArchiveKind::Observation,
            Self::TestHost => super::command::RuntimeArchiveKind::TestHost,
        }
    }

    pub(super) fn artifact_path(
        self,
        output: &Path,
        target: NativeTarget,
        kind: TargetOutputKind,
    ) -> std::path::PathBuf {
        let name = TargetOutputName::for_native(target.object_format(), kind)
            .file_name(self.product())
            .expect("runtime artifact name must be valid");

        output.join(name)
    }

    const fn role_artifact(self) -> bray_runtime_interface::RuntimeRoleArtifact {
        match self {
            Self::Bootstrap => bray_runtime_interface::RuntimeRoleArtifact::Bootstrap,
            Self::Observation => bray_runtime_interface::RuntimeRoleArtifact::Observation,
            Self::TestHost => bray_runtime_interface::RuntimeRoleArtifact::TestHost,
        }
    }
}

pub(super) fn cache_identity(
    root: &Path,
    target: NativeTarget,
    output: &Path,
    input: &str,
    archives: &[std::path::PathBuf],
) -> Result<Option<String>, String> {
    let workspace = root.join("runtime");

    let graph =
        load_project_graph(&workspace).map_err(|error| format!("could not load bootstrap project: {error:?}"))?;

    let mut paths = archives.to_vec();

    paths.push(output.join(super::command::METADATA_FILE_NAME));

    for component in BrayRuntimeComponent::ALL {
        let (_, product) = selected_product(&graph, target, component)?;

        for kind in product.outputs() {
            // The static library is published under the name of its runtime archive.
            if *kind == TargetOutputKind::StaticLibrary {
                continue;
            }

            paths.push(component.artifact_path(output, target, *kind));
        }
    }

    super::reuse::content_identity(input, &paths)
}

pub(crate) fn standard_library_directory(root: &Path, target: NativeTarget) -> PathBuf {
    xtask::workspace::cargo_target(root)
        .join("runtime-bootstrap-standard-library")
        .join(target.as_str())
}

/// Checks the source of every runtime component for one target, which needs neither its SDK nor its host.
pub(crate) fn check_source(
    target: NativeTarget,
    selected: &SelectedTarget,
    standard_library: &DependencyInterfaceInput,
) -> Result<(), String> {
    let workspace = xtask::workspace::root()
        .map_err(|error| format!("could not find the workspace: {error}"))?
        .join("runtime");

    let graph =
        load_project_graph(&workspace).map_err(|error| format!("could not load the runtime project: {error:?}"))?;

    let mut components = Vec::new();

    for component in BrayRuntimeComponent::ALL {
        let (package, product) = selected_product(&graph, target, component)?;

        let sources = bray_tooling::source_inputs_from_file_arguments(
            product.sources().iter().map(|source| source.beneath(&workspace)),
        )
        .map_err(|error| format!("could not load the source of {}: {error:?}", component.package()))?;

        let native_links = crate::standard_library::native_links(selected.profile().identity())?;

        let options = CompilationOptions::new(WorkerBudget::default(), product.kind(), selected.clone())
            .with_native_link_inputs(native_links);

        let export = bray_tooling::package_interface_export_request(product.identity().clone(), package.version());

        // Only declared dependencies are visible, as in the build of the component.
        let dependencies = product.dependencies().iter().map(|dependency| {
            let (_, input) = components
                .iter()
                .find(|(identity, _)| identity == dependency.product())
                .expect("a runtime component is checked after its dependencies");

            // The input shares the encoded interface with every component that uses it.
            DependencyInterfaceInput::clone(input)
        });

        let request = CompilationRequest::with_options(product.identity().package().clone(), sources, options)
            .with_platform_services(product.platform_services().iter().cloned())
            .with_runtime_roles(runtime_bindings(component))
            .with_dependency_interfaces(std::iter::once(standard_library.clone()).chain(dependencies))
            .with_package_interface_export(export);

        let compilation = Compilation::load(request);
        let diagnostics = compilation.check_diagnostics();

        if !diagnostics.is_empty() {
            let detail = crate::diagnostic_output::render_diagnostics(diagnostics, compilation.sources())
                .unwrap_or_else(|| format!("{diagnostics:?}"));

            return Err(format!("the source of {} is invalid:\n{detail}", component.package()));
        }

        let name = format!("{}-{}", target.as_str(), component.package());

        components.push((
            product.identity().clone(),
            crate::standard_library::dependency_input(&compilation, &name)?,
        ));
    }

    Ok(())
}

pub(super) fn build_runtime_components(
    root: &Path,
    target: NativeTarget,
    bootstrap: &Path,
    observation: &Path,
    test_host: &Path,
    inspections: &[DriverInspectionArtifact],
) -> Result<(), String> {
    build_components(
        root,
        target,
        &[
            (BrayRuntimeComponent::Bootstrap, bootstrap),
            (BrayRuntimeComponent::Observation, observation),
            // Its package uses that of the bootstrap, which is built first.
            (BrayRuntimeComponent::TestHost, test_host),
        ],
        inspections,
    )
}

/// Returns the name of a target in the runtime workspace, which `bray` selects targets by.
pub(super) fn workspace_target_name(graph: &ProjectGraph, target: NativeTarget) -> Result<&str, String> {
    let identity = target.identity();

    graph
        .targets()
        .iter()
        .find(|candidate| candidate.identity() == &identity)
        .map(|candidate| candidate.name())
        .ok_or_else(|| format!("runtime project does not support target {}", identity.as_str()))
}

/// Returns the release product directory that `bray build` uses for one runtime component, so
/// its inspection files sit in the runtime workspace's own output root.
fn inspection_directory(
    workspace: &Path,
    graph: &ProjectGraph,
    target: NativeTarget,
    component: BrayRuntimeComponent,
) -> Result<PathBuf, String> {
    let target_name = workspace_target_name(graph, target)?;

    Ok(graph
        .output_root()
        .beneath(workspace)
        .join(target_name)
        .join("release")
        .join(component.package()))
}

fn build_components(
    root: &Path,
    target: NativeTarget,
    components: &[(BrayRuntimeComponent, &Path)],
    inspections: &[DriverInspectionArtifact],
) -> Result<(), String> {
    let support = xtask::workspace::scratch_directory("bray-runtime-components-")
        .map_err(|error| format!("could not create bootstrap build directory: {error}"))?;

    let standard_library = standard_library_directory(root, target);

    crate::standard_library::build_target_bundle(&root.join("standard-library"), &standard_library, target)
        .map_err(|error| format!("could not build bootstrap standard library: {error}"))?;

    let workspace = root.join("runtime");

    let graph =
        load_project_graph(&workspace).map_err(|error| format!("could not load bootstrap project: {error:?}"))?;

    for (component, destination) in components {
        // An inspected build emits into a retained directory, so its inspection files outlive
        // the temporary support directory. Product outputs are copied out of either alike.
        let output = if inspections.is_empty() {
            support.path().join(component.product()).join("emission")
        } else {
            inspection_directory(&workspace, &graph, target, *component)?
        };

        xtask::progress::run(&format!("Building the {} product", component.product()), || {
            build_component(
                &workspace,
                &graph,
                &standard_library,
                target,
                *component,
                destination,
                &output,
                inspections,
            )
        })?;

        if !inspections.is_empty() {
            xtask::progress::message(&format!(
                "Retained {} inspection files in {}",
                component.product(),
                output.display()
            ));
        }
    }

    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "the single caller loops over runtime components, and no other function takes these inputs together"
)]
fn build_component(
    workspace: &Path,
    graph: &ProjectGraph,
    standard_library: &Path,
    target: NativeTarget,
    component: BrayRuntimeComponent,
    destination: &Path,
    output: &Path,
    inspections: &[DriverInspectionArtifact],
) -> Result<(), String> {
    let (package, product) = selected_product(graph, target, component)?;

    let sources = product
        .sources()
        .iter()
        .map(|source| source.beneath(workspace))
        .collect::<Vec<_>>();

    let selected = SelectedTarget::for_native(target);

    let native_links = crate::standard_library::native_links(selected.profile().identity())
        .map_err(|error| format!("could not load runtime native link inputs: {error}"))?;

    let compilation = DriverCompilationConfiguration::new(
        product.identity().clone(),
        product.identity().package().clone(),
        package.version().clone(),
        product.kind(),
        target,
        dependencies(product, target, destination)?,
        product.platform_services().to_vec(),
        native_links,
    )
    .with_runtime_roles(runtime_bindings(component));

    let standard_library = StandardLibraryRoot::try_new(standard_library)
        .ok_or_else(|| "runtime standard-library root is invalid".to_owned())?;

    let options = DriverOptions::new(
        WorkerBudget::default(),
        OutputFormat::Text,
        compilation,
        Some(standard_library),
        Vec::new(),
        PackageSourceAuthority::Ordinary,
    );

    let build = DriverProductConfiguration::new(
        DriverBackend::Llvm,
        BuildConfiguration::ObjectRelease,
        None,
        Vec::new(),
        output.to_path_buf(),
        false,
        product.outputs().to_vec(),
        inspections.to_vec(),
    );

    let result = run_build_request(&options, build, sources, |phase| {
        let activity = match phase {
            BuildPhase::Planning => "Planning",
            BuildPhase::ExportingInterface => "Exporting the interface for",
            BuildPhase::Checking => "Checking",
            BuildPhase::Emitting => "Emitting",
        };

        xtask::progress::message(&format!("{activity} the {} product", component.product()));
    });

    // The source of the runtime must have no warnings either.
    if result.exit_code() != std::process::ExitCode::SUCCESS || !result.diagnostics().is_empty() {
        let detail = result
            .sources()
            .and_then(|sources| crate::diagnostic_output::render_diagnostics(result.diagnostics(), sources))
            .unwrap_or_else(|| format!("{:?}", result.diagnostics()));

        return Err(format!("{} product build failed:\n{detail}", component.product()));
    }

    publish_outputs(product, output, destination)
}

fn selected_product(
    graph: &ProjectGraph,
    target: NativeTarget,
    component: BrayRuntimeComponent,
) -> Result<(&ProjectPackage, &ProjectProduct), String> {
    let target = target.identity();

    let plan = graph
        .build_plan(&target)
        .ok_or_else(|| format!("runtime project does not support target {}", target.as_str()))?;

    let selected = plan.products().iter().find_map(|identity| {
        let package = graph.package(identity.package())?;

        (package.role() == PackageRole::Root
            && package.identity().as_str() == component.package()
            && identity.name() == component.product())
        .then(|| {
            package
                .products()
                .iter()
                .find(|product| product.identity() == identity)
                .map(|product| (package, product))
        })?
    });

    selected.ok_or_else(|| format!("runtime project has no {} root product", component.product()))
}

/// Returns the interfaces of the runtime packages that a product depends on. They were published beside its archive.
fn dependencies(
    product: &ProjectProduct,
    target: NativeTarget,
    destination: &Path,
) -> Result<Vec<DriverDependencyInterface>, String> {
    let output = destination.parent().expect("runtime archive must have an output directory");

    product
        .dependencies()
        .iter()
        .map(|dependency| {
            let component = BrayRuntimeComponent::ALL
                .into_iter()
                .find(|component| component.package() == dependency.product().package().as_str())
                .ok_or_else(|| {
                    format!("runtime project has no component {}", dependency.product().package().as_str())
                })?;

            let artifact = |kind| component.artifact_path(output, target, kind);

            Ok(DriverDependencyInterface::new(
                dependency.product().package().clone(),
                InterfaceProductIdentity::try_new(dependency.product().name())
                    .expect("a project product has a valid name"),
                artifact(TargetOutputKind::PackageInterface),
                Some(artifact(TargetOutputKind::PackageImplementation)),
            ))
        })
        .collect()
}

fn runtime_bindings(component: BrayRuntimeComponent) -> Vec<RuntimeRoleSourceBinding> {
    RuntimeAbiRole::ALL
        .into_iter()
        .filter(|role| role.source_artifact() == Some(component.role_artifact()))
        .filter_map(RuntimeAbiRole::source_binding)
        .collect()
}

fn publish_outputs(product: &ProjectProduct, output: &Path, archive_destination: &Path) -> Result<(), String> {
    for kind in product.outputs() {
        let artifact =
            bray_emitter::resolve_published_artifact(output, product.identity(), ArtifactKind::from(*kind), 0)
                .map_err(|error| format!("could not resolve bootstrap output {kind:?}: {error:?}"))?;

        let destination = match kind {
            TargetOutputKind::StaticLibrary => archive_destination.to_path_buf(),
            TargetOutputKind::PackageInterface
            | TargetOutputKind::PackageImplementation
            | TargetOutputKind::PackageNativeImplementation => {
                archive_destination.parent().unwrap_or_else(|| Path::new("")).join(
                    artifact
                        .path()
                        .file_name()
                        .ok_or_else(|| "bootstrap output has no file name".to_owned())?,
                )
            }
            unsupported => {
                return Err(format!("bootstrap manifest requests unsupported output {unsupported:?}"));
            }
        };

        fs::copy(artifact.path(), &destination)
            .map_err(|error| format!("could not publish bootstrap output {}: {error}", destination.display()))?;
    }

    Ok(())
}
