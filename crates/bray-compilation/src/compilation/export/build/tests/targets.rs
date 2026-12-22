//! An interface keeps the target facts that a declaration's checked contract and results relied on.

use bray_diagnostics::{
    DiagnosticArgValue, DiagnosticKind, DiagnosticLayoutMeasure, DiagnosticTargetDependency, DiagnosticTargetValue,
};

use crate::{Compilation, CompilationRequest};

use bray_symbols::{AnySymbolId, TargetDependency, TargetInput, TargetLayoutDependency};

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

        const func flag() -> bool
        {
            return NAMED;
        }
        "#,
    );

    assert_loads_only_on_its_target(&provider, PROVING_CALLER);

    let other = other_system_consumer(&provider, PROVING_CALLER);

    bray_testing::assert_goal_state_diagnostic_kind(
        other.check_diagnostics(),
        DiagnosticKind::BindingInterfaceTargetMismatch,
    );
}

#[test]
fn a_default_value_says_nothing_about_another_target() {
    let provider = provider(
        r#"
        const NAMED: bool = target.identity.SYSTEM == "{system}";

        func take(value: bool = NAMED)
            requires(value)
        {
        }
        "#,
    );

    let source = r#"
        module app;

        using example.package.api;

        func caller() { example.package.api.take(); }
    "#;

    let same = execution_consumer(&provider, source);

    assert!(same.check_diagnostics().is_empty(), "{:?}", same.check_diagnostics());

    bray_testing::assert_goal_state_diagnostic_kind(
        other_system_consumer(&provider, source).check_diagnostics(),
        DiagnosticKind::CheckingRequirementNotProven,
    );
}

