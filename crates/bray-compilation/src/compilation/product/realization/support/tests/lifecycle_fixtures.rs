use bray_codegen::CodegenTarget;
use bray_ir::{MirHelperReference, MirOperationKind, MirUnit, MirUnitId};

use crate::{CancellationToken, Compilation};

pub(super) fn generated_lifecycle(
    compilation: &Compilation,
    target: &CodegenTarget,
    reference: MirHelperReference,
    unit: u32,
) -> MirUnit {
    let instance = compilation
        .concrete_codegen_lifecycle(reference, target)
        .expect("lifecycle instance must realize");

    let reference = instance
        .generated_lifecycle_reference()
        .expect("generated lifecycle payload must be retained");

    compilation
        .codegen_generated_lifecycle_mir(instance.key(), reference, MirUnitId::new(unit), &CancellationToken::new())
        .expect("generated lifecycle MIR must realize")
}

/// Returns a frame body with the lifecycle work of its value ends composed into the frame.
pub(in crate::compilation) fn composed_lifecycle(compilation: &Compilation, mir: &MirUnit) -> MirUnit {
    let cancellation = CancellationToken::new();

    let context = crate::compilation::product::realization::synthetic::CompilationSyntheticLoweringContext::new(
        compilation,
        None,
        &cancellation,
    )
    .expect("the synthetic lowering context is valid");

    bray_lowering::expand_lifecycle_continuations(&context, mir)
        .expect("the lifecycle work of the body lowers")
        .expect("the body ends a value whose lifecycle can suspend")
}

pub(super) fn reachable_cleanup_operations(mir: &MirUnit, entry: bray_ir::MirBlockId) -> Vec<&MirOperationKind> {
    let mut operations = std::collections::BTreeMap::new();

    for id in bray_ir::reachable_blocks(mir, [entry], &Default::default()) {
        let block = mir.block(id).expect("cleanup block must exist");

        for id in block.operations() {
            let operation = mir.operation(*id).expect("cleanup operation must exist").kind();

            if matches!(operation, MirOperationKind::Cleanup { .. } | MirOperationKind::Destroy { .. }) {
                operations.insert(*id, operation);
            }
        }
    }

    operations.into_values().collect()
}

pub(super) fn standard_memory_request(source: &str, imported: bool) -> crate::CompilationRequest {
    use crate::test_support::{package_identity, source_inputs};

    if imported {
        return crate::CompilationRequest::new(package_identity(), source_inputs(&[source]))
            .with_dependency_interfaces([standard_memory_dependency()]);
    }

    crate::CompilationRequest::new(
        bray_symbols::PackageIdentity::try_new("std").expect("fixture package identity must be valid"),
        source_inputs(&[
            include_str!("../../../../../../../../standard-library/std/src/std.bray"),
            include_str!("../../../../../../../../standard-library/std/src/memory/pointer.bray"),
            include_str!("../../../../../../../../standard-library/std/src/memory/storage.bray"),
            include_str!("../../../../../../../../standard-library/std/src/memory/allocation.bray"),
            include_str!("../../../../../../../../standard-library/std/src/numeric/policy.bray"),
            include_str!("../../../../../../../../standard-library/std/src/numeric/limits.bray"),
            include_str!("../../../../../../../../standard-library/std/src/memory/buffer.bray"),
            include_str!("../../../../../../../../standard-library/std/src/memory/slot_buffer.bray"),
            include_str!("../../../../../../../../standard-library/std/src/memory/function.bray"),
            source,
        ]),
    )
    .with_standard_library_source_authority()
}

pub(super) fn standard_memory_dependency() -> crate::DependencyInterfaceInput {
    use crate::{Compilation, CompilationRequest, DependencyInterfaceInput, PackageInterfaceExportRequest};

    use bray_package_interface::{
        InterfaceLanguageRevision, InterfaceProductIdentity, InterfaceProductKind, InterfaceValidationLimits,
        InterfaceValidationPolicy, PackageImplementationArtifact, PackageInterfaceIdentity, ValidatedPackageInterface,
        encode_package_interface,
    };

    use std::sync::Arc;

    let package = bray_symbols::PackageIdentity::try_new("std").expect("standard package identity is valid");

    let product = InterfaceProductIdentity::try_new("library").expect("library product identity is valid");

    let identity = PackageInterfaceIdentity::try_new(
        package.clone(),
        crate::test_support::package_version(),
        product.clone(),
        InterfaceProductKind::Library,
        "public",
    )
    .expect("standard interface identity is valid");

    let provider = Compilation::load(
        CompilationRequest::with_options(
            package.clone(),
            crate::test_support::source_inputs(&[
                include_str!("../../../../../../../../standard-library/std/src/std.bray"),
                include_str!("../../../../../../../../standard-library/std/src/memory/pointer.bray"),
                include_str!("../../../../../../../../standard-library/std/src/memory/storage.bray"),
                include_str!("../../../../../../../../standard-library/std/src/memory/allocation.bray"),
                include_str!("../../../../../../../../standard-library/std/src/numeric/policy.bray"),
                include_str!("../../../../../../../../standard-library/std/src/numeric/limits.bray"),
                include_str!("../../../../../../../../standard-library/std/src/memory/buffer.bray"),
                include_str!("../../../../../../../../standard-library/std/src/memory/slot_buffer.bray"),
                include_str!("../../../../../../../../standard-library/std/src/memory/function.bray"),
            ]),
            crate::CompilationOptions::new(
                crate::WorkerBudget::serial(),
                bray_symbols::ProductKind::Library,
                crate::SelectedTarget::baseline(),
            ),
        )
        .with_standard_library_source_authority()
        .with_package_interface_export(PackageInterfaceExportRequest::new(identity, InterfaceLanguageRevision::new(0))),
    );

    assert!(
        !provider.check_diagnostics().has_errors(),
        "standard memory provider must check before export: {:?}",
        provider.check_diagnostics()
    );

    let bundle = provider
        .package_interface_export_bundle()
        .as_ref()
        .expect("provider export must resolve")
        .as_ref()
        .expect("provider export must succeed");

    let encoded = encode_package_interface(bundle).expect("standard interface must encode");
    let policy = InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0));

    let validated =
        ValidatedPackageInterface::try_new(encoded.bytes(), policy).expect("standard interface must validate");

    let implementation = PackageImplementationArtifact::try_new(
        &validated,
        bundle.surface(),
        bundle.semantics(),
        bundle.implementation_configuration().clone(),
        [],
        bundle.executable_templates().iter().cloned(),
        [],
        [],
        InterfaceValidationLimits::default(),
    )
    .expect("standard portable implementation must retain exported templates");

    DependencyInterfaceInput::new(package, product, "std.brayi", encoded.shared_bytes(), policy)
        .with_implementation_artifact("std.brayimpl", Arc::new(implementation))
}
