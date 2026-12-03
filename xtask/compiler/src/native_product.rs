use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use bray_compilation::{BuildConfiguration, Compilation, ProductEmissionInputs, SelectedTarget};
use bray_emitter::{
    ArtifactKind, ArtifactRequirement, EmissionRequest, EmissionStatus,
    ManagedFilesystemDestination, ManagedOutputDirectory, ReplacementPolicy, RequestedArtifact,
    RequestedArtifactDestination,
};
use bray_linker::{ExternalToolHost, LinkSearchPath, NativeExternalToolHost};
use bray_symbols::{ProductIdentity, ProductKind};
use bray_target::{NativeTarget, TargetOutputDescription, TargetOutputKind};
use bray_tooling::{load_runtime_artifact, native_linker};

pub(crate) fn compile_c_fixture(
    compiler: &Path,
    source: &Path,
    object: &Path,
    definitions: &[&str],
) -> Result<(), String> {
    let mut command = Command::new(compiler);

    command.args(["-std=c11", "-O2", "-c"]);

    command.args(
        definitions
            .iter()
            .map(|definition| format!("-D{definition}")),
    );

    if !cfg!(windows) {
        command.args(["-fPIC", "-pthread"]);
    }

    command.arg(source).arg("-o").arg(object);

    xtask::command::require_success(command, "compiling native C fixture").map(|_| ())
}

pub(crate) fn emit_executable(
    compilation: &Compilation,
    product: ProductIdentity,
    target: NativeTarget,
    runtime: &Path,
    output: &Path,
    additional_search_paths: impl IntoIterator<Item = LinkSearchPath>,
    map_output: Option<bray_linker::SystemLinkerMapOutput>,
) -> Result<(), String> {
    emit_executable_with_configuration(
        compilation,
        product,
        target,
        runtime,
        output,
        additional_search_paths,
        map_output,
        BuildConfiguration::Release,
    )
    .map(|_| ())
}

#[expect(
    clippy::too_many_arguments,
    reason = "native emission retains compilation, product, target, runtime, output, search paths, map, and build configuration"
)]
pub(crate) fn emit_executable_with_configuration(
    compilation: &Compilation,
    product: ProductIdentity,
    target: NativeTarget,
    runtime: &Path,
    output: &Path,
    additional_search_paths: impl IntoIterator<Item = LinkSearchPath>,
    map_output: Option<bray_linker::SystemLinkerMapOutput>,
    configuration: BuildConfiguration,
) -> Result<bray_compilation::NativeProductPlan, String> {
    emit_with_configuration(
        compilation,
        product,
        target,
        runtime,
        output,
        additional_search_paths,
        map_output,
        configuration,
        ProductKind::Executable,
        Arc::new(NativeExternalToolHost::default()),
    )
}

/// Emits a release executable whose native tools run through the given host.
pub(crate) fn emit_executable_through(
    host: Arc<dyn ExternalToolHost>,
    compilation: &Compilation,
    product: ProductIdentity,
    target: NativeTarget,
    runtime: &Path,
    output: &Path,
    additional_search_paths: impl IntoIterator<Item = LinkSearchPath>,
) -> Result<(), String> {
    emit_with_configuration(
        compilation,
        product,
        target,
        runtime,
        output,
        additional_search_paths,
        None,
        BuildConfiguration::Release,
        ProductKind::Executable,
        host,
    )
    .map(|_| ())
}

pub(crate) fn emit_library(
    compilation: &Compilation,
    product: ProductIdentity,
    target: NativeTarget,
    runtime: &Path,
    output: &Path,
) -> Result<(), String> {
    emit_with_configuration(
        compilation,
        product,
        target,
        runtime,
        output,
        [],
        None,
        BuildConfiguration::Release,
        ProductKind::Library,
        Arc::new(NativeExternalToolHost::default()),
    )
    .map(|_| ())
}

