//! An interface keeps the target facts that a declaration's checked contract and results relied on.

use bray_diagnostics::{
    DiagnosticArgValue, DiagnosticKind, DiagnosticLayoutMeasure, DiagnosticTargetFact, DiagnosticTargetValue,
};
use bray_symbols::{AnySymbolId, TargetDependency, TargetInput, TargetLayoutDependency};

use crate::{Compilation, CompilationRequest};

use super::fixtures::{compilation, execution_consumer, execution_dependency};

const CALLER: &str = r#"
    module app;

    using example.package.api.flag;

    func caller() -> bool
    {
        return example.package.api.flag();
    }
"#;

const PROVING_CALLER: &str = r#"
    module app;

    using example.package.api.flag;

    func caller() -> bool
        ensures(result)
    {
        return example.package.api.flag();
    }
"#;

#[test]
fn a_target_property_in_a_result_rejects_the_import_on_another_target() {
    let provider = provider(
        r#"
        const NAMED: bool = target.identity.SYSTEM == "{system}";

        func flag() -> bool
        {
            return NAMED;
        }
        "#,
    );

    assert_loads_only_on_its_target(&provider, PROVING_CALLER);
}

#[test]
fn a_callee_target_property_reaches_the_caller_record() {
    let provider = provider(
        r#"
        const NAMED: bool = target.identity.SYSTEM == "{system}";

        func inner() -> bool
        {
            return NAMED;
        }

        func flag() -> bool
        {
            return inner();
        }
        "#,
    );

    assert_loads_only_on_its_target(&provider, PROVING_CALLER);
}

#[test]
fn recursive_functions_share_their_target_properties() {
    let provider = provider(
        r#"
        const NAMED: bool = target.identity.SYSTEM == "{system}";

        func even(pos count: u32) -> bool
        {
            if count == 0 {
                return NAMED;
            }

            return odd(count - 1);
        }

        func odd(pos count: u32) -> bool
        {
            if count == 0 {
                return false;
            }

            return even(count - 1);
        }
        "#,
    );

    assert_loads_only_on_its_target(
        &provider,
        r#"
        module app;

        using example.package.api.odd;

        func caller() -> bool
        {
            return example.package.api.odd(3);
        }
        "#,
    );
}

#[test]
fn a_target_property_in_a_contract_rejects_the_import_on_another_target() {
    let provider = provider(
        r#"
        const NAMED: bool = target.identity.SYSTEM == "{system}";

        func flag() -> bool
            ensures(result == NAMED)
        {
            return true;
        }
        "#,
    );

    assert_loads_only_on_its_target(&provider, CALLER);
}

#[test]
fn a_portable_result_loads_on_another_target() {
    let provider = provider(
        r#"
        const FLAG: bool = 3 > 2;

        func flag() -> bool
        {
            return FLAG;
        }
        "#,
    );

    let other = other_system_consumer(&provider, PROVING_CALLER);

    assert!(other.check_diagnostics().is_empty(), "{:?}", other.check_diagnostics());
}

