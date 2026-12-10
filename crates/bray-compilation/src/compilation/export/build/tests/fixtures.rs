use std::sync::Arc;

use bray_package_interface::{
    InterfaceCallableContract, InterfaceIds, InterfaceLanguageRevision, InterfaceProductIdentity,
    InterfaceValidationPolicy, PackageInterfaceExportBundle, encode_package_interface,
};
use bray_runtime_interface::PlatformServiceBinding;
use bray_symbols::{CallableExecutionContract, PackageIdentity, ProductKind};
use bray_testing::test_source_inputs;

use crate::test_support::package_version;
use crate::{
    Compilation, CompilationOptions, CompilationProfileConfiguration, CompilationRequest, DependencyInterfaceInput,
    PackageInterfaceExportRequest, SelectedTarget, WorkerBudget,
};

/// Keep case failures readable while preserving their rendered condition and labels.
pub(super) fn diagnostic_messages(diagnostics: &bray_diagnostics::DiagnosticBag) -> String {
    let mut messages = Vec::new();

    for diagnostic in bray_messages::DiagnosticRenderer::english().render_bag(diagnostics) {
        messages.push(format!("{:?}: {}", diagnostic.code(), diagnostic.message()));
        messages.extend(diagnostic.labels().iter().map(|label| format!("  {}", label.message())));
    }

    messages.join("\n")
}

/// Every diagnostic with its code, location, message and labels, as a user reads them.
pub(super) fn rendered_diagnostics(diagnostics: &bray_diagnostics::DiagnosticBag) -> String {
    let mut lines = Vec::new();

    for diagnostic in bray_messages::DiagnosticRenderer::english().render_bag(diagnostics) {
        lines.push(format!(
            "{:?} {:?}: {}",
            diagnostic.code(),
            diagnostic.primary_span(),
            diagnostic.message()
        ));

        for label in diagnostic.labels() {
            lines.push(format!("  {:?}: {}", label.span(), label.message()));
        }

        for note in diagnostic.notes() {
            lines.push(format!("  note: {}", note.message()));
        }

        for related in diagnostic.related_locations() {
            lines.push(format!("  related {:?}: {}", related.span(), related.message()));
        }
    }

    lines.join(
        "
",
    )
}

/// Replaces a contract's execution evidence, so a test can forge or remove proofs.
pub(super) fn with_execution(
    contract: &InterfaceCallableContract,
    execution: CallableExecutionContract<InterfaceIds>,
) -> InterfaceCallableContract {
    InterfaceCallableContract::new(
        contract.owner().clone(),
        contract.contract().clone().with_execution_contract(execution),
    )
}

pub(super) fn execution_consumer(provider: &Compilation, source: &str) -> Compilation {
    crate::test_support::compilation_with_dependencies(source, [execution_dependency(provider)])
}

/// Checks a provider and a consumer of its execution interface, requiring both to be error-free.
#[track_caller]
pub(super) fn assert_execution_consumer_checks(provider: &str, consumer: &str) {
    let provider = compilation(provider);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let consumer = execution_consumer(&provider, consumer);

    assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());
}

pub(super) fn execution_dependency(provider: &Compilation) -> DependencyInterfaceInput {
    execution_bundle_dependency(export(provider))
}

pub(super) fn execution_bundle_dependency(bundle: &PackageInterfaceExportBundle) -> DependencyInterfaceInput {
    let artifact = encode_package_interface(bundle).expect("fixture package interface must encode");

    bundle_dependency(bundle, artifact.shared_bytes())
}

pub(super) fn implementation_dependency(bundle: &PackageInterfaceExportBundle) -> DependencyInterfaceInput {
    let artifact = encode_package_interface(bundle).expect("fixture package interface must encode");

    let implementation = bray_package_interface::PackageImplementationArtifact::try_from_export_bundle(
        &artifact,
        bundle,
        bray_package_interface::InterfaceValidationLimits::default(),
    )
    .expect("fixture from export bundle must succeed");

    bundle_dependency(bundle, artifact.shared_bytes())
        .with_implementation_artifact("provider.brayimpl", Arc::new(implementation))
}

fn bundle_dependency(bundle: &PackageInterfaceExportBundle, bytes: Arc<[u8]>) -> DependencyInterfaceInput {
    DependencyInterfaceInput::new(
        bundle.surface().identity().package().clone(),
        bundle.surface().identity().product().clone(),
        "provider.brayi",
        bytes,
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    )
}

pub(super) fn export(compilation: &Compilation) -> &Arc<PackageInterfaceExportBundle> {
    match compilation.package_interface_export_bundle() {
        Some(Ok(bundle)) => bundle,
        Some(Err(error)) => panic!(
            "test library interface must build: {error:?}; source diagnostics: {:#?}",
            compilation.check_diagnostics()
        ),
        None => panic!("test compilation must configure a library interface"),
    }
}

/// An `app` module contribution that a never-true `@target` gate removes from the package.
pub(super) const DISABLED_TARGET_GATED_MODULE: &str = r#"
@target(false)
module app;

