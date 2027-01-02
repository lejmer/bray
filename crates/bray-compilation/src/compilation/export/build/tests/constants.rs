use std::sync::Arc;

use bray_bound_tree::CheckedTemplateKind;
use bray_package_interface::{
    InterfaceLanguageRevision, InterfaceProductIdentity, PackageImplementationArtifact, encode_package_interface,
};
use bray_source::{SourceIdentity, SourceInput, SourceVersion};
use bray_symbols::{ConstantValueKind, ExternalSymbolKey, ModulePathKey, PackageIdentity, SymbolKind, SymbolName};

use crate::{Compilation, CompilationRequest, DependencyInterfaceInput};

use super::fixtures::{compilation, execution_consumer, export, implementation_dependency, source_constant_value};

#[test]
fn initialized_protected_storage_round_trips_through_an_interface() {
    let provider = compilation(
        &[
            r#"
        trusted module api;

        using core.memory;
        struct State { count: u64; ready: bool; }
        static STATE: Uninit<State> = kept<State>({ count = 23, ready = true });
        trusted const func protect<T>(pos value: T) -> Uninit<T>
            ensures(trusted core.memory.uninit_initialized<T>(storage = &result))
        {
            return kept<T>(value);
        }
    "#,
            crate::test_support::CLEANUP_TAKEOVER_SOURCE,
        ]
        .concat(),
    );

    assert!(provider.check_diagnostics().is_empty(), "{:?}", provider.check_diagnostics());

    let consumer = execution_consumer(
        &provider,
        r#"
        trusted module app;

        using core.memory;
        using example.package.api;

        trusted func main() -> u32 uses(unchecked_init)
        {
            let mut storage = example.package.api.protect<u32>(42);
            _ = core.memory.uninit_pointer<example.package.api.State>(&example.package.api.STATE);
            return trusted core.memory.move_initialized<u32>(&mut storage);
        }
    "#,
    );

    assert!(consumer.check_diagnostics().is_empty(), "{:?}", consumer.check_diagnostics());
}

#[test]
fn imported_constant_templates_preserve_materialization_checks() {
    let provider = compilation(
        r#"
        module api;
        struct Guard
        {
            value: i32;
            destruct() { panic("cleanup"); }
        }
        const TEXT: string = "ready";
        const func unchanged<T>(pos value: T) -> T { return value; }
    "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:?}", provider.check_diagnostics());

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;
        using example.package.api;
        const TEXT_COPY: string = example.package.api.TEXT;
        const BAD: example.package.api.Guard =
            example.package.api.unchanged<example.package.api.Guard>(
                example.package.api.Guard { value = 1, }
            );
    "#,
        [implementation_dependency(export(&provider))],
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        consumer.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingNonMaterializableConstant,
    );

    let rejected: Vec<_> = consumer
        .check_diagnostics()
        .by_kind(bray_diagnostics::DiagnosticKind::CheckingNonMaterializableConstant)
        .collect();

    assert_eq!(rejected.len(), 1, "{:?}", consumer.check_diagnostics());
    assert!(rejected[0].primary_span().is_some());
}

#[test]
fn an_imported_constant_function_changes_what_its_caller_owns() {
    let provider = compilation(
        "
        module api;
        struct Holder { mut item: &mut usize; }
        const func through(pos holder: &mut Holder, pos value: usize) { holder.item.* = value; }
        const func later(pos first: &mut usize, pos second: &mut usize) -> &mut usize { return second; }
        const func kept(pos value: usize = { let mut own: usize = 1; let held = &mut own; held.* += 1; yield own; }) -> usize
        {
            return value;
        }
        const func grown<T>(pos values: &mut [T], pos value: T) with(T: Copyable)
        {
            for item in mut values.* { item.* = value; }
        }
    ",
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let consumer = crate::test_support::compilation_with_dependencies(
        "
        module app;
        using example.package.api;
        const func six() -> usize
        {
            let mut values: [usize; 2] = [0, 0];
            let mut last: usize = 0;
            example.package.api.grown<usize>(&mut values[0..2], 1);
            let chosen = example.package.api.later(&mut values[0], &mut last);
            chosen.* = 2;
            let mut holder: example.package.api.Holder = { item = &mut values[1] };
            example.package.api.through(&mut holder, 1);
            return values[0] % 10 + values[1] % 10 + last % 10 + example.package.api.kept() % 10;
        }
        func main() -> i32 { let bytes: [u8; six()] = [0; 6]; return 0; }
    ",
        [implementation_dependency(export(&provider))],
    );

    assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());
}

