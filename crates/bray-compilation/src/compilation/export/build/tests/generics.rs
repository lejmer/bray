use bray_diagnostics::DiagnosticKind;
use bray_package_interface::{
    InterfaceLanguageRevision, InterfaceProductIdentity, InterfaceValidationPolicy, ValidatedPackageInterface,
    encode_package_interface,
};
use bray_source::{SourceIdentity, SourceInput, SourceVersion};
use bray_symbols::{
    AnySymbolId, CallableParameterDefaultValue, PackageIdentity, RuntimeDefaultTemplateReference,
    StaticStorageDuration, TypeExpressionTemplate,
};

use crate::test_support::source_function_body_key;
use crate::{Compilation, CompilationRequest, DependencyInterfaceInput};

use super::fixtures::{compilation, compilation_from_sources, execution_consumer, export, implementation_dependency};

#[test]
fn imported_generic_references_preserve_declared_argument_counts() {
    const REFERENCE_TYPE: &str = "func(pos value: bool, pos other: bool) -> bool";

    let provider = compilation(
        r#"
        module api;

        func identity<T, U>(pos value: T, pos other: U) -> T
            with(disposable<U>())
        {
            return value;
        }
    "#,
    );

    for (expression, ty, valid) in [
        ("example.package.api.identity<bool>", REFERENCE_TYPE, false),
        ("example.package.api.identity<bool, bool, bool>", REFERENCE_TYPE, false),
        ("example.package.api.identity<bool, bool>", REFERENCE_TYPE, true),
        ("example.package.api.identity<bool>(true, true)", "bool", true),
    ] {
        let source = format!(
            r#"
            module app;

            using example.package.api;

            func check()
            {{
                let value: {ty} = {expression};
            }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{source}\n{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                bray_diagnostics::DiagnosticKind::BindingGenericArgumentCountMismatch,
            );
        }
    }
}

#[test]
fn generic_application_recovery_preserves_imported_parameter_counts() {
    let provider = compilation(
        r#"
        module api;

        struct Boxed<T>
        {
            value: T;
        }

        callable action<T> = func(pos value: T) -> T;

        trait Marker<T>
        {
        }
    "#,
    );

    for (ty, valid) in [
        ("example.package.api.Boxed", false),
        ("example.package.api.Boxed<bool>", true),
        ("example.package.api.action", false),
        ("example.package.api.action<bool>", true),
        ("&view example.package.api.Marker", false),
        ("&view example.package.api.Marker<bool>", true),
    ] {
        let source = format!(
            r#"
            module app;

            using example.package.api;

            func check(pos value: {ty})
            {{
            }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{source}\n{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                bray_diagnostics::DiagnosticKind::BindingGenericArgumentCountMismatch,
            );
        }
    }
}

#[test]
fn abstract_trait_results_survive_package_interfaces() {
    let provider = compilation(
        r#"
        module api;

        trait Project
        {
            func project() -> &bool;

            func next() -> &Self
            {
                return &self;
            }
        }

        func forward<T>(pos value: &T, pos repeat: bool = false) -> &bool with(T: Project)
        {
            if repeat
            {
                return forward<T>(value, false);
            }

            return value.project();
        }

        func forward_loop<T>(pos value: &T, pos repeat: bool = false) -> &bool with(T: Project)
        {
            let mut current: &T = value;
            let mut pending = repeat;

            while pending
            {
                current = current.next();
                pending = false;
            }

            return current.project();
        }
    "#,
    );

    for forward in ["forward", "forward_loop"] {
        for (body, valid) in [
            (
                r#"
            func caller(pos value: &Holder) -> &bool
            {
                return example.package.api.forward(value, true);
            }
        "#,
                true,
            ),
            (
                r#"
            func caller() -> &bool
            {
                let local = Holder
                {
                    value = true,
                };

                return example.package.api.forward(&local, true);
            }
        "#,
                false,
            ),
        ] {
            let source = format!(
                r#"
            module app;

            using example.package.api.Project;
            using example.package.api.forward;

            struct Holder
            {{
                value: bool;
            }}

            impl HolderProject = Holder(example.package.api.Project)
            {{
                func project() -> &bool
                {{
                    return &self.value;
                }}
            }}

            {body}
        "#
            );

            let source = source.replace("api.forward", &format!("api.{forward}"));
            let consumer = execution_consumer(&provider, &source);

            let flow = crate::test_support::source_function_lowering(&consumer, "caller");

            if valid {
                assert!(!flow.diagnostics().has_errors(), "{source}: {:?}", flow.diagnostics());
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    flow.diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
                );
            }
        }
    }
}

#[test]
fn type_owned_callable_overloads_round_trip_through_package_interfaces() {
    assert_interface_round_trips(
        r#"
            module app;

            struct Value<T>
            {
                stored: T;

                internal construct single(pos value: T) -> Self
                {
                    return
                    {
                        stored = value
                    };
                }

                internal construct pair(pos first: T, pos second: T) -> Self
                    with(disposable<T>())
                {
                    return
                    {
                        stored = first
                    };
                }

                overload new =
                {
                    single,
                    pair
                }
            }
        "#,
    );
}

#[test]
fn generic_trait_implementations_round_trip_through_package_interfaces() {
    assert_interface_round_trips(
        r#"
            module app;

            trait Base
            {
            }

            trait Extension
            {
            }

            impl DefaultExtension = Subject(Extension)
                with(Subject: Base)
            {
            }
        "#,
    );
}

/// Checks a library, then encodes and validates its exported package interface.
#[track_caller]
fn assert_interface_round_trips(source: &str) {
    let compilation = compilation(source);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "unexpected diagnostics: {:#?}",
        compilation.check_diagnostics()
    );

    let artifact = encode_package_interface(export(&compilation))
        .unwrap_or_else(|error| panic!("interface must encode: {error:?}"));

    ValidatedPackageInterface::try_new(
        artifact.shared_bytes(),
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    )
    .unwrap_or_else(|error| panic!("interface must validate: {error:?}"));
}

