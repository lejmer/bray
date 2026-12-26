use std::sync::Arc;

use bray_package_interface::{
    InterfaceLanguageRevision, InterfaceValidationPolicy, test_support::EncodedSemanticTestInterface,
};
use bray_symbols::{PackageIdentity, PackageVersion};

use super::{
    compilation_with_sources_and_options, compilation_with_sources_product_and_worker_budget, native_library,
    package_identity, source_input,
};
use crate::{Compilation, CompilationOptions, CompilationRequest, DependencyInterfaceInput, WorkerBudget};

pub(crate) fn profile_context() -> crate::CompilationProfileContext {
    crate::CompilationProfileContext {
        package: bray_profile::ProfileText::of(
            &PackageIdentity::try_new("test.package").expect("fixture package identity is valid"),
        ),
        product: bray_profile::ProfileText::key("test"),
        target: bray_profile::ProfileText::of(
            &bray_target::TargetIdentity::try_new("test-target").expect("fixture target identity is valid"),
        ),
        cpu: bray_profile::ProfileText::key("test-cpu"),
    }
}

pub(crate) fn package_version() -> PackageVersion {
    PackageVersion::try_new("1.0.0").unwrap_or_else(|| panic!("test package version must be valid"))
}

pub(crate) fn compilation_with_target_profile(source: &str, profile: bray_target::TargetProfile) -> Compilation {
    compilation_with_sources_and_target_profile(&[source], profile)
}

pub(crate) fn compilation_with_sources_and_target_profile(
    sources: &[&str],
    profile: bray_target::TargetProfile,
) -> Compilation {
    let baseline = crate::SelectedTarget::baseline();

    let options = CompilationOptions::new(
        WorkerBudget::serial(),
        bray_symbols::ProductKind::Library,
        crate::SelectedTarget::new(profile, baseline.runtime_abi()),
    );

    compilation_with_sources_and_options(sources, options)
}

pub(crate) fn compilation_with_dependencies(
    source: &str,
    dependencies: impl IntoIterator<Item = DependencyInterfaceInput>,
) -> Compilation {
    let request = CompilationRequest::with_options(
        package_identity(),
        vec![source_input(source, 0)],
        CompilationOptions::default().with_native_link_inputs([native_library()]),
    )
    .with_dependency_interfaces(dependencies);

    Compilation::load(request)
}

pub(crate) fn encoded_semantic_dependency(fixture: &EncodedSemanticTestInterface) -> DependencyInterfaceInput {
    DependencyInterfaceInput::new(
        fixture.package.clone(),
        fixture.product.clone(),
        "dependency.brayi",
        Arc::<[u8]>::from(fixture.bytes.clone()),
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    )
}

pub(crate) fn compilation_with_product(source: &str, product_kind: bray_symbols::ProductKind) -> Compilation {
    compilation_with_sources_product_and_worker_budget(&[source], product_kind, WorkerBudget::serial())
}