#[test]
fn an_imported_constant_can_stand_for_a_callable() {
    let provider = compilation(
        "
        module api;
        const func add(pos value: usize) -> usize { return value % 100 + 1; }
        const func pick<T>(pos other: &T) -> const func(pos value: T) -> T with(T: Copyable)
        {
            return const lambda(pos value: T) -> T { return value; };
        }
        const func changed(
            pos value: usize,
            pos change: const func(pos value: usize) -> usize = const lambda(pos value: usize) -> usize { return value % 100 * 2; }
        ) -> usize
        {
            return change(value);
        }
        const ADD: const func(pos value: usize) -> usize = add;
        const TRIPLE: const func(pos value: usize) -> usize = const lambda(pos value: usize) -> usize { return value % 100 * 3; };
        trait Stepper
        {
            static const func base(pos value: usize) -> usize;
            static const func next(pos value: usize) -> usize { return value % 100 + 1; }
        }
        struct Doubler {}
        impl DoublerStepper = Doubler(Stepper) { static const func base(pos value: usize) -> usize { return value % 100 * 2; } }
        const func through<T>(pos value: usize) -> usize with(T: Stepper)
        {
            let base: const func(pos value: usize) -> usize = T.base;
            const FOLLOWING: const func(pos value: usize) -> usize = T(Stepper).next;
            return FOLLOWING(base(value));
        }
        const DOUBLE: const func(pos value: usize) -> usize = Doubler.base;
        const NEXT: const func(pos value: usize) -> usize = Doubler(Stepper).next;
        const LESSEN: const func(pos value: usize) -> usize requires(value > 0) =
            const lambda(pos value: usize) -> usize requires(value > 0) { return value - 1; };
    ",
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let dependency = implementation_dependency(export(&provider));
    let implementation = "using example.package.api.DoublerStepper;";

    for (import, value, expected) in [
        ("", "example.package.api.ADD(5)", 0),
        ("", "example.package.api.TRIPLE(2)", 0),
        ("", "example.package.api.LESSEN(7)", 0),
        ("", "example.package.api.pick<usize>(&1)(6)", 0),
        ("", "example.package.api.changed(3)", 0),
        ("", "example.package.api.DOUBLE(3)", 0),
        ("", "example.package.api.NEXT(5)", 0),
        (
            implementation,
            "example.package.api.through<example.package.api.Doubler>(2) % 100 + 1",
            0,
        ),
        (implementation, "example.package.api.through<example.package.api.Doubler>(2)", 1),
        ("", "example.package.api.LESSEN(0)", 1),
    ] {
        let consumer = crate::test_support::compilation_with_dependencies(
            &format!(
                "module app;
                using example.package.api;
                {import}
                const func six() -> usize {{ return {value}; }}
                func main() -> i32 {{ let bytes: [u8; six()] = [0; 6]; return 0; }}"
            ),
            [dependency.clone()],
        );

        assert_eq!(
            consumer.check_diagnostics().errors().count(),
            expected,
            "{value}: {:?}",
            consumer.check_diagnostics()
        );
    }
}

#[test]
fn imported_constant_code_runs_with_the_arguments_of_its_user() {
    let provider = compilation(
        "
        module api;
        struct Buffer<const N: usize>
        {
            items: [u8; { let mut total: usize = 0; for index in total..N { total += index; } yield total; }];
        }
        const func build<const N: usize>() -> usize with(N < 100)
        {
            const TOTAL: usize = { let mut total: usize = 0; for index in total..N { total += index; } yield total; };
            const ADD: const func(pos value: usize) -> usize = const lambda(pos value: usize) -> usize { return value % 100 + N; };
            return ADD(TOTAL);
        }
        trait Size
        {
            const SIZE: usize;
            static const func doubled() -> usize
            {
                const TOTAL: usize = { let mut total: usize = 0; for index in total..SIZE { total += 1; } yield total; };
                const ADD: const func(pos value: usize) -> usize =
                    const lambda(pos value: usize) -> usize { return value % 100 + SIZE % 100; };
                return ADD(TOTAL);
            }
        }
    ",
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let dependency = implementation_dependency(export(&provider));

    for (main, expected) in [
        ("let bytes: [u8; example.package.api.build<4>()] = [0; 10];", 0),
        ("let bytes: [u8; example.package.api.build<4>()] = [0; 9];", 1),
        ("let buffer: example.package.api.Buffer<4> = { items = [0; 6] };", 0),
        ("let buffer: example.package.api.Buffer<4> = { items = [0; 5] };", 1),
        ("let bytes: [u8; Low.doubled()] = [0; 6];", 0),
        ("let bytes: [u8; Low.doubled()] = [0; 7];", 1),
    ] {
        let consumer = crate::test_support::compilation_with_dependencies(
            &format!(
                "module app;
                using example.package.api;
                struct Low {{}}
                impl LowSize = Low(example.package.api.Size) {{ const SIZE: usize = 3; }}
                func main() -> i32 {{ {main} return 0; }}"
            ),
            [dependency.clone()],
        );

        assert_eq!(
            consumer.check_diagnostics().errors().count(),
            expected,
            "{main}: {:?}",
            consumer.check_diagnostics()
        );
    }
}

#[test]
fn constant_arguments_of_imported_declarations_depend_on_the_arguments_before_them() {
    let provider = compilation(
        "
        module api;
        struct Tagged<T, const VALUE: T> { inner: T; }
        struct Holder<T, const N: usize> { items: [T; N]; }
        impl Holder<E, COUNT>
        {
            static const func pick<const PLACES: [usize; COUNT]>() -> usize with(COUNT > 1) { return PLACES[1]; }
        }
        const func pick<T, const VALUE: T>() -> T with(T: Copyable) { return VALUE; }
        const func last<const N: usize, const VALUES: [usize; N]>() -> usize with(N > 0) { return VALUES[N - 1]; }
        overload choose = { choose_small, choose_large }
        const func choose_small<const N: u8>(pos value: i32) -> usize { return 1; }
        const func choose_large<const N: usize>(pos value: bool) -> usize { return N; }
    ",
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let dependency = implementation_dependency(export(&provider));

    for (main, expected) in [
        ("let bytes: [u8; example.package.api.pick<usize, 5>()] = [0; 5];", 0),
        ("let bytes: [u8; example.package.api.last<2, [7, 8]>()] = [0; 8];", 0),
        ("let bytes: [u8; example.package.api.Holder<u8, 2>.pick<[3, 4]>()] = [0; 4];", 0),
        ("let bytes: [u8; example.package.api.choose<300>(true)] = [0; 300];", 0),
        ("let tagged = example.package.api.Tagged<bool, true> { inner = false };", 0),
        ("example.package.api.pick<usize, true>();", 1),
        ("example.package.api.last<2, [7, 8, 9]>();", 1),
        ("example.package.api.Holder<u8, 2>.pick<[3, 4, 5]>();", 1),
    ] {
        let consumer = crate::test_support::compilation_with_dependencies(
            &format!("module app; using example.package.api; func main() -> i32 {{ {main} return 0; }}"),
            [dependency.clone()],
        );

        assert_eq!(
            consumer.check_diagnostics().errors().count(),
            expected,
            "{main}: {:?}",
            consumer.check_diagnostics()
        );
    }
}

#[test]
fn an_imported_constant_can_have_a_built_in_union_type() {
    assert_imported_constant(
        "const SHARED: Ordering = Ordering.Less;",
        "match example.package.api.SHARED { case Ordering.Less { yield true; } case _ { yield false; } }",
    );
}

#[test]
fn an_imported_constant_can_come_from_a_call_with_a_borrowed_value() {
    assert_imported_constant("const SHARED: bool = 1.equals(&1);", "example.package.api.SHARED");
}

#[test]
fn an_imported_constant_can_come_from_the_methods_of_an_ordering() {
    assert_imported_constant(
        "const SHARED: Ordering = Ordering.Equal.then(Ordering.Less).reverse();",
        "match example.package.api.SHARED { case Ordering.Greater { yield true; } case _ { yield false; } }",
    );
}

/// Checks that `condition` is true in a package that imports the module with `declaration`.
fn assert_imported_constant(declaration: &str, condition: &str) {
    let provider = compilation(&format!("module api;\n{declaration}\n"));

    assert!(provider.check_diagnostics().is_empty(), "{:?}", provider.check_diagnostics());

    let consumer = crate::test_support::compilation_with_dependencies(
        &format!("module app;\nusing example.package.api;\nconst HOLDS: bool = {condition};\n"),
        [implementation_dependency(export(&provider))],
    );

    assert!(consumer.check_diagnostics().is_empty(), "{:?}", consumer.check_diagnostics());

    let value = source_constant_value(&consumer, "HOLDS");

    assert_eq!(value.kind(), &ConstantValueKind::Boolean(true));
}

#[test]
fn an_exported_body_can_declare_constants() {
    let provider = compilation(
        r#"
        module api;

        func limit<T>() -> u32
        {
            const BASE: u32 = 6;
            const LIMIT: u32 = BASE + 1;

            let read = lambda() -> u32 { return LIMIT; };

            return read();
        }
    "#,
    );

    // The function and its lambda. The constants have no code of their own.
    assert_eq!(export(&provider).executable_templates().len(), 2);
}

#[test]
fn public_constant_callables_round_trip_as_implementation_bodies() {
    let compilation = compilation(
        r#"
            module math;

            const func selected(pos value: u8) -> u32
            {
                return value as u32;
            }
        "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.check_diagnostics()
    );

    let request = compilation
        .package_interface_export_request()
        .unwrap_or_else(|| panic!("constant export request must exist"));

    let bundle = compilation
        .build_package_interface_export_bundle(request)
        .unwrap_or_else(|error| panic!("constant export must build: {error:?}"));

    let bundle = bundle.as_ref();

    let interface =
        encode_package_interface(bundle).unwrap_or_else(|error| panic!("constant interface must encode: {error:?}"));

    let implementation = PackageImplementationArtifact::try_from_export_bundle(&interface, bundle)
        .unwrap_or_else(|error| panic!("constant implementation must encode: {error:?}"));

    let package_identity =
        PackageIdentity::try_new("example.package").unwrap_or_else(|| panic!("test package identity must be valid"));

    let package = ExternalSymbolKey::package(package_identity.clone());

    let module = ExternalSymbolKey::module(
        package.clone(),
        ModulePathKey::try_new(["math"]).unwrap_or_else(|_| panic!("test module path must be valid")),
    )
    .unwrap_or_else(|| panic!("test module key must be valid"));

    let callable = ExternalSymbolKey::named(
        module,
        SymbolKind::Function,
        SymbolName::try_new("selected").unwrap_or_else(|| panic!("test callable name must be valid")),
    )
    .unwrap_or_else(|| panic!("test callable key must be valid"));

    let owner = bundle
        .surface()
        .symbols()
        .symbol_by_external_key(&callable)
        .unwrap_or_else(|| panic!("constant callable must be exported"));

    let body = implementation
        .constant_callable_body(owner, bray_package_interface::InterfaceConstantCode::Body, bundle.surface())
        .unwrap_or_else(|error| panic!("constant body must decode: {error:?}"))
        .unwrap_or_else(|| panic!("constant body must be present"));

    assert_eq!(body.template().kind(), CheckedTemplateKind::ConstantCallableBody);

    let dependency = DependencyInterfaceInput::new(
        package_identity,
        InterfaceProductIdentity::try_new("library")
            .unwrap_or_else(|| panic!("provider product identity must be valid")),
        "provider.brayi",
        interface.shared_bytes(),
        InterfaceLanguageRevision::new(0),
    )
    .with_implementation_artifact("provider.brayimpl", Arc::new(implementation));

    let source = SourceInput::virtual_text(
        SourceIdentity::new(0),
        "consumer.bray",
        SourceVersion::new(0),
        r#"
            module app;

            using example.package.math.selected;

            const result: u32 = example.package.math.selected(37);
        "#,
    );

    let consumer = Compilation::load(
        CompilationRequest::new(
            PackageIdentity::try_new("consumer.package")
                .unwrap_or_else(|| panic!("consumer package identity must be valid")),
            vec![source],
        )
        .with_dependency_interfaces([dependency]),
    );

    assert!(consumer.check_diagnostics().is_empty(), "{:#?}", consumer.check_diagnostics());

    let value = source_constant_value(&consumer, "result");

    assert!(matches!(value.kind(), ConstantValueKind::Integer(integer) if integer.to_u64() == Some(37)));
}

#[test]
fn generic_constant_type_members_export_forwarded_self_results() {
    let provider = compilation(
        r#"
            module types;

            struct Container<T>
            {
                internal value: T?;

                static const func empty() -> Self
                {
                    return internal make_empty<T>();
                }

                static const func empty_with<U>() -> Self?
                {
                    return internal make_empty<T>();
                }
            }

            internal const func make_empty<T>() -> Container<T>
            {
                return
                {
                    value = none
                };
            }
        "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:#?}", provider.check_diagnostics());

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;
        using example.package.types;
        const DIRECT: example.package.types.Container<i32> =
            example.package.types.Container<i32>.empty();
        const OPTIONAL: example.package.types.Container<i32>? =
            example.package.types.Container<i32>.empty_with<bool>();
        "#,
        [implementation_dependency(export(&provider))],
    );

    let diagnostics = consumer.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let direct = source_constant_value(&consumer, "DIRECT");
    let optional = source_constant_value(&consumer, "OPTIONAL");
    let values = consumer.semantic_value_store().expect("consumer has its semantic values");

    let ConstantValueKind::NullablePresent(payload) = optional.kind() else {
        panic!("a forwarded optional Self must be present: {optional:?}");
    };

    assert_eq!(values.constant_value_data(*payload), direct.as_ref());

    let ConstantValueKind::Product(fields) = direct.kind() else {
        panic!("the imported generic method constructs its exact Self: {direct:?}");
    };

    let [field] = fields.as_ref() else {
        panic!("Container has one field");
    };

    assert_eq!(values.constant_value_data(field.1).kind(), &ConstantValueKind::NullableAbsent);
}

#[test]
fn imported_constant_tuple_projections_retain_checked_ordinals() {
    let provider = compilation(
        r#"
        module api;
        const func first(pos value: (bool, bool)) -> bool { return value.0; }
    "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let bundle = export(&provider);

    let interface = encode_package_interface(bundle).expect("fixture package interface must encode");

    let implementation = PackageImplementationArtifact::try_from_export_bundle(&interface, bundle)
        .expect("fixture from export bundle must succeed");

    let dependency = super::fixtures::execution_dependency(&provider)
        .with_implementation_artifact("provider.brayimpl", Arc::new(implementation));

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;
        using example.package.api;
        const VALUE: bool = example.package.api.first((false, true));
    "#,
        [dependency],
    );

    assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());

    assert_eq!(
        source_constant_value(&consumer, "VALUE").kind(),
        &ConstantValueKind::Boolean(false)
    );
}

#[test]
fn construction_inputs_preserve_nullable_constant_values_across_imports() {
    let provider = compilation(
        r#"
        module api;
        struct Holder { value: i32?; }
        union Choice { Some(value: i32?); None; }

        const func hold(pos value: i32) -> Holder { return { value = value }; }
        const func choose(pos value: i32) -> Choice { return Some(value = value); }
        const func optional(pos value: i32?) -> i32? { return value; }
        const VALUE: Holder = { value = 17 };
        const func forwarded(pos value: i32) -> i32? { return optional(value); }
    "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:?}", provider.check_diagnostics());

    let bundle = export(&provider);
    let artifact = encode_package_interface(bundle).expect("fixture package interface must encode");

    let implementation = PackageImplementationArtifact::try_from_export_bundle(&artifact, bundle)
        .expect("fixture from export bundle must succeed");

    let dependency = super::fixtures::execution_bundle_dependency(bundle)
        .with_implementation_artifact("provider.brayimpl", Arc::new(implementation));

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;
        using example.package.api;
        const DIRECT: example.package.api.Holder = { value = 23 };
        const HELD: example.package.api.Holder = example.package.api.hold(23);
        const CHOSEN: example.package.api.Choice = example.package.api.choose(23);
        const OPTIONAL: i32? = example.package.api.forwarded(23);
    "#,
        [dependency],
    );

    assert!(consumer.check_diagnostics().is_empty(), "{:?}", consumer.check_diagnostics());

    let values = consumer.semantic_value_store().expect("consumer has its semantic values");
    let direct = source_constant_value(&consumer, "DIRECT");
    let held = source_constant_value(&consumer, "HELD");
    let chosen = source_constant_value(&consumer, "CHOSEN");
    let optional = source_constant_value(&consumer, "OPTIONAL");

    assert_eq!(direct, held);

    let ConstantValueKind::Product(fields) = held.kind() else {
        panic!("hold must construct a product: {held:?}");
    };

    let [field] = fields.as_ref() else {
        panic!("Holder has one field");
    };

    assert_eq!(values.constant_value_data(field.1), optional.as_ref());

    let ConstantValueKind::Union { variant, fields } = chosen.kind() else {
        panic!("choose must construct a union: {chosen:?}");
    };

    let [field] = fields.as_ref() else {
        panic!("the selected alternative has one field");
    };

    let binding = consumer
        .binding_context(&consumer.state.cancellation)
        .expect("consumer declarations bind");

    let variant_name = binding
        .member_name((*variant).into())
        .expect("consumer resolves the imported union variant");

    assert_eq!(variant_name.map(|name| name.as_str()), Some("Some"));
    assert_eq!(values.constant_value_data(field.1), optional.as_ref());

    let ConstantValueKind::NullablePresent(payload) = optional.kind() else {
        panic!("the nullable argument must remain present: {optional:?}");
    };

    assert!(
        matches!(values.constant_value_data(*payload).kind(), ConstantValueKind::Integer(integer)
        if integer.to_u64() == Some(23))
    );
}