#[test]
fn public_callable_and_type_semantics_round_trip_without_source() {
    let compilation = compilation(
        r#"
            module app;

            struct Boxed<T>
            {
                value: T;
            }

            union Maybe<T>
            {
                Some(value: T);
                None;
            }

            func identity<T>(pos value: T) -> T
                with(true)
            {
                return value;
            }

            func count(pos value: i32 = 1) -> usize
                requires(value > 0)
            {
                return 1;
            }
        "#,
    );

    let bundle = export(&compilation);

    let artifact =
        encode_package_interface(bundle).unwrap_or_else(|error| panic!("public interface must encode: {error:?}"));

    let validated = ValidatedPackageInterface::try_new(
        artifact.shared_bytes(),
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    )
    .unwrap_or_else(|error| panic!("public interface must validate: {error:?}"));

    let surface = validated
        .decode_identity_surface()
        .unwrap_or_else(|error| panic!("identity surface must decode: {error:?}"));

    let semantics = validated
        .decode_semantics(&surface)
        .unwrap_or_else(|error| panic!("semantics must decode: {error:?}"));

    assert_eq!(semantics.callable_signatures().len(), 2);
    assert_eq!(semantics.generic_declarations().len(), 4);
    assert_eq!(semantics.constraints().len(), 1);
    assert_eq!(semantics.declaration_templates().len(), 3);
    assert_eq!(semantics.declared_types().len(), 2);
    assert_eq!(semantics.type_representations().len(), 2);
}