#[test]
fn a_callee_target_property_reaches_the_caller_record() {
    let provider = provider(
        r#"
        const NAMED: bool = target.identity.SYSTEM == "{system}";

        const func inner() -> bool
        {
            return NAMED;
        }

        const func flag() -> bool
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
fn a_target_property_in_a_condition_rejects_the_import_on_another_target() {
    const REQUIRING: &str = r#"
        module app;

        using example.package.api.named;

        func caller(pos value: bool)
            requires(example.package.api.named(value = value))
        {
        }
    "#;

    const CREATING: &str = r#"
        module app;

        using example.package.api.Item;

        func caller() -> example.package.api.Item
        {
            return example.package.api.Item { value = true };
        }
    "#;

    const RELYING: &str = r#"
        module app;

        using example.package.api.Item;

        func caller(pos item: &example.package.api.Item) -> bool
            ensures(result)
        {
            return item.value;
        }
    "#;

    const IMPLEMENTING: &str = r#"
        module app;

        using example.package.api.Counted;

        struct Pair { first: u32; }

        impl PairCounted = Pair(example.package.api.Counted)
        {
            const func count() -> usize ensures(result == 1) executes(pure, total) { return 1; }
        }
    "#;

    const CONSTRAINED: &str = r#"
        module app;

        using example.package.api.Counted;

        func caller<T>(pos value: &T) -> usize
            with(T: example.package.api.Counted)
            ensures(result > 0)
        {
            return value.count();
        }
    "#;

    for (declaration, source) in [
        ("predicate named(value: bool) = value == NAMED;", REQUIRING),
        (
            "predicate named(value: bool) = inner(value = value); predicate inner(value: bool) = value == NAMED;",
            REQUIRING,
        ),
        (
            "predicate named(value: bool) = value == NAMED;
            func flag() -> bool ensures(named(value = result)) { return NAMED; }",
            CALLER,
        ),
        ("struct Item requires(self.value == NAMED) { value: bool; }", CREATING),
        ("struct Item requires(self.value == NAMED) { value: bool; }", RELYING),
        (
            "trait Counted requires(NAMED && self.count() > 0) { const func count() -> usize executes(pure, total); }",
            IMPLEMENTING,
        ),
        (
            "trait Counted requires(NAMED && self.count() > 0) { const func count() -> usize executes(pure, total); }",
            CONSTRAINED,
        ),
    ] {
        let provider = provider(&format!(
            "const NAMED: bool = target.identity.SYSTEM == \"{{system}}\";\n{declaration}"
        ));

        assert_loads_only_on_its_target(&provider, source);
    }
}

#[test]
fn a_portable_result_loads_on_another_target() {
    let provider = provider(
        r#"
        const FLAG: bool = 3 > 2;

        const func flag() -> bool
        {
            return FLAG;
        }
        "#,
    );

    let other = other_system_consumer(&provider, PROVING_CALLER);

    assert!(other.check_diagnostics().is_empty(), "{:?}", other.check_diagnostics());
}

#[test]
fn a_layout_in_a_result_loads_on_its_target_and_rejects_another_layout() {
    let provider = layout_provider();

    let source = r#"
        module app;

        using std.layout_fixture.pair_stride;

        func caller() -> usize
        {
            return std.layout_fixture.pair_stride();
        }
    "#;

    let same = execution_consumer(&provider, source);

    assert!(same.check_diagnostics().is_empty(), "{:?}", same.check_diagnostics());

    // A target without a code generator can't lay out types, and every supported target lays
    // out this pair the same way. So the other target's layout is given to the comparison.
    let owner = AnySymbolId::from(crate::test_support::source_function(&provider, "pair_stride"));
    let inputs = result_targets(&provider, owner);

    // The usize result also reads the pointer width.
    let layouts = inputs
        .as_slice()
        .iter()
        .filter_map(|input| match input {
            TargetInput::Layout(ty) => Some(*ty),
            TargetInput::Property(_) => None,
        })
        .collect::<Vec<_>>();

    let [pair] = layouts[..] else {
        panic!("the stride reads one layout: {inputs:?}");
    };

    let recorded = provider.target_dependency(TargetInput::Layout(pair)).expect("provider layout");

    let Some(TargetDependency::Layout(layout)) = recorded else {
        panic!("the provider target lays out its own types: {recorded:?}");
    };

    assert_eq!((layout.size(), layout.alignment(), layout.trailing()), (16, 8, None));

    // With u64 aligned to 4, the pair is 12 bytes.
    let other = TargetDependency::Layout(TargetLayoutDependency::new(pair, 12, 4, None));
    let diagnostics = provider.target_mismatch_diagnostics(owner, &[other]).expect("differing layout");

    let [mismatch] = diagnostics.iter().collect::<Vec<_>>()[..] else {
        panic!("one differing layout gives one error: {diagnostics:?}");
    };

    assert_eq!(mismatch.kind(), DiagnosticKind::BindingInterfaceTargetMismatch);

    let values = mismatch.args().iter().map(|argument| argument.value()).collect::<Vec<_>>();

    assert!(
        values.iter().any(|value| matches!(
            value,
            DiagnosticArgValue::TargetDependency(DiagnosticTargetDependency::Layout {
                measure: DiagnosticLayoutMeasure::Size,
                ..
            })
        )),
        "{values:?}"
    );

    assert!(
        values.contains(&&DiagnosticArgValue::TargetValue(DiagnosticTargetValue::Integer(12))),
        "{values:?}"
    );

    assert!(
        values.contains(&&DiagnosticArgValue::TargetValue(DiagnosticTargetValue::Integer(16))),
        "{values:?}"
    );
}

#[test]
fn a_trailing_layout_keeps_its_offset_and_element_stride() {
    let provider = layout_provider();
    let owner = AnySymbolId::from(crate::test_support::source_function(&provider, "trailing_bytes"));
    let inputs = result_targets(&provider, owner);

    let layouts = inputs
        .as_slice()
        .iter()
        .filter_map(|input| match input {
            TargetInput::Layout(ty) => provider.target_dependency(TargetInput::Layout(*ty)).expect("provider layout"),
            TargetInput::Property(_) => None,
        })
        .collect::<Vec<_>>();

    let [TargetDependency::Layout(layout)] = layouts[..] else {
        panic!("the trailing query reads one layout: {layouts:?}");
    };

    let trailing = layout.trailing().map(|trailing| (trailing.offset(), trailing.stride()));

    assert_eq!(trailing, Some((8, 8)));
}

#[test]
fn a_proof_from_the_size_limit_rejects_the_import_on_another_pointer_width() {
    let provider = provider(
        r#"
        func fits(pos values: &[u8]) -> bool
            ensures(result)
        {
            return values.length() <= 9223372036854775807;
        }
        "#,
    );

    let caller = r#"
        module app;

        using example.package.api.fits;

        func caller(pos values: &[u8]) -> bool
            ensures(result)
        {
            return example.package.api.fits(values);
        }
    "#;

    let same = execution_consumer(&provider, caller);

    assert!(same.check_diagnostics().is_empty(), "{:?}", same.check_diagnostics());

    let baseline = crate::SelectedTarget::baseline();
    let machine = baseline.profile().machine();

    let narrow = bray_target::TargetMachineProperties::try_new(
        machine.architecture(),
        machine.object_format(),
        machine.endianness(),
        std::num::NonZeroU16::new(32).expect("nonzero width"),
        std::num::NonZeroU32::new(4).expect("nonzero alignment"),
        machine.stack_alignment_bytes(),
    )
    .expect("32-bit machine properties must be valid");

    let identity = bray_target::TargetIdentity::try_new("narrow-test-target")
        .unwrap_or_else(|| panic!("narrow target identity must be valid"));

    let profile = bray_target::TargetProfile::try_new(identity, narrow, baseline.profile().properties().clone())
        .unwrap_or_else(|error| panic!("narrow target profile must be valid: {error:?}"));

    only_mismatch(&consumer_on(&provider, caller, profile));
}

/// Checks standard library sources with types whose layouts the tests query.
fn layout_provider() -> Compilation {
    let provider = super::fixtures::standard_library_compilation_with_options(
        [
            include_str!("../../../../../../../standard-library/std/src/std.bray"),
            include_str!("../../../../../../../standard-library/std/src/numeric/policy.bray"),
            include_str!("../../../../../../../standard-library/std/src/numeric/limits.bray"),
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

            @layout(c)
            struct Trailing
            {
                byte: u8;
                words: [u64; ..];
            }

            const STRIDE: usize = std.memory.stride_of<Pair>();
            const TRAILING: usize = trailing_layout_bytes();

            const func trailing_layout_bytes() -> usize
            {
                match std.memory.trailing_layout_of<Trailing>(count = 3)
                {
                    case Ok(layout) { return layout.bytes; }
                    case Error(_) { return 0; }
                }
            }

            func pair_stride() -> usize
            {
                return STRIDE;
            }

            func trailing_bytes() -> usize
            {
                return TRAILING;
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

    provider
}

/// Returns the target facts that a provider declaration's checked results read.
fn result_targets(provider: &Compilation, owner: AnySymbolId) -> bray_symbols::TargetInputs {
    provider
        .exported_targets(owner, &crate::CancellationToken::new())
        .expect("provider result targets")
}

/// Checks a provider whose source names the host system as `{system}`.
fn provider(source: &str) -> Compilation {
    let system = crate::SelectedTarget::baseline()
        .profile()
        .properties()
        .identity()
        .system()
        .to_owned();

    let provider = compilation(&format!("module api;\n{}", source.replace("{system}", &system)));

    assert!(provider.check_diagnostics().is_empty(), "{:?}", provider.check_diagnostics());

    provider
}

fn assert_loads_only_on_its_target(provider: &Compilation, source: &str) {
    let same = execution_consumer(provider, source);

    assert!(same.check_diagnostics().is_empty(), "{:?}", same.check_diagnostics());

    let other = other_system_consumer(provider, source);

    only_mismatch(&other);
}

/// Returns the one error that rejects an imported declaration.
fn only_mismatch(consumer: &Compilation) -> bray_diagnostics::Diagnostic {
    let mismatches = consumer
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.kind() == DiagnosticKind::BindingInterfaceTargetMismatch)
        .cloned()
        .collect::<Vec<_>>();

    let [mismatch] = &mismatches[..] else {
        panic!(
            "another target must reject the declaration once: {:?}",
            consumer.check_diagnostics()
        );
    };

    mismatch.clone()
}

/// Checks a consumer for the baseline target with another operating system.
fn other_system_consumer(provider: &Compilation, source: &str) -> Compilation {
    let properties = crate::SelectedTarget::baseline().profile().properties().clone();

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

    let baseline = crate::SelectedTarget::baseline();

    let identity = bray_target::TargetIdentity::try_new("alternate-test-target")
        .unwrap_or_else(|| panic!("alternate target identity must be valid"));

    let profile = bray_target::TargetProfile::try_new(identity, baseline.profile().machine().clone(), properties)
        .unwrap_or_else(|error| panic!("alternate target profile must be valid: {error:?}"));

    consumer_on(provider, source, profile)
}

/// Checks a consumer for another target profile with the baseline runtime ABI.
fn consumer_on(provider: &Compilation, source: &str, profile: bray_target::TargetProfile) -> Compilation {
    let baseline = crate::SelectedTarget::baseline();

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