#[test]
fn repeated_array_constant_templates_round_trip_and_instantiate_in_consumers() {
    let provider = compilation(
        r#"
        module api;

        const COUNT: usize = 3;

        const VALUES: [i32; COUNT] = [7; COUNT];

        const func fill<const N: usize>() -> [i32; N]
        {
            return [9; N];
        }

        struct Buffer
        {
            values: [i32; 3] = [5; COUNT];
        }

        struct Repeated<const N: usize>
        {
            const VALUES: [i32; N] = [7; N];
        }
    "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:#?}", provider.check_diagnostics());

    let dependency = super::fixtures::implementation_dependency(export(&provider));

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;

        using example.package.api;

        const VALUES: [i32; 3] = example.package.api.VALUES;

        const GENERATED: [i32; 3] = example.package.api.fill<3>();

        const FIRST: i32 = GENERATED[2];

        const STATIC_LAST: i32 = VALUES[2];

        func main()
        {
            let buffer = example.package.api.Buffer
            {
            };

            assert(buffer.values[2] == 5);
        }
    "#,
        [dependency],
    );

    assert!(consumer.check_diagnostics().is_empty(), "{:#?}", consumer.check_diagnostics());

    for (name, expected) in [("FIRST", 9), ("STATIC_LAST", 7)] {
        let value = super::fixtures::source_constant_value(&consumer, name);

        assert!(matches!(value.kind(), bray_symbols::ConstantValueKind::Integer(value)
            if value == &bray_symbols::IntegerConstant::from_u64(expected)));
    }

    let lowered = consumer
        .lowered_unit(crate::test_support::source_function_body_key(&consumer, "main"))
        .expect("imported repeated-array defaults lower");

    assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());
}