#[test]
fn callable_signatures_export_fixed_array_lengths() {
    let compilation = compilation(
        r#"
            module api;

            internal func first(pos values: &[u8; 32]
            ) -> u8
                {
                    return values[0];
                }
        "#,
    );

    let bundle = export(&compilation);

    assert_eq!(bundle.semantics().callable_signatures().len(), 1);

    let consumer = execution_consumer(
        &compilation,
        r#"
        module app;
        using internal example.package.api.first;

        func read(pos array: &[u8; 32]) -> u8
        {
            return example.package.api.first(array);
        }
    "#,
    );

    assert!(consumer.check_diagnostics().is_empty(), "{:?}", consumer.check_diagnostics());
}

#[test]
fn exported_callable_and_type_semantics_intern_without_provider_source() {
    let provider = compilation(
        r#"
            module app;

            struct Boxed<T>
            {
                value: T;
            }

            trait Provides
            {
                type Item;
            }

            impl Boxed<i32>
            {
                type Local = i32;
            }

            impl Boxed<i32>(Provides)
            {
                type Item = i32;
            }

            func count(pos value: i32 = 1) -> usize requires(value > 0)
            {
                return 1;
            }

            static ProductValue: i32 = 1;
            @thread_local static ThreadValue: i32 = 2;
        "#,
    );

    let artifact = encode_package_interface(export(&provider))
        .unwrap_or_else(|error| panic!("provider interface must encode: {error:?}"));

    let provider_package = PackageIdentity::try_new("example.package")
        .unwrap_or_else(|| panic!("provider package identity must be valid"));

    let provider_product = InterfaceProductIdentity::try_new("library")
        .unwrap_or_else(|| panic!("provider product identity must be valid"));

    let dependency = DependencyInterfaceInput::new(
        provider_package,
        provider_product,
        "provider.brayi",
        artifact.shared_bytes(),
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    );

    let consumer_package = PackageIdentity::try_new("consumer.package")
        .unwrap_or_else(|| panic!("consumer package identity must be valid"));

    let source = SourceInput::virtual_text(
        SourceIdentity::new(0),
        "consumer.bray",
        SourceVersion::new(0),
        r#"
            module app;
        "#,
    );

    let request = CompilationRequest::new(consumer_package, vec![source]).with_dependency_interfaces([dependency]);

    let consumer =
        Compilation::load(request).unwrap_or_else(|error| panic!("consumer compilation must load: {error:?}"));

    assert!(
        consumer.imported_diagnostics().is_empty(),
        "{:?}",
        consumer.imported_diagnostics()
    );

    let imported = consumer
        .imported_symbol_skeleton_result()
        .unwrap_or_else(|error| panic!("imported skeleton must build: {error:?}"));

    let skeleton = imported
        .value()
        .as_deref()
        .unwrap_or_else(|| panic!("provider interface must contribute an imported skeleton"));

    assert_eq!(skeleton.structures().len(), 1);
    assert_eq!(skeleton.functions().len(), 1);

    let [product_static, thread_static] = skeleton.statics() else {
        panic!("provider must export two static declarations");
    };

    for (declaration, duration) in [
        (product_static.id(), StaticStorageDuration::Product),
        (thread_static.id(), StaticStorageDuration::ExactThread),
    ] {
        consumer
            .symbol_type_template(declaration.into())
            .unwrap_or_else(|error| panic!("imported static type must resolve: {error:?}"))
            .unwrap_or_else(|| panic!("imported static must carry a declared type"));

        let template = consumer
            .static_instance_template(declaration)
            .unwrap_or_else(|error| panic!("imported {duration:?} static must resolve: {error:?}"));

        assert!(template.diagnostics().is_empty(), "{:?}", template.diagnostics());

        assert_eq!(template.value().duration(), duration);
    }

    let [inherent_type_member] = skeleton.inherent_type_members() else {
        panic!("provider must export one inherent type-valued member");
    };

    let [trait_type_fulfillment] = skeleton.trait_type_fulfillments() else {
        panic!("provider must export one trait type-valued fulfillment");
    };

    for symbol in [
        AnySymbolId::InherentTypeMember(inherent_type_member.id()),
        AnySymbolId::TraitTypeFulfillment(trait_type_fulfillment.id()),
    ] {
        let semantics = consumer
            .symbol_type_template(symbol)
            .unwrap_or_else(|error| panic!("imported type semantics must resolve: {error:?}"))
            .unwrap_or_else(|| panic!("imported symbol must carry a declared type"));

        assert!(semantics.diagnostics().is_empty(), "{:?}", semantics.diagnostics());

        assert!(matches!(semantics.value(), TypeExpressionTemplate::Resolved(_)));
    }

    let [parameter] = skeleton.callable_parameters() else {
        panic!("provider must export one callable parameter");
    };

    let default = consumer
        .callable_parameter_default(parameter.id())
        .unwrap_or_else(|error| panic!("imported parameter default must resolve: {error:?}"));

    assert!(default.diagnostics().is_empty(), "{:?}", default.diagnostics());

    let CallableParameterDefaultValue::Valid(default) = default.value().value() else {
        panic!("imported parameter default must be valid");
    };

    assert!(matches!(
        default.template_reference(),
        RuntimeDefaultTemplateReference::Interface { .. }
    ));
}