func disabled() {}
"#;

pub(super) fn compilation(source: &str) -> Compilation {
    compilation_from_sources([source])
}

pub(super) fn compilation_from_sources<const N: usize>(sources: [&str; N]) -> Compilation {
    compilation_from_sources_for_product(sources, ProductKind::Library)
}

pub(super) fn compilation_from_sources_for_product<const N: usize>(
    sources: [&str; N],
    product_kind: ProductKind,
) -> Compilation {
    compilation_from_sources_for_product_with_platform_services(sources, product_kind, std::iter::empty())
}

pub(super) fn compilation_from_sources_for_product_with_platform_services<const N: usize>(
    sources: [&str; N],
    product_kind: ProductKind,
    platform_services: impl IntoIterator<Item = PlatformServiceBinding>,
) -> Compilation {
    compilation_from_sources_for_product_with_platform_services_and_worker_budget(
        sources,
        product_kind,
        platform_services,
        WorkerBudget::default(),
        None,
        [],
    )
}

pub(super) fn compilation_from_sources_for_product_with_platform_services_and_worker_budget<const N: usize>(
    sources: [&str; N],
    product_kind: ProductKind,
    platform_services: impl IntoIterator<Item = PlatformServiceBinding>,
    worker_budget: WorkerBudget,
    profile: Option<CompilationProfileConfiguration>,
    native_links: impl IntoIterator<Item = bray_symbols::NativeLinkRequirement>,
) -> Compilation {
    let package =
        PackageIdentity::try_new("example.package").unwrap_or_else(|| panic!("test package identity must be valid"));

    let product =
        InterfaceProductIdentity::try_new("library").unwrap_or_else(|| panic!("test product identity must be valid"));

    let identity = bray_package_interface::PackageInterfaceIdentity::try_new(
        package.clone(),
        package_version(),
        product,
        bray_package_interface::InterfaceProductKind::Library,
        "public",
    )
    .unwrap_or_else(|| panic!("test export identity must be valid"));

    let export = PackageInterfaceExportRequest::new(identity, InterfaceLanguageRevision::new(0));

    let sources = test_source_inputs("test", sources);

    let options = CompilationOptions::new(worker_budget, product_kind, SelectedTarget::default())
        .with_native_link_inputs(native_links);

    let request = CompilationRequest::with_options(package, sources, options)
        .with_platform_services(platform_services)
        .with_package_interface_export(export);

    let request = match profile {
        Some(profile) => request.with_profile(profile),
        None => request,
    };

    Compilation::load(request).unwrap_or_else(|error| panic!("test compilation must load: {error:?}"))
}

pub(super) use crate::test_support::source_constant_value;

/// The standard-library memory sources in dependency order.
pub(super) const MEMORY_SOURCES: [&str; 8] = [
    include_str!("../../../../../../../standard-library/std/src/std.bray"),
    include_str!("../../../../../../../standard-library/std/src/numeric/policy.bray"),
    include_str!("../../../../../../../standard-library/std/src/memory/pointer.bray"),
    include_str!("../../../../../../../standard-library/std/src/memory/storage.bray"),
    include_str!("../../../../../../../standard-library/std/src/memory/allocation.bray"),
    include_str!("../../../../../../../standard-library/std/src/numeric/limits.bray"),
    include_str!("../../../../../../../standard-library/std/src/memory/buffer.bray"),
    include_str!("../../../../../../../standard-library/std/src/memory/function.bray"),
];

/// Compiles the standard-library memory sources followed by `sources` as the `std` package.
pub(super) fn memory_library_compilation<'source>(sources: impl IntoIterator<Item = &'source str>) -> Compilation {
    standard_library_compilation(MEMORY_SOURCES.into_iter().chain(sources))
}

pub(super) fn standard_library_compilation(sources: impl IntoIterator<Item = impl AsRef<str>>) -> Compilation {
    standard_library_compilation_with_options(sources, CompilationOptions::default())
}

pub(super) fn standard_library_compilation_with_options(
    sources: impl IntoIterator<Item = impl AsRef<str>>,
    options: CompilationOptions,
) -> Compilation {
    let package =
        PackageIdentity::try_new("std").unwrap_or_else(|| panic!("standard-library package identity must be valid"));

    let product = InterfaceProductIdentity::try_new("library")
        .unwrap_or_else(|| panic!("standard-library product identity must be valid"));

    let identity = bray_package_interface::PackageInterfaceIdentity::try_new(
        package.clone(),
        package_version(),
        product,
        bray_package_interface::InterfaceProductKind::Library,
        "public",
    )
    .unwrap_or_else(|| panic!("standard-library export identity must be valid"));

    let export = PackageInterfaceExportRequest::new(identity, InterfaceLanguageRevision::new(0));

    let sources = test_source_inputs("standard", sources);

    let request = CompilationRequest::with_options(package, sources, options)
        .with_standard_library_source_authority()
        .with_package_interface_export(export);

    Compilation::load(request).unwrap_or_else(|error| panic!("standard-library compilation must load: {error:?}"))
}