#[test]
fn associated_constants_round_trip_with_arguments_and_trait_requirements() {
    let provider = compilation(
        r#"
        module api;

        struct Buffer<const N: usize>
        {
            const VALUE: usize = N;
            const VALUES: [i32; N] = [7; N];

            static const func read() -> usize
            {
                return N;
            }
        }

        impl Buffer<M>
        {
            const EXTRA: usize = M + 1;
            type Target = Buffer<M>;
            type Subject = Large;
        }

        const func indirect<const N: usize>() -> usize
        {
            return Buffer<N>.Target.read();
        }

        struct Wrapper<T>
        {
            const VALUE: usize = 3;
        }

        trait Capacity
        {
            const VALUE: usize;
            const DOUBLE: usize = VALUE + VALUE;
            const WRAPPED: usize = Wrapper<Self>.VALUE;
            const BORROWED: usize = Wrapper<&Self>.VALUE;
            const VALUES: [i32; VALUE] = [8; VALUE];
        }

        struct Small
        {
        }

        struct Large
        {
        }

        impl SmallCapacity = Small(Capacity)
        {
            const VALUE: usize = 2;
        }

        impl LargeCapacity = Large(Capacity)
        {
            const VALUE: usize = 5;
        }

        trait Project
        {
            type Target;
        }

        impl BufferProject = Buffer<M>(Project)
        {
            type Target = Small;
        }

        const func projected<T>() -> usize with(T: Project, T(Project).Target: Capacity)
        {
            return T(Project).Target(Capacity).VALUE;
        }

        trait Scale<const K: usize>
        {
            const VALUE: usize = K;
        }

        impl BufferScale = Buffer<M>(Scale<M>)
        {
        }

        const func scaled<T, const K: usize>() -> usize with(T: Scale<K>)
        {
            return T(Scale<K>).VALUE;
        }

        const func capacity<T>() -> usize with(T: Capacity)
        {
            return T(Capacity).VALUE;
        }

        const func fill<const N: usize>() -> [i32; N]
        {
            return Buffer<N>.VALUES;
        }
    "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:#?}", provider.check_diagnostics());

    let dependency = super::fixtures::implementation_dependency(export(&provider));

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;

        using example.package.api;
        using example.package.api.SmallCapacity;
        using example.package.api.LargeCapacity;
        using example.package.api.BufferScale;
        using example.package.api.BufferProject;

        const PROJECTED: usize = example.package.api.projected<example.package.api.Buffer<3>>();
        const ALIAS: usize = example.package.api.Buffer<3>.Target.VALUE;
        const ALIAS_CALL: usize = example.package.api.Buffer<3>.Target.read();
        const ALIAS_TRAIT: usize = example.package.api.Buffer<3>.Subject(example.package.api.Capacity).VALUE;
        const ALIAS_GENERIC: usize = example.package.api.indirect<5>();
        const FIRST: usize = example.package.api.Buffer<3>.VALUE;
        const SECOND: usize = example.package.api.Buffer<5>.VALUE;
        const EXTRA: usize = example.package.api.Buffer<5>.EXTRA;
        const ELEMENT: i32 = example.package.api.Buffer<3>.VALUES[2];
        const GENERATED: [i32; 5] = example.package.api.fill<5>();
        const LAST: i32 = GENERATED[4];
        const SMALL: usize = example.package.api.capacity<example.package.api.Small>();
        const LARGE: usize = example.package.api.capacity<example.package.api.Large>();
        const DEFAULT_ELEMENT: i32 = example.package.api.Small(example.package.api.Capacity).VALUES[1];
        const SCALED_FIRST: usize = example.package.api.scaled<example.package.api.Buffer<3>, 3>();
        const SCALED_SECOND: usize = example.package.api.scaled<example.package.api.Buffer<5>, 5>();
        const SELF_WRAPPED: usize = example.package.api.Small(example.package.api.Capacity).WRAPPED;
        const SELF_BORROWED: usize = example.package.api.Small(example.package.api.Capacity).BORROWED;
        const DOUBLED: usize = example.package.api.Large(example.package.api.Capacity).DOUBLE;

        func main()
        {
            let values: [i32; example.package.api.Buffer<3>.VALUE] = [7; example.package.api.Buffer<3>.VALUE];
            let copied: [i32; 3] = example.package.api.Buffer<3>.VALUES;
            let deferred: usize = example.package.api.projected<example.package.api.Buffer<3>>();

            assert(values[2] == copied[2]);
        }
    "#,
        [dependency],
    );

    assert!(
        !consumer.check_diagnostics().has_errors(),
        "{:#?}",
        consumer.check_diagnostics()
    );

    for (name, expected) in [
        ("PROJECTED", 2),
        ("ALIAS", 3),
        ("ALIAS_CALL", 3),
        ("ALIAS_TRAIT", 5),
        ("ALIAS_GENERIC", 5),
        ("FIRST", 3),
        ("SECOND", 5),
        ("EXTRA", 6),
        ("ELEMENT", 7),
        ("LAST", 7),
        ("SMALL", 2),
        ("LARGE", 5),
        ("SCALED_FIRST", 3),
        ("SCALED_SECOND", 5),
        ("DOUBLED", 10),
        ("SELF_WRAPPED", 3),
        ("SELF_BORROWED", 3),
        ("DEFAULT_ELEMENT", 8),
    ] {
        let value = super::fixtures::source_constant_value(&consumer, name);

        assert!(
            matches!(value.kind(), bray_symbols::ConstantValueKind::Integer(value)
            if value == &bray_symbols::IntegerConstant::from_u64(expected)),
            "{name}: {value:?}"
        );
    }

    let lowered = consumer
        .lowered_unit(crate::test_support::source_function_body_key(&consumer, "main"))
        .expect("imported associated constant references lower");

    assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());
}