#[test]
fn imported_type_members_can_be_written_as_types() {
    let provider = compilation(
        r#"
            module types;

            trait Shown {}

            struct BufferCursor<T> { value: T; }
            struct Buffer<T> { value: T; }

            impl Buffer<T> { type Cursor = BufferCursor<T>; }
            impl Buffer<T> with(T: Shown) { type Line = u32; }

            func first(pos buffer: Buffer<u8>, pos cursor: Buffer<u8>.Cursor) -> Buffer<u8>.Cursor { return cursor; }
        "#,
    );

    for (parameter, expected) in [
        ("example.package.types.Buffer<u8>.Cursor", None),
        (
            "example.package.types.Buffer<u8>.Line",
            Some(DiagnosticKind::CheckingInapplicableMember),
        ),
        (
            "example.package.types.Buffer<u8>.Missing",
            Some(DiagnosticKind::BindingUnresolvedName),
        ),
    ] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
                module app;

                using example.package.types;

                func value(pos cursor: {parameter}) -> example.package.types.BufferCursor<u8>? {{ return none; }}
                func main() {{}}
                "#
            ),
        );

        let kinds = consumer
            .check_diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity() == bray_diagnostics::SeverityKind::Error)
            .map(|diagnostic| diagnostic.kind())
            .collect::<Vec<_>>();

        assert_eq!(kinds, expected.into_iter().collect::<Vec<_>>(), "{parameter}");
    }
}

#[test]
fn imported_generic_type_members_reuse_the_receiver_substitution() {
    let provider = compilation(
        r#"
            module types;

            struct Factory<T>
            {
                static func empty() -> Self
                {
                    panic("fixture");
                }

                static func identity<U>(pos value: U) -> U
                {
                    return value;
                }
            }

            struct Guard<T>
            {
                internal value: T;

                mut func get() -> &mut T
                {
                    panic("fixture");
                }
            }
        "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:#?}", provider.check_diagnostics());

    let artifact = encode_package_interface(export(&provider))
        .unwrap_or_else(|error| panic!("provider interface must encode: {error:?}"));

    let provider_package = PackageIdentity::try_new("example.package")
        .unwrap_or_else(|| panic!("provider package identity must be valid"));

    let provider_product = InterfaceProductIdentity::try_new("library")
        .unwrap_or_else(|| panic!("provider product identity must be valid"));

    let dependency = DependencyInterfaceInput::new(
        provider_package,
        provider_product,
        "provider.brayi",
        artifact.shared_bytes(),
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    );

    let consumer_package = PackageIdentity::try_new("consumer.package")
        .unwrap_or_else(|| panic!("consumer package identity must be valid"));

    let source = SourceInput::virtual_text(
        SourceIdentity::new(0),
        "consumer.bray",
        SourceVersion::new(0),
        r#"
            module app;

            using example.package.types.Factory;
            using example.package.types.Guard;

            func run(pos guard: &mut example.package.types.Guard<i32>)
            {
                let value: example.package.types.Factory<i32> = example.package.types.Factory<i32>.empty();
                let text: string = example.package.types.Factory<i32>.identity<string>("ok");
                let value_ref: &mut i32 = guard.get();

                value_ref.* += 1;
            }
        "#,
    );

    let request = CompilationRequest::new(consumer_package, vec![source]).with_dependency_interfaces([dependency]);

    let consumer =
        Compilation::load(request).unwrap_or_else(|error| panic!("consumer compilation must load: {error:?}"));

    assert!(consumer.check_diagnostics().is_empty(), "{:#?}", consumer.check_diagnostics());

    let lowered = consumer
        .lowered_unit(source_function_body_key(&consumer, "run"))
        .unwrap_or_else(|error| panic!("imported mutable generic access must lower: {error:?}"));

    assert!(lowered.value().is_some(), "{:#?}", lowered.diagnostics());
}