/// Every supported target lays out types the same way, so the consumer compares a recorded layout that differs.
#[test]
fn a_recorded_layout_that_differs_rejects_the_import() {
    let provider = super::fixtures::standard_library_compilation_with_options(
        [
            include_str!("../../../../../../../standard-library/std/src/std.bray"),
            include_str!("../../../../../../../standard-library/std/src/numeric/policy.bray"),
            include_str!("../../../../../../../standard-library/std/src/memory/pointer.bray"),
            include_str!("../../../../../../../standard-library/std/src/memory/storage.bray"),
            include_str!("../../../../../../../standard-library/std/src/memory/allocation.bray"),
            r#"
            module std.layout_fixture;
            using std.memory;

            struct Pair
            {
                word: u64;
                byte: u8;
            }

            const STRIDE: usize = std.memory.stride_of<Pair>();

            func pair_stride() -> usize
            {
                return STRIDE;
            }
            "#,
        ],
        crate::CompilationOptions::new(
            crate::WorkerBudget::serial(),
            bray_symbols::ProductKind::Library,
            crate::SelectedTarget::baseline(),
        ),
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let owner = AnySymbolId::from(crate::test_support::source_function(&provider, "pair_stride"));
    let inputs = provider.result_target_inputs(owner).expect("provider result targets");

    // The usize result also reads the pointer width.
    let layouts = inputs
        .as_slice()
        .iter()
        .filter_map(|input| match input {
            TargetInput::Layout(ty) => Some(ty),
            TargetInput::Property(_) => None,
        })
        .collect::<Vec<_>>();

    let [pair] = layouts[..] else {
        panic!("the stride reads one layout: {inputs:?}");
    };

    let recorded = provider.target_dependency(TargetInput::Layout(*pair)).expect("provider layout");

    let Some(TargetDependency::Layout(layout)) = recorded else {
        panic!("the provider target lays out its own types: {recorded:?}");
    };

    assert_eq!((layout.size(), layout.alignment(), layout.stride()), (16, 8, 16));
    assert!(provider.target_mismatch_diagnostics(owner, &[TargetDependency::Layout(layout)]).expect("same layout").is_empty());

    // A target with 4-byte alignment for u64 gives the pair a stride of 12.
    let other = TargetDependency::Layout(TargetLayoutDependency::new(*pair, 12, 4, 12));
    let diagnostics = provider.target_mismatch_diagnostics(owner, &[other]).expect("differing layout");

    let [diagnostic] = diagnostics.iter().collect::<Vec<_>>()[..] else {
        panic!("one differing layout gives one error: {diagnostics:?}");
    };

    assert_eq!(diagnostic.kind(), DiagnosticKind::BindingInterfaceTargetMismatch);

    let values = diagnostic.args().iter().map(|argument| argument.value()).collect::<Vec<_>>();

    assert!(
        values.iter().any(|value| matches!(
            value,
            DiagnosticArgValue::TargetFact(DiagnosticTargetFact::Layout { measure: DiagnosticLayoutMeasure::Size, .. })
        )),
        "{values:?}"
    );

    assert!(values.contains(&&DiagnosticArgValue::TargetValue(DiagnosticTargetValue::Integer(12))), "{values:?}");
    assert!(values.contains(&&DiagnosticArgValue::TargetValue(DiagnosticTargetValue::Integer(16))), "{values:?}");
}

/// Checks a provider whose source names the host system as `{system}`.
fn provider(source: &str) -> Compilation {
    let system = crate::SelectedTarget::baseline().profile().properties().identity().system().to_owned();
    let provider = compilation(&format!("module api;\n{}", source.replace("{system}", &system)));

    assert!(provider.check_diagnostics().is_empty(), "{:?}", provider.check_diagnostics());

    provider
}

fn assert_loads_only_on_its_target(provider: &Compilation, source: &str) {
    let same = execution_consumer(provider, source);

    assert!(same.check_diagnostics().is_empty(), "{:?}", same.check_diagnostics());

    let other = other_system_consumer(provider, source);

    assert!(
        other
            .check_diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.kind() == DiagnosticKind::BindingInterfaceTargetMismatch),
        "another system must reject the interface: {:?}",
        other.check_diagnostics()
    );
}

/// Checks a consumer for the baseline target with another operating system.
fn other_system_consumer(provider: &Compilation, source: &str) -> Compilation {
    let baseline = crate::SelectedTarget::baseline();
    let properties = baseline.profile().properties();

    let platform = bray_target::TargetPlatformIdentity::try_new(
        properties.identity().vendor(),
        "alternate",
        properties.identity().environment(),
        properties.identity().abi(),
    )
    .unwrap_or_else(|| panic!("alternate platform identity must be valid"));

    let properties = bray_target::TargetProperties::new(
        platform,
        properties.scalars(),
        properties.atomics(),
        properties.abis(),
        properties.c_abi(),
        properties.address_spaces(),
        properties.alignments(),
        properties.operations(),
    );

    let identity = bray_target::TargetIdentity::try_new("alternate-test-target")
        .unwrap_or_else(|| panic!("alternate target identity must be valid"));

    let profile =
        bray_target::TargetProfile::try_new(identity, baseline.profile().machine().clone(), properties)
            .unwrap_or_else(|error| panic!("alternate target profile must be valid: {error:?}"));

    let options = crate::CompilationOptions::new(
        crate::WorkerBudget::serial(),
        bray_symbols::ProductKind::Library,
        crate::SelectedTarget::new(profile, baseline.runtime_abi()),
    );

    let request = CompilationRequest::with_options(
        crate::test_support::package_identity(),
        vec![crate::test_support::source_input(source, 0)],
        options,
    )
    .with_dependency_interfaces([execution_dependency(provider)]);

    Compilation::load(request).unwrap_or_else(|error| panic!("consumer must load: {error:?}"))
}