#[test]
fn associated_constants_keep_provider_witnesses_for_imported_default_extents() {
    let provider = compilation(
        r#"
        module api;

        trait Capacity
        {
            const VALUE: usize;
            const VALUES: [i32; VALUE] = [8; VALUE];
        }

        struct Small
        {
        }

        impl ProviderCapacity = Small(Capacity)
        {
            const VALUE: usize = 2;
        }

        const func values() -> [i32; 2]
        {
            return Small(Capacity).VALUES;
        }
        "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:#?}", provider.check_diagnostics());

    let dependency = super::fixtures::implementation_dependency(export(&provider));

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;

        using example.package.api.Capacity;
        using example.package.api.Small;
        using example.package.api.values;

        impl ConsumerCapacity = example.package.api.Small(example.package.api.Capacity)
        {
            const VALUE: usize = 5;
        }

        const GENERATED: [i32; 2] = example.package.api.values();
        const ELEMENT: i32 = GENERATED[1];
        const CAPACITY: usize = example.package.api.Small(example.package.api.Capacity).VALUE;
        "#,
        [dependency],
    );

    assert!(consumer.check_diagnostics().is_empty(), "{:#?}", consumer.check_diagnostics());

    for (name, expected) in [("ELEMENT", 8), ("CAPACITY", 5)] {
        let value = super::fixtures::source_constant_value(&consumer, name);

        assert!(
            matches!(value.kind(), bray_symbols::ConstantValueKind::Integer(value) if value.to_u64() == Some(expected)),
            "{name}"
        );
    }
}