#[test]
fn named_callable_contract_applications_export_in_public_signatures() {
    let compilation = compilation_from_sources([r#"
        trusted module app;

        callable ThreadStart = @abi(c)
        func(pos context: DataPointer<u8>) -> DataPointer<u8>;

        callable Transform<T> = @abi(c)
        func(pos value: T) -> T;

        callable FixedTransform<const N: usize> = @abi(c)
        func(pos value: DataPointer<[u8; N]>) -> DataPointer<[u8; N]>;

        trusted func register(pos start: ThreadStart, pos transform: Transform<i32>, pos fixed: FixedTransform<4>) -> i32
        {
            return 0;
        }
    "#]);

    let bundle = export(&compilation);

    assert_eq!(bundle.semantics().callable_signatures().len(), 1);
}

#[test]
fn member_access_distinguishes_trait_applications_from_value_arguments() {
    let declarations = r#"
        @copy
        struct Flag
        {
            value: bool;
        }

        trait Reader<T>
        {
            func read() -> T;
        }

        impl FlagReader = Flag(Reader<bool>)
        {
            func read() -> bool
            {
                return self.value;
            }
        }

        func identity(pos value: Flag) -> Flag
        {
            return value;
        }

        func generic_identity<T>(pos value: T) -> T
        {
            return value;
        }
    "#;

    let provider = compilation(&format!("module api;\n{declarations}"));

    for imported in [false, true] {
        let prefix = if imported {
            "example.package.api."
        } else {
            "api."
        };

        for (expression, failure) in [
            (format!("flag({prefix}Reader<bool>).read()"), None),
            (format!("{prefix}identity(Reader).value"), None),
            (format!("{prefix}generic_identity<{prefix}Flag>(Reader).value"), None),
            (
                format!("{prefix}identity<{prefix}Flag>(Reader).value"),
                Some(bray_diagnostics::DiagnosticKind::CheckingIncompatibleCandidate),
            ),
            (
                format!("flag({prefix}Reader).read()"),
                Some(bray_diagnostics::DiagnosticKind::BindingGenericArgumentCountMismatch),
            ),
            (
                format!("{prefix}identity(true).value"),
                Some(bray_diagnostics::DiagnosticKind::CheckingIncompatibleExpressionType),
            ),
        ] {
            let body = format!(
                r#"
                func check(pos flag: {prefix}Flag) -> bool
                {{
                    let Reader = flag;

                    return {expression};
                }}
            "#
            );

            let consumer = if imported {
                execution_consumer(
                    &provider,
                    &format!("module app;\nusing example.package.api;\nusing example.package.api.FlagReader;\n{body}"),
                )
            } else {
                compilation_from_sources([
                    &format!("module api;\n{declarations}"),
                    &format!("module app;\nusing api;\n{body}"),
                ])
            };

            let diagnostics = consumer.check_diagnostics();

            match failure {
                Some(kind) => bray_testing::assert_goal_state_diagnostic_kind(diagnostics, kind),
                None => assert!(!diagnostics.has_errors(), "{body}\n{diagnostics:?}"),
            }
        }
    }
}

#[test]
fn imported_array_extents_normalize_closed_definitions_calls_and_substitutions() {
    let provider = compilation(
        r#"
        module api;

        const COUNT: u8 = 1;

        const func count(pos value: usize) -> usize
        {
            return value;
        }

        struct Items<const length: usize>
        {
            values: [u8; length + 1];
        }

        func retain<const length: usize>(pos values: [u8; length + 1]) -> [u8; length + 1]
        {
            return values;
        }
    "#,
    );

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;

        using example.package.api;

        const VALUES: [u8; example.package.api.COUNT as usize] = [7];

        func sample() -> u8
        {
            let repeated: [u8; example.package.api.count(1)] = [7; 1];
            let pair: [u8; 2] = example.package.api.retain<1>([2, 3]);
            let items: example.package.api.Items<1> = { values = pair, };

            return items.values[1] + repeated[0] + VALUES[0];
        }
    "#,
        [implementation_dependency(export(&provider))],
    );

    assert!(
        !consumer.check_diagnostics().has_errors(),
        "{:#?}",
        consumer.check_diagnostics()
    );
}

#[test]
fn imported_const_array_extents_normalize_return_values_and_nested_helpers() {
    let provider = compilation(
        r#"
        module api;

        const COUNT: usize = 1;
        const SOURCE: [u8; COUNT] = [7];

        const func make() -> [u8; COUNT]
        {
            return SOURCE;
        }

        const func extent<const amount: usize>() -> usize
        {
            return amount;
        }

        const func retain<const count: usize>(
            pos values: [u8; extent<count + 1>()],
        ) -> [u8; extent<count + 1>()]
        {
            return values;
        }

        const func defaulted(pos values: [u8; COUNT] = SOURCE) -> [u8; COUNT]
        {
            return values;
        }

        const func fixed_extent<const amount: u8>() -> usize
        {
            return 1;
        }

        func accept<const count: u8>(pos values: [u8; fixed_extent<count + 1>()]) {}
    "#,
    );

    let dependency = implementation_dependency(export(&provider));

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;

        using example.package.api;

        const VALUES: [u8; 1] = example.package.api.make();
        const PAIR: [u8; 2] = example.package.api.retain<1>([2, 3]);
        const DEFAULTED: [u8; 1] = example.package.api.defaulted();
        const SOURCE: [u8; 1] = example.package.api.SOURCE;

        func sample()
        {
            example.package.api.accept<1>([0]);
        }
    "#,
        [dependency.clone()],
    );

    assert!(
        !consumer.check_diagnostics().has_errors(),
        "{:#?}",
        consumer.check_diagnostics()
    );

    let invalid = crate::test_support::compilation_with_dependencies(
        r#"
        module app;

        using example.package.api;

        func sample()
        {
            example.package.api.accept<255>([0]);
        }
    "#,
        [dependency],
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        invalid.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingConstantValueNotRepresentable,
    );

    let diagnostic = invalid
        .check_diagnostics()
        .by_kind(bray_diagnostics::DiagnosticKind::CheckingConstantValueNotRepresentable)
        .next()
        .expect("invalid u8 argument has a conversion diagnostic");

    assert!(diagnostic.args().contains(&bray_diagnostics::DiagnosticArg::actual_type(
        bray_diagnostics::DiagnosticType::U8,
    )));
}

