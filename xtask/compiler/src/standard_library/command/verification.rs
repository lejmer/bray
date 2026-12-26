use bray_compilation::{Compilation, SelectedTarget};
use bray_project::load_standard_library_project_graph;
use bray_target::NativeTarget;

use super::core::{standard_library_product, standard_library_version};
use super::error::BuildError;
use xtask::workspace;

pub(super) fn verify(mut arguments: impl Iterator<Item = String>) -> Result<(), BuildError> {
    if let Some(argument) = arguments.next() {
        return Err(BuildError::UnexpectedArgument(argument));
    }

    xtask::progress::run("Checking standard library OS bindings", || {
        crate::standard_library::os_bindings::verify()
    })
    .map_err(BuildError::OsBindings)?;

    xtask::progress::run("Checking standard library Unicode data", || {
        crate::standard_library::unicode::data::verify()
    })
    .map_err(BuildError::UnicodeData)?;

    xtask::progress::run(
        "Checking standard library and runtime source for every native target",
        verify_source_targets,
    )?;

    let directory = xtask::workspace::scratch_directory("bray-standard-library-verification-")
        .map_err(BuildError::TemporaryDirectory)?;

    xtask::progress::run("Verifying the standard library bundle", || {
        crate::standard_library::conformance::verify(directory.path())
    })
}

fn verify_source_targets() -> Result<(), BuildError> {
    let root = workspace::root().map_err(BuildError::Workspace)?;
    let source = root.join("standard-library");

    let graph =
        load_standard_library_project_graph(&source).map_err(|error| BuildError::Project(format!("{error:?}")))?;

    let product = standard_library_product(&graph)?;
    let version = standard_library_version(&graph)?;

    let source_paths = product.sources().iter().map(|path| path.beneath(&source)).collect::<Vec<_>>();

    crate::standard_library::target::try_for_each_native_target_compilation(
        product,
        version,
        &source_paths,
        "standard library and runtime source",
        verify_source_target,
    )
}

fn verify_source_target(
    target: NativeTarget,
    selected: &SelectedTarget,
    compilation: &Compilation,
) -> Result<(), BuildError> {
    let diagnostics = compilation.check_diagnostics();

    if !diagnostics.is_empty() {
        return Err(BuildError::compilation_failed(
            selected.profile().identity().clone(),
            "the source of the standard library must have no warnings".to_owned(),
            [diagnostics],
            compilation.sources(),
        ));
    }

    let name = format!("{}-std", target.as_str());

    let library = crate::standard_library::dependency_input(compilation, &name)
        .map_err(|error| BuildError::conformance("cross-target-source", format!("{}: {error}", target.as_str())))?;

    crate::standard_library::interoperability::audit_target_module(target, selected, &library)?;

    crate::runtime_artifact::check_source(target, selected, &library)
        .map_err(|error| BuildError::conformance("cross-target-source", format!("{}: {error}", target.as_str())))
}