#[test]
fn constant_invocations_keep_saved_provider_proofs_after_import() {
    let provider = compilation(
        r#"
        module api;

        trait First
        {
            const VALUE: usize;

            static const func read(pos extra: usize) -> usize executes(pure, total);

            static const func read_default(pos extra: usize = VALUE) -> usize executes(pure, total)
            {
                return VALUE % 100 + extra % 100;
            }
        }

        trait Second
        {
            const VALUE: usize;
        }

        struct Small
        {
        }

        impl ProviderFirst = Small(First)
        {
            const VALUE: usize = 2;

            static const func read(pos extra: usize) -> usize executes(pure, total)
            {
                return VALUE % 100 + extra % 100;
            }
        }

        impl ProviderSecond = Small(Second)
        {
            const VALUE: usize = 3;
        }

        const func literal<T>() -> usize with(T: First, T: Second)
        {
            return 7;
        }

        const func sum<T>() -> usize with(T: First, T: Second)
        {
            return T(First).VALUE % 100 + T(Second).VALUE % 100;
        }

        const func generated<T>() -> [usize; T(First).VALUE]
            with(T: First, T: Second)
        {
            return [T(Second).VALUE; T(First).VALUE];
        }

        const func method<T>(pos defaulted: bool) -> usize with(T: First, T: Second)
        {
            if defaulted
            {
                return T(First).read_default();
            }

            return T(First).read(1);
        }

        const func selected_method(pos defaulted: bool) -> usize
        {
            return method<Small>(defaulted);
        }

        const PROVIDER_METHOD: usize = selected_method(false);
        const PROVIDER_DEFAULT: usize = selected_method(true);
        const CAPTURED: usize = sum<Small>();

        const func selected() -> usize
        {
            return sum<Small>();
        }

        const func values() -> [usize; 2]
        {
            return generated<Small>();
        }
        "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:#?}", provider.check_diagnostics());

    let provider_only = crate::test_support::compilation_with_dependencies(
        r#"
        module app;

        using example.package.api;

        const PROVIDER_METHOD: usize = example.package.api.selected_method(false);
        const PROVIDER_DEFAULT: usize = example.package.api.selected_method(true);
        "#,
        [super::fixtures::implementation_dependency(export(
            &provider,
        ))],
    );

    assert!(
        provider_only.check_diagnostics().is_empty(),
        "{:#?}",
        provider_only.check_diagnostics()
    );

    for checked in [&provider, &provider_only] {
        for (name, expected) in [("PROVIDER_METHOD", 3), ("PROVIDER_DEFAULT", 4)] {
            let value = super::fixtures::source_constant_value(checked, name);

            assert!(
                matches!(value.kind(), bray_symbols::ConstantValueKind::Integer(value)
                if value.to_u64() == Some(expected)),
                "{name}: {value:?}"
            );
        }
    }

    let dependency = super::fixtures::implementation_dependency(export(&provider));

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;

        using example.package.api.CAPTURED;
        using example.package.api.First;
        using example.package.api.Second;
        using example.package.api.Small;
        using example.package.api.generated;
        using example.package.api.literal;
        using example.package.api.method;
        using example.package.api.selected;
        using example.package.api.selected_method;
        using example.package.api.sum;
        using example.package.api.values;

        impl ConsumerFirst = example.package.api.Small(example.package.api.First)
        {
            const VALUE: usize = 4;

            static const func read(pos extra: usize) -> usize executes(pure, total)
            {
                return 5 + extra % 100;
            }
        }

        impl ConsumerSecond = example.package.api.Small(example.package.api.Second)
        {
            const VALUE: usize = 5;
        }

        const func selected_consumer() -> usize
        {
            return example.package.api.sum<example.package.api.Small>();
        }

        const func selected_consumer_method(pos defaulted: bool) -> usize
        {
            return example.package.api.method<example.package.api.Small>(defaulted);
        }

        const PROVIDER_METHOD: usize = example.package.api.selected_method(false);
        const PROVIDER_DEFAULT: usize = example.package.api.selected_method(true);
        const CONSUMER_METHOD: usize = selected_consumer_method(false);
        const CONSUMER_DEFAULT: usize = selected_consumer_method(true);
        const LITERAL: usize = example.package.api.literal<example.package.api.Small>();
        const SYMBOLIC: usize = example.package.api.CAPTURED;
        const PROVIDER: usize = example.package.api.selected();
        const CONSUMER: usize = selected_consumer();
        const PROVIDER_VALUES: [usize; 2] = example.package.api.values();
        const CONSUMER_VALUES: [usize; 4] = example.package.api.generated<example.package.api.Small>();
        const PROVIDER_ELEMENT: usize = PROVIDER_VALUES[1];
        const CONSUMER_ELEMENT: usize = CONSUMER_VALUES[3];
        "#,
        [dependency],
    );

    assert!(consumer.check_diagnostics().is_empty(), "{:#?}", consumer.check_diagnostics());

    for (name, expected) in [
        ("PROVIDER_METHOD", 3),
        ("PROVIDER_DEFAULT", 4),
        ("CONSUMER_METHOD", 6),
        ("CONSUMER_DEFAULT", 8),
        ("LITERAL", 7),
        ("SYMBOLIC", 5),
        ("PROVIDER", 5),
        ("CONSUMER", 9),
        ("PROVIDER_ELEMENT", 3),
        ("CONSUMER_ELEMENT", 5),
    ] {
        let value = super::fixtures::source_constant_value(&consumer, name);

        assert!(
            matches!(value.kind(), bray_symbols::ConstantValueKind::Integer(value) if value.to_u64() == Some(expected)),
            "{name}: {value:?}"
        );
    }
}