#[test]
fn imported_const_array_extents_normalize_mutated_component_types() {
    let provider = compilation(
        r#"
        module api;

        struct Items<const count: usize>
        {
            mut values: [u8; count + 1];
        }

        const func update<const count: usize>(pos input: Items<count>, pos replacement: [u8; count + 1]) -> Items<count>
        {
            let mut changed = input;

            changed.values = replacement;

            return changed;
        }
    "#,
    );

    let dependency = implementation_dependency(export(&provider));

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;

        using example.package.api;

        const PAIR: [u8; 2] = [2, 3];
        const INPUT: example.package.api.Items<1> = { values = PAIR };
        const VALUES: example.package.api.Items<1> = example.package.api.update<1>(INPUT, [11, 5]);
        const UPDATED: u8 = VALUES.values[0];
        const SECOND: u8 = VALUES.values[1];
    "#,
        [dependency],
    );

    assert!(
        !consumer.check_diagnostics().has_errors(),
        "{:#?}",
        consumer.check_diagnostics()
    );

    for (name, expected) in [("UPDATED", 11), ("SECOND", 5)] {
        let value = crate::test_support::source_constant_value(&consumer, name);

        assert!(
            matches!(value.kind(), bray_symbols::ConstantValueKind::Integer(value)
            if value.to_u64() == Some(expected)),
            "{name}: {value:?}"
        );
    }
}