#[expect(
    clippy::too_many_arguments,
    reason = "native fixture emission retains its selected product and toolchain inputs"
)]
fn emit_with_configuration(
    compilation: &Compilation,
    product: ProductIdentity,
    target: NativeTarget,
    runtime: &Path,
    output: &Path,
    additional_search_paths: impl IntoIterator<Item = LinkSearchPath>,
    map_output: Option<bray_linker::SystemLinkerMapOutput>,
    configuration: BuildConfiguration,
    kind: ProductKind,
    host: Arc<dyn ExternalToolHost>,
) -> Result<bray_compilation::NativeProductPlan, String> {
    let (linked, artifact, output_kind) = match kind {
        ProductKind::Library => (
            bray_linker::LinkedProductKind::StaticLibrary,
            ArtifactKind::StaticLibrary,
            TargetOutputKind::StaticLibrary,
        ),
        ProductKind::Executable => (
            bray_linker::LinkedProductKind::Executable,
            ArtifactKind::Executable,
            TargetOutputKind::Executable,
        ),
        ProductKind::Test => unreachable!("native fixtures select an executable or library"),
    };

    let selected = SelectedTarget::for_native(target);
    let destination = managed_destination(output)?;

    let linker = native_linker(target, map_output, destination.root(), host).map_err(|error| {
        format!(
            "native linker is unavailable for {}: {error:?}",
            target.as_str()
        )
    })?;

    let runtime = load_runtime_artifact(
        runtime,
        selected.profile().identity(),
        selected.runtime_abi(),
    )
    .map_err(|error| format!("native runtime artifact is invalid: {error:?}"))?;

    let native = compilation
        .native_product_plan(
            product.clone(),
            configuration,
            Some(runtime),
            [],
            Some((linker.linker(), linked)),
        )
        .map_err(|error| {
            crate::diagnostic_output::failure_detail(
                format!("could not build native fixture product: {error:?}"),
                [Some(compilation.check_diagnostics()), error.diagnostics()]
                    .into_iter()
                    .flatten(),
                compilation.sources(),
            )
        })?;

    let native = native
        .as_ref()
        .clone()
        .with_additional_link_search_paths(additional_search_paths);

    let debug_companion = kind == ProductKind::Executable
        && configuration.requires_linked_debug_companion(target.object_format());

    let outputs = TargetOutputDescription::for_native(
        target,
        [output_kind, TargetOutputKind::RelocatableObject]
            .into_iter()
            .chain(debug_companion.then_some(TargetOutputKind::LinkedCompanion)),
    );

    let request = EmissionRequest::try_new(
        product,
        kind,
        native.executable_host().cloned(),
        selected.profile().identity().clone(),
        RequestedArtifactDestination::FilesystemDirectory(destination),
        [
            RequestedArtifact::new(artifact, ArtifactRequirement::Required),
            RequestedArtifact::new(
                ArtifactKind::RelocatableObject,
                ArtifactRequirement::Optional,
            ),
        ]
        .into_iter()
        .chain(debug_companion.then_some(RequestedArtifact::new(
            ArtifactKind::LinkedCompanion,
            ArtifactRequirement::Required,
        ))),
        ReplacementPolicy::ReplaceExisting,
    )
    .map_err(|error| format!("native fixture emission request is invalid: {error:?}"))?
    .with_storage_profile(configuration.as_str());

    let inputs = ProductEmissionInputs::new(&outputs).with_native_product(&native, linker.linker());

    let outcome = compilation.emit_product(request, inputs).map_err(|error| {
        crate::diagnostic_output::failure_detail(
            format!("native fixture emission failed: {:?}", error.kind()),
            [compilation.check_diagnostics(), error.diagnostics()],
            compilation.sources(),
        )
    })?;

    if matches!(outcome.status(), EmissionStatus::Complete) {
        return Ok(native);
    }

    Err(crate::diagnostic_output::failure_detail(
        format!(
            "native fixture emission did not complete: {:?}",
            outcome.status()
        ),
        [outcome.diagnostics()],
        compilation.sources(),
    ))
}

pub(crate) fn managed_destination(output: &Path) -> Result<ManagedFilesystemDestination, String> {
    let root = output
        .parent()
        .filter(|root| !root.as_os_str().is_empty())
        .ok_or_else(|| {
            format!(
                "native output directory has no storage root: {}",
                output.display()
            )
        })?;

    let directory = output
        .file_name()
        .and_then(|directory| directory.to_str())
        .and_then(ManagedOutputDirectory::try_new)
        .ok_or_else(|| format!("native output directory is invalid: {}", output.display()))?;

    Ok(ManagedFilesystemDestination::new(root, directory))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn native_outputs_share_storage_in_their_parent_build_directory() {
        let destination = super::managed_destination(Path::new("build/native/release"))
            .expect("fixture `super::managed_destination` call must succeed");

        assert_eq!(destination.root(), Path::new("build/native"));
        assert_eq!(destination.directory(), Path::new("build/native/release"));
    }
}
