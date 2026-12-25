use std::fs;
use std::path::{Path, PathBuf};

use bray_base::NonEmptySharedStr;
use bray_compilation::{BuildConfiguration, WorkerBudget};
use bray_driver::{
    BuildPhase, DriverBackend, DriverCompilationConfiguration, DriverDependencyInterface, DriverInspectionArtifact, DriverOptions,
    DriverProductConfiguration, OutputFormat, run_build_request,
};
use bray_emitter::ArtifactKind;
use bray_package_interface::InterfaceProductIdentity;
use bray_project::{PackageRole, ProjectGraph, ProjectPackage, ProjectProduct, load_project_graph};
use bray_runtime_interface::{RuntimeAbiRole, RuntimeRoleSourceBinding};
use bray_standard_library::{PackageSourceAuthority, StandardLibraryRoot};
use bray_symbols::{NativeLinkKind, NativeLinkRequirement};
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};

#[derive(Clone, Copy)]
pub(super) enum BrayRuntimeComponent {
    Bootstrap,
    Observation,
    TestHost,
}

impl BrayRuntimeComponent {
    pub(super) const ALL: [Self; 3] = [Self::Bootstrap, Self::Observation, Self::TestHost];

    const fn package(self) -> &'static str {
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

/// Builds the trusted bootstrap and its selected native dependencies for a Rust host.
/// Returns libraries that the host must supply in addition to the completed archive.
pub fn build(root: &Path, target: NativeTarget, destination: &Path) -> Result<Vec<NativeLinkRequirement>, String> {
    build_components(root, target, &[(BrayRuntimeComponent::Bootstrap, destination)], &[])?;

    let output = destination.parent().expect("bootstrap archive must have an output directory");

    complete_rust_host_archive(root, target, output, destination)
}

/// Names the file in a Rust host bootstrap directory that lists one Cargo `rustc-link-lib` value
/// per line. The `bray-runtime` build script reads it with the `prebuilt-bootstrap` feature.
const RUST_HOST_LINKS_FILE_NAME: &str = "native-links";

/// Publishes the bootstrap of a built runtime bundle for a Rust host. The directory receives the
/// completed bootstrap archive, the foreign archives it needs, and the list of libraries that the
/// host must still link.
pub(super) fn publish_rust_host(
    root: &Path,
    target: NativeTarget,
    bundle: &Path,
    directory: &Path,
) -> Result<(), String> {
    match fs::remove_dir_all(directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("could not clear {}: {error}", directory.display())),
    }

    fs::create_dir_all(directory).map_err(|error| format!("could not create {}: {error}", directory.display()))?;

    let name = super::command::archive_file_name(target, super::command::RuntimeArchiveKind::Bootstrap);

    let destination = directory.join(&name);

    fs::copy(bundle.join(&name), &destination)
        .map_err(|error| format!("could not copy the bundle bootstrap archive: {error}"))?;

    let links = complete_rust_host_archive(root, target, bundle, &destination)?
        .iter()
        .map(|link| format!("{}\n", crate::native_archive::rust_native_link_argument(link)))
        .collect::<String>();

    let path = directory.join(RUST_HOST_LINKS_FILE_NAME);

    fs::write(&path, links).map_err(|error| format!("could not write {}: {error}", path.display()))
}