#[test]
fn checked_type_equalities_apply_to_exported_bodies_and_imported_calls() {
    let provider = compilation(
        r#"
        module api;

        func invert<T>(pos value: T) -> T
            with (T == bool, disposable<T>())
        {
            return !value;
        }
        "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:#?}", provider.check_diagnostics());

    for (ty, value, valid) in [("bool", "true", true), ("u8", "1", false)] {
        let source = format!(
            r#"
            module app;

            using example.package.api;

            func caller() -> {ty}
            {{
                return example.package.api.invert<{ty}>({value});
            }}
            "#,
        );

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{source}\n{diagnostics:#?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                bray_diagnostics::DiagnosticKind::CheckingNoApplicableCandidate,
            );
        }
    }
}

#[test]
fn an_imported_constraint_is_decided_while_a_generic_argument_it_does_not_read_is_open() {
    let provider = compilation(
        r#"
        module api;

        trait Size { const SIZE: u32; }

        func counted<T, const N: u32>() with(N > 3) {}
        func sized<T, const N: u32>() with(T: Size, T.SIZE > N) {}
    "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:?}", provider.check_diagnostics());

    for (call, valid) in [
        ("example.package.api.counted<T, 4>()", true),
        ("example.package.api.counted<T, 2>()", false),
        ("example.package.api.sized<T, 4>()", false),
    ] {
        let source = format!(
            r#"
            module app;

            using example.package.api;

            func check<T>() with(T: example.package.api.Size) {{ {call}; }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{source}\n{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                bray_diagnostics::DiagnosticKind::CheckingNoApplicableCandidate,
            );
        }
    }
}

#[test]
fn imported_generic_code_iterates_over_the_source_of_its_caller() {
    let provider = compilation(
        r#"
        module api;

        func any_set<I>(pos items: I) -> bool
            with(
                I: Iterable,
                I(Iterable).Element == bool,
                I(Iterable).Cursor: FiniteIterator,
                disposable<I(Iterable).Cursor>()
            )
        {
            for item in move items { if item { return true; } }

            return false;
        }
        "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (call, expected) in [
        ("example.package.api.any_set([false, true])", None),
        (
            "example.package.api.any_set(0..4)",
            Some(DiagnosticKind::CheckingNoApplicableCandidate),
        ),
        ("forward([false, true])", None),
    ] {
        let source = format!(
            "module app;

            using example.package.api;

            func forward<I>(pos items: I) -> bool
                with(
                    I: Iterable,
                    I(Iterable).Element == bool,
                    I(Iterable).Cursor: FiniteIterator,
                    disposable<I(Iterable).Cursor>()
                )
            {{
                return example.package.api.any_set(items);
            }}

            func main() -> bool {{ return {call}; }}"
        );

        let consumer =
            crate::test_support::compilation_with_dependencies(&source, [implementation_dependency(export(&provider))]);

        bray_testing::assert_goal_state_diagnostic_outcome(consumer.check_diagnostics(), expected, &source);
    }
}
