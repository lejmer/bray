use super::support::compilation::{codegen_compilation, source_request_with_runtime, test_product_identity};
use super::support::linker::{test_linked_product, test_linker};
use crate::{CompilationOptions, PackageInterfaceExportRequest, ProductEmissionInputs, SelectedTarget, WorkerBudget};
use bray_emitter::{
    ArtifactKind, ArtifactRequirement, EmissionRequest, EmissionStatus, ReplacementPolicy, RequestedArtifact,
    RequestedArtifactDestination,
};
use bray_package_interface::{
    InterfaceLanguageRevision, InterfaceProductIdentity, InterfaceProductKind, PackageInterfaceIdentity,
};
use bray_symbols::ProductKind;
use bray_target::{TargetOutputDescription, TargetOutputKind, TargetOutputName};

#[test]
#[ignore = "tier:native"]
fn a_library_without_generated_code_publishes_its_native_implementation() {
    let identity = PackageInterfaceIdentity::try_new(
        crate::test_support::package_identity(),
        crate::test_support::package_version(),
        InterfaceProductIdentity::try_new("application").expect("interface product identity must be valid"),
        InterfaceProductKind::Library,
        "public",
    )
    .expect("package interface identity must be valid");

    let request = source_request_with_runtime(
        &["module app;\n"],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline()),
    )
    .with_package_interface_export(PackageInterfaceExportRequest::new(identity, InterfaceLanguageRevision::new(0)));

    let (_, compilation) = codegen_compilation(request);

    let linker = test_linker();

    let plan = compilation
        .native_product_plan(
            test_product_identity(),
            crate::BuildConfiguration::Development,
            None,
            [],
            Some((&linker, test_linked_product(ProductKind::Library))),
        )
        .expect("a library without generated code must have a native plan");

    assert!(plan.units().is_empty());

    let profile = compilation.selected_target().target().profile().clone();

    let name = TargetOutputName::try_new(TargetOutputKind::PackageNativeImplementation, "", "-native.brayimpl")
        .expect("native implementation name must be valid");

    let outputs =
        TargetOutputDescription::try_new(profile.clone(), [name]).expect("native implementation output must be valid");

    let destination = bray_testing::temporary_directory();

    let request = EmissionRequest::try_new(
        test_product_identity(),
        ProductKind::Library,
        None,
        profile.identity().clone(),
        RequestedArtifactDestination::FilesystemDirectory(destination.path().into()),
        [RequestedArtifact::new(
            ArtifactKind::PackageNativeImplementation,
            ArtifactRequirement::Required,
        )],
        ReplacementPolicy::RequireAbsent,
    )
    .expect("native implementation request must be valid");

    let mut inputs = ProductEmissionInputs::new(&outputs).with_native_codegen(&plan);

    if let Some(linking) = plan.link() {
        inputs = inputs.with_linking(&linker, linking);
    }

    let outcome = compilation
        .emit_product(request, inputs)
        .expect("a library without generated code must emit its native implementation");

    assert!(matches!(outcome.status(), EmissionStatus::Complete));

    let [artifact] = outcome.artifacts().artifacts() else {
        panic!("only the native implementation must be published");
    };

    assert_eq!(artifact.id().kind(), ArtifactKind::PackageNativeImplementation);

    let path = outcome
        .generation()
        .and_then(|generation| generation.artifact_path(artifact.id()))
        .expect("the published native implementation must have a path");

    assert!(path.is_file());
}