#[test]
fn a_constant_checks_a_requirement_on_a_parameter_of_the_enclosing_type() {
    let provider = compilation(
        r#"
        module api;

        struct Table<const N: usize>
        {
            count: usize;

            const construct counted(pos count: usize) -> Self
                requires(assert(count >= N, "the count covers the table"))
            {
                return { count = count, };
            }

            const func above(pos index: usize) -> usize
                requires(index > N, self.count + index <= 100)
            {
                return self.count + index;
            }
        }

        const LOCAL: usize = Table<4>.counted(5).above(6);
        "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:#?}", provider.check_diagnostics());

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;

        using example.package.api;

        const IMPORTED: usize = example.package.api.Table<4>.counted(5).above(6);
        "#,
        [super::fixtures::implementation_dependency(export(
            &provider,
        ))],
    );

    assert!(consumer.check_diagnostics().is_empty(), "{:#?}", consumer.check_diagnostics());

    for (checked, name) in [(&provider, "LOCAL"), (&consumer, "IMPORTED")] {
        let value = super::fixtures::source_constant_value(checked, name);

        assert!(
            matches!(value.kind(), bray_symbols::ConstantValueKind::Integer(value) if value.to_u64() == Some(11)),
            "{name}: {value:?}"
        );
    }
}

#[test]
fn trait_members_of_another_package_return_self_in_constants() {
    let provider = compilation(
        r#"
            module types;

            trait Same
                with(Self: Copyable)
            {
                const func same() -> Self { return self; }
            }

            impl EverySame = T(Same)
                with(T: Copyable)
            {
            }
        "#,
    );

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
            module app;

            using example.package.types;

            const same: u32 = (7 as u32).same();
        "#,
        [implementation_dependency(export(&provider))],
    );

    assert!(consumer.check_diagnostics().is_empty(), "{:#?}", consumer.check_diagnostics());

    let value = source_constant_value(&consumer, "same");

    assert!(matches!(value.kind(), ConstantValueKind::Integer(integer) if integer.to_u64() == Some(7)));
}

#[test]
fn a_constant_of_another_package_calls_a_method_of_a_calculated_value() {
    let provider = compilation(
        r#"
            module types;

            impl Distance = u32(Measured)
            {
            }

            trait Measured
                with(Self: Copyable)
            {
                const func same() -> Self { return self; }
            }

            const HALF: u32 = (LARGE >> 1).same();

            const LARGE: u32 = 14;
        "#,
    );

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
            module app;

            using example.package.types;

            const half: u32 = example.package.types.HALF;
        "#,
        [implementation_dependency(export(&provider))],
    );

    assert!(consumer.check_diagnostics().is_empty(), "{:#?}", consumer.check_diagnostics());

    let value = source_constant_value(&consumer, "half");

    assert!(matches!(value.kind(), ConstantValueKind::Integer(integer) if integer.to_u64() == Some(7)));
}
