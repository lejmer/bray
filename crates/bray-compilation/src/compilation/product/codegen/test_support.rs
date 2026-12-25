//! Products that import a package, and their concrete code generation instances.

use std::sync::Arc;

use bray_codegen::CodegenOptions;
use bray_package_interface::{
    InterfaceLanguageRevision, InterfaceProductIdentity, InterfaceProductKind, InterfaceValidationLimits,
    InterfaceValidationPolicy, PackageImplementationArtifact, PackageInterfaceIdentity, encode_package_interface,
};
use bray_symbols::PackageIdentity;

use super::super::specialization::ConcreteCodegenReachability;
use crate::fact::CancellationToken;

pub(in crate::compilation::product) fn reachability_for_compilation(
    compilation: &crate::Compilation,
    options: CodegenOptions,
) -> ConcreteCodegenReachability {
    let cancellation = CancellationToken::new();

    let target = compilation.selected_target().target().codegen_target().expect("test target");

    let semantic = compilation.product_semantics().expect("product semantics");

    let roots = compilation
        .product_root_instances(semantic.value(), None, &target, &cancellation)
        .expect("root instances");

    compilation
        .codegen_reachability(roots, None, &target, options, false, &cancellation)
        .expect("reachability must close")
}

pub(in crate::compilation::product) fn imported_consumer(
    library_source: &str,
    consumer_source: &str,
) -> crate::Compilation {
    imported_consumer_with_native_inputs(library_source, consumer_source, &[])
}

pub(in crate::compilation::product) fn imported_consumer_with_native_inputs(
    library_source: &str,
    consumer_source: &str,
    native_links: &[bray_symbols::NativeLinkRequirement],
) -> crate::Compilation {
    let consumer = unchecked_imported_consumer(library_source, consumer_source, native_links);

    assert!(consumer.check_diagnostics().is_empty(), "{:#?}", consumer.check_diagnostics());

    consumer
}

/// Compiles a product that imports a library, and leaves its errors to the caller.
pub(in crate::compilation::product) fn unchecked_imported_consumer(
    library_source: &str,
    consumer_source: &str,
    native_links: &[bray_symbols::NativeLinkRequirement],
) -> crate::Compilation {
    let package = PackageIdentity::try_new("example.dependency").expect("package identity");
    let product = InterfaceProductIdentity::try_new("library").expect("product identity");

    let identity = PackageInterfaceIdentity::try_new(
        package.clone(),
        crate::test_support::package_version(),
        product.clone(),
        InterfaceProductKind::Library,
        "public",
    )
    .expect("interface identity");

    let revision = InterfaceLanguageRevision::new(0);
    let export = crate::PackageInterfaceExportRequest::new(identity, revision);

    let library = crate::Compilation::load(
        crate::CompilationRequest::with_options(
            package.clone(),
            vec![crate::test_support::source_input(library_source, 0)],
            crate::CompilationOptions::new(
                crate::WorkerBudget::serial(),
                bray_symbols::ProductKind::Library,
                crate::SelectedTarget::baseline(),
            )
            .with_native_link_inputs(native_links.iter().cloned()),
        )
        .with_package_interface_export(export)
        .with_dependency_interfaces([crate::test_support::runtime_standard_library_dependency(
            &crate::SelectedTarget::baseline(),
        )]),
    );

    assert!(!library.check_diagnostics().has_errors(), "{:#?}", library.check_diagnostics());

    let bundle = library
        .package_interface_export_bundle()
        .expect("export bundle")
        .as_ref()
        .expect("valid export");

    let interface = encode_package_interface(bundle).expect("encoded interface");
    let policy = InterfaceValidationPolicy::new(revision);

    let implementation =
        PackageImplementationArtifact::try_from_export_bundle(&interface, bundle, InterfaceValidationLimits::default())
            .expect("implementation artifact");

    let dependency =
        crate::DependencyInterfaceInput::new(package, product, "dependency.brayi", interface.shared_bytes(), policy)
            .with_implementation_artifact("dependency.brayimpl", Arc::new(implementation));

    crate::Compilation::load(
        crate::CompilationRequest::with_options(
            crate::test_support::package_identity(),
            vec![crate::test_support::source_input(consumer_source, 0)],
            crate::CompilationOptions::new(
                crate::WorkerBudget::serial(),
                bray_symbols::ProductKind::Executable,
                crate::SelectedTarget::baseline(),
            )
            .with_native_link_inputs(native_links.iter().cloned()),
        )
        .with_dependency_interfaces([
            dependency,
            crate::test_support::runtime_standard_library_dependency(&crate::SelectedTarget::baseline()),
        ]),
    )
}