/// Adds the standard library objects that the bootstrap archive at `destination` selects, and stages
/// the foreign archives it needs beside it. `components` holds the bootstrap package implementation.
/// Returns the libraries that a Rust host must link in addition to the completed archive.
fn complete_rust_host_archive(
    root: &Path,
    target: NativeTarget,
    components: &Path,
    destination: &Path,
) -> Result<Vec<NativeLinkRequirement>, String> {
    let output = destination.parent().expect("bootstrap archive must have an output directory");

    let owned = bray_package_interface::PackageArtifactInput::file(
        BrayRuntimeComponent::Bootstrap.artifact_path(components, target, TargetOutputKind::PackageImplementation),
        None,
    )
    .load_implementation()
    .map_err(|error| format!("bootstrap implementation could not load: {error:?}"))?;

    let standard_library = standard_library_directory(root, target);

    // The foreign runtime host observes the selected-target clock directly. Its
    // ABI reference is not an import of the owned Bray bootstrap package.
    let clock_symbol =
        target.object_symbol_name(bray_runtime_interface::PlatformServiceRole::ClockMonotonicNow.native_symbol());

    let clock = bray_symbols::NativeSymbolContract::new(
        bray_symbols::NativeSymbolIdentity::Name(
            NonEmptySharedStr::try_new(clock_symbol.as_ref()).expect("the clock ABI symbol is nonempty"),
        ),
        None,
        bray_symbols::NativeSymbolBinding::Strong,
        bray_symbols::NativeSymbolPresence::Required,
    );

    let (inputs, mut links) =
        crate::native_package::standard_library_inputs(&[owned], target, &standard_library, [clock], output)?;

    let archive = fs::read(destination).map_err(|error| format!("could not read bootstrap archive: {error}"))?;

    let mut members = crate::native_archive::archive_members(&archive);

    let archive_name = TargetOutputName::for_native(target.object_format(), TargetOutputKind::StaticLibrary);

    for input in inputs.into_iter().filter(|input| input.owner.is_none()) {
        let (kind, input) = (input.kind, input.path);

        match kind {
            bray_native_artifact::NativeUnitKind::Object => {
                members.push(
                    fs::read(&input)
                        .map_err(|error| format!("could not read bootstrap input {}: {error}", input.display()))?,
                );
            }
            bray_native_artifact::NativeUnitKind::OpaqueArchive => {
                // Preserve the foreign archive boundary, including COFF import-library members.
                let name = input
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.strip_prefix(archive_name.prefix()))
                    .and_then(|name| name.strip_suffix(archive_name.suffix()))
                    .expect("staged native archive must use target naming");

                links.push(NativeLinkRequirement::new(
                    NonEmptySharedStr::try_new(name).expect("native content digest must be non-empty"),
                    NativeLinkKind::Static,
                ));
            }
            bray_native_artifact::NativeUnitKind::Bitcode => {
                unreachable!("foreign host dependency selection must supply linkable objects")
            }
        }
    }

    let tool = bray_tooling::llvm_tool_path(bray_diagnostics::DiagnosticLlvmToolRole::Archiver)
        .map_err(|error| format!("bootstrap archiver is unavailable: {error}"))?;

    let bytes = crate::native_archive::archive_bytes(&tool, &members, "o")
        .map_err(|error| format!("could not pack bootstrap dependencies: {error}"))?;

    fs::write(destination, bytes).map_err(|error| format!("could not publish bootstrap archive: {error}"))?;

    Ok(links)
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

/// Returns the release product directory that `bray build` uses for one runtime component, so
/// its inspection files sit in the runtime workspace's own output root.
fn inspection_directory(
    workspace: &Path,
    graph: &ProjectGraph,
    target: NativeTarget,
    component: BrayRuntimeComponent,
) -> Result<PathBuf, String> {
    let identity = target.identity();

    let target_name = graph
        .targets()
        .iter()
        .find(|candidate| candidate.identity() == &identity)
        .map(|candidate| candidate.name())
        .ok_or_else(|| format!("runtime project does not support target {}", identity.as_str()))?;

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

    let selected = bray_compilation::SelectedTarget::for_native(target);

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
                .ok_or_else(|| format!("runtime project has no component {}", dependency.product().package().as_str()))?;

            let artifact = |kind| component.artifact_path(output, target, kind);

            Ok(DriverDependencyInterface::new(
                dependency.product().package().clone(),
                InterfaceProductIdentity::try_new(dependency.product().name()).expect("a project product has a valid name"),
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
