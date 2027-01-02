use super::support::selection::selection_rejections;
use crate::test_support::{
    compilation, diagnostic_kinds, only_call_selection, source_callable_body_key, source_function_body_key,
    source_trait_callable_fulfillment_body_key,
};
use bray_bound_tree::SemanticSelection;
use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind, DiagnosticSelectionRejectionReason};
use bray_messages::DiagnosticRenderer;
use bray_symbols::{NamedTypeSymbolId, TypeData};
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn generic_calls_infer_arguments_from_trait_fulfillment_receivers() {
    let compilation = compilation(concat!(
        "module app;\n",
        "trait Reader\n",
        "{\n",
        "    mut func read(pos destination: &mut [i32]) -> i32;\n",
        "}\n",
        "struct BufferedReader<Source>\n",
        "{\n",
        "    mut source: Source;\n",
        "}\n",
        "func read_buffered<Source>(\n",
        "    pos reader: &mut BufferedReader<Source>,\n",
        "    pos destination: &mut [i32],\n",
        ") -> i32\n",
        "    with(Source: Reader)\n",
        "{\n",
        "    return 0;\n",
        "}\n",
        "impl BufferedReaderSourceReader = BufferedReader<Source>(Reader)\n",
        "    with(Source: Reader)\n",
        "{\n",
        "    mut func read(pos destination: &mut [i32]) -> i32\n",
        "    {\n",
        "        return read_buffered(&mut self, destination);\n",
        "    }\n",
        "}\n",
    ));

    let key = source_trait_callable_fulfillment_body_key(&compilation, "read");

    let selections = compilation
        .semantic_selections(key)
        .unwrap_or_else(|error| panic!("fulfillment selection must publish: {error:?}"));

    assert!(selections.diagnostics().is_empty(), "{:?}", selections.diagnostics());
}

#[test]
fn active_generic_constraints_enable_constrained_implementation_candidates() {
    let compilation = compilation(concat!(
        "module app;\n",
        "trait Compares<T> {}\n",
        "trait ItemKey<Key> {}\n",
        "struct Item<Key, Value> {}\n",
        "impl ItemKeyImplementation = Item<Key, Value>(ItemKey<Key>)\n",
        "    with(Key: Compares<Key>)\n",
        "{}\n",
        "func search<Stored, Key>()\n",
        "    with(Stored: ItemKey<Key>)\n",
        "{}\n",
        "func use_search<Key, Value>()\n",
        "    with(Key: Compares<Key>)\n",
        "{\n",
        "    search<Item<Key, Value>, Key>();\n",
        "}\n",
    ));

    let key = source_function_body_key(&compilation, "use_search");

    let selections = compilation
        .semantic_selections(key)
        .unwrap_or_else(|error| panic!("constrained generic call must publish: {error:?}"));

    assert!(selections.diagnostics().is_empty(), "{:?}", selections.diagnostics());

    let selected = selections
        .value()
        .entries()
        .iter()
        .find_map(|entry| match entry.selection() {
            SemanticSelection::Call(call) => Some(call.resolution()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("constrained generic call must be selected"));

    assert_eq!(selected.implementation_witnesses().len(), 1);
}

#[test]
fn missing_generic_constraint_evidence_remains_anchored_to_the_call() {
    let compilation = compilation(concat!(
        "module app;\n",
        "trait Compares<T> {}\n",
        "trait ItemKey<Key> {}\n",
        "struct Item<Key, Value> {}\n",
        "impl ItemKeyImplementation = Item<Key, Value>(ItemKey<Key>)\n",
        "    with(Key: Compares<Key>)\n",
        "{}\n",
        "func search<Stored, Key>()\n",
        "    with(Stored: ItemKey<Key>)\n",
        "{}\n",
        "func use_search<Key, Value>()\n",
        "{\n",
        "    search<Item<Key, Value>, Key>();\n",
        "}\n",
    ));

    let selections = compilation
        .semantic_selections(source_function_body_key(&compilation, "use_search"))
        .unwrap_or_else(|error| panic!("invalid constrained call must recover: {error:?}"));

    let diagnostic = selections
        .diagnostics()
        .by_kind(DiagnosticKind::CheckingTypeLacksTrait)
        .next()
        .unwrap_or_else(|| panic!("missing evidence must reject the call"));

    assert!(diagnostic.primary_span().is_some(), "{diagnostic:#?}");
}

#[test]
fn an_unresolved_name_or_an_endless_implementation_ends_the_search_for_a_missing_trait() {
    let kinds = |declarations: &str, argument: &str| {
        let source = format!(
            "
                module app;

                trait Shown {{ func show(); }}

                struct Loop<T> {{ value: T; }}

                {declarations}

                func shown<T>(pos value: &T) with(T: Shown) {{}}
                func caller(pos value: &Loop<{argument}>) {{ shown(value); }}
            "
        );

        diagnostic_kinds(compilation(&source).check_diagnostics())
    };

    assert_eq!(kinds("", "Missing"), [DiagnosticKind::BindingUnresolvedName]);

    // The unresolved name says nothing about the other argument.
    let other = "
        struct Plain {}

        func both<T, U>(pos value: &T, pos other: &U) with(T: Shown, U: Shown) {}
        func other_caller(pos value: &Loop<Missing>, pos plain: &Plain) { both(value, plain); }
    ";

    let found = kinds(other, "Missing");

    assert!(found.contains(&DiagnosticKind::CheckingTypeLacksTrait), "{found:?}");

    let endless = "impl LoopShown = Loop<T>(Shown) with(Loop<Loop<T>>: Shown) { func show() {} }";

    assert!(kinds(endless, "u32").contains(&DiagnosticKind::CheckingTypeLacksTrait));
}

#[test]
fn a_call_names_the_trait_that_a_type_lacks() {
    let source = |call: &str| {
        format!(
            r#"
                module app;

                trait Shown<Target> {{ func show(); }}
                trait Named {{ func name(); }}
                trait Source {{ type Item; func item() -> &Item; }}

                struct Plain
                {{
                    value: u32;

                    func compare<T>(pos value: &T, count: u32 = 1) with(T: Shown<u32>) {{}}
                }}

                struct Labeled {{ value: u32; }}
                struct Wrap<T> {{ value: T; }}

                @parts(Copyable)
                struct Pair<T> {{ value: T; }}

                impl WrapEquals = Wrap<T>(Equatable<Wrap<T>>) with(T: Equatable<T>)
                {{
                    func equals(pos rhs: &Wrap<T>) -> bool {{ return self.value == rhs.value; }}
                }}

                impl PlainNamed = Plain(Named) {{ func name() {{}} }}
                impl WrapNamed = Wrap<T>(Named) with(T: Named) {{ func name() {{}} }}

                func both<T>(pos value: &T) with(T: Named, T: Shown<u32>) {{}}
                func named<T>(pos value: &T) with(T: Named) {{}}
                func equal<T>(pos value: &T) with(T: Equatable<T>) {{}}
                func copied<T>(pos value: &T) with(T: Copyable) {{}}

                func call<T, S>(
                    pos plain: &Plain,
                    pos labeled: &Labeled,
                    pos open: &T,
                    pos source: &S,
                    pos labels: &Wrap<Wrap<Labeled>>,
                    pos wrapped: &Wrap<T>,
                    pos plains: &Wrap<Plain>,
                    pos several: &[Plain; 2],
                    pos tuple: &(u32, Plain),
                    pos open_tuple: &(T, u32),
                    pos pair: &Pair<(u32, Plain)>,
                    pos open_pair: &Pair<T>,
                    pos absent: &T?,
                    pos shown: &view Named,
                )
                    with(S: Source)
                {{
                    {call};
                }}
            "#
        )
    };

    let implement = Some(DiagnosticNoteKind::ImplementLackedTrait);
    let constrain = Some(DiagnosticNoteKind::ConstrainTypeParameter);
    let take = Some(DiagnosticNoteKind::TakeTraitFromParts);
    let mark = Some(DiagnosticNoteKind::DeclareCopyableParts);

    for (call, needed, actual, note) in [
        ("both(plain)", "app.Shown<u32>", "app.Plain", implement),
        ("both<Plain>(plain)", "app.Shown<u32>", "app.Plain", implement),
        // Also when a member has a default value for what the call leaves out.
        ("plain.compare(labeled)", "app.Shown<u32>", "app.Labeled", implement),
        ("both(labeled)", "app.Named", "app.Labeled", implement),
        ("both(open)", "app.Named", "T", constrain),
        // The part of a type that lacks the trait is what the program has to change.
        ("named(labels)", "app.Named", "app.Labeled", implement),
        ("named(wrapped)", "app.Named", "T", constrain),
        // The built-in implementation for every type that is a range element says nothing about these.
        ("equal(plain)", "Equatable<app.Plain>", "app.Plain", take),
        ("equal(plains)", "Equatable<app.Plain>", "app.Plain", take),
        ("equal(several)", "Equatable<app.Plain>", "app.Plain", take),
        ("equal(tuple)", "Equatable<app.Plain>", "app.Plain", take),
        ("equal(open_tuple)", "Equatable<T>", "T", constrain),
        ("copied(plain)", "Copyable", "app.Plain", mark),
        ("copied(pair)", "Copyable", "app.Plain", mark),
        ("copied(open_pair)", "Copyable", "T", constrain),
        ("copied(absent)", "Copyable", "T", constrain),
        ("copied(shown)", "Copyable", "view app.Named", None),
        ("named(source.item())", "app.Named", "S(app.Source).Item", constrain),
    ] {
        let compilation = compilation(&source(call));
        let diagnostics = compilation.check_diagnostics();

        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingTypeLacksTrait);

        let [diagnostic] = diagnostics.iter().collect::<Vec<_>>()[..] else {
            panic!("{call}: {diagnostics:#?}");
        };

        assert_eq!(
            DiagnosticRenderer::english().render(diagnostic).message(),
            format!("{actual} doesn't implement {needed}, which is needed here")
        );

        assert_eq!(diagnostic.notes().first().map(|note| note.kind()), note, "{call}");
    }

    // A default member can only ask for the trait.
    let default = "
        module app;

        trait Named { func name(); }
        trait Default { func go() { named(&self); } }

        func named<T>(pos value: &T) with(T: Named) {}
    ";

    let application = compilation(default);

    let [diagnostic] = application.check_diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("{:#?}", application.check_diagnostics());
    };

    assert_eq!(diagnostic.kind(), DiagnosticKind::CheckingTypeLacksTrait);
    assert_eq!(diagnostic.notes().first().map(|note| note.kind()), constrain);

    // The type of the argument is wrong here, so a missing trait isn't the reason.
    let kinds = diagnostic_kinds(compilation(&source("both(3, 4)")).check_diagnostics());

    assert!(!kinds.contains(&DiagnosticKind::CheckingTypeLacksTrait), "{kinds:?}");
}

#[test]
fn explicit_generic_calls_publish_specialized_types_and_selections() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main(pos input: Item) -> Item\n",
        "{\n",
        "    return convert<Item, bool>(input, true);\n",
        "}\n",
        "func convert<T, U>(pos value: T, pos other: U) -> T with(disposable<U>())\n",
        "{\n",
        "    return value;\n",
        "}\n",
        "struct Item\n",
        "{\n",
        "}\n",
    ));

    let key = crate::test_support::source_function_body_key(&compilation, "main");

    let types = match compilation.expression_types(key.clone()) {
        Ok(types) => types,
        Err(error) => panic!("generic expression types must publish: {error:?}"),
    };

    let selections = match compilation.semantic_selections(key) {
        Ok(selections) => selections,
        Err(error) => panic!("generic semantic selections must publish: {error:?}"),
    };

    assert!(
        types.diagnostics().is_empty(),
        "generic expression typing must be diagnostic-free: {:?}",
        types.diagnostics()
    );

    assert!(!types.value().is_recovered());
    assert!(selections.diagnostics().is_empty());

    let selection = only_call_selection(selections.value());

    let SemanticSelection::Call(call) = selection.selection() else {
        panic!("explicit generics select a callable");
    };

    let Some(result) = types.value().expression(selection.expression()) else {
        panic!("generic call must have a final type");
    };

    let values = match compilation.semantic_value_store() {
        Ok(values) => values,
        Err(error) => panic!("semantic values must be available: {error:?}"),
    };

    let instance = call
        .resolution()
        .declaration_source()
        .expect("generic selection retains its declaration instance");

    let substitution = values.generic_substitution_data(instance.substitution());

    let arguments = call
        .arguments()
        .iter()
        .map(|argument| {
            let bray_bound_tree::SelectedArgument::Explicit { conversion, .. } = argument else {
                panic!("generic fixture uses two explicit inputs");
            };

            bray_symbols::GenericArgument::Type(conversion.target_type())
        })
        .collect::<Vec<_>>();

    assert_eq!(
        substitution
            .bindings()
            .iter()
            .map(|binding| binding.argument())
            .collect::<Vec<_>>(),
        arguments
    );

    assert_eq!(arguments[0], bray_symbols::GenericArgument::Type(result.ty()));
    assert_ne!(arguments[0], arguments[1]);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let result = values.type_data(result.ty());

    assert!(matches!(
        result,
        TypeData::Named { definition: NamedTypeSymbolId::Struct(_), .. }
    ));
}

#[test]
fn generic_instance_methods_combine_receiver_and_method_arguments() {
    let compilation = compilation(concat!(
        "module app;\n",
        "struct Wrapper<T>\n",
        "{\n",
        "    value: T;\n",
        "}\n",
        "impl Wrapper<T>\n",
        "{\n",
        "    func choose<U>(pos value: U) -> U\n",
        "    {\n",
        "        return value;\n",
        "    }\n",
        "}\n",
        "func main(pos wrapper: Wrapper<i32>) -> bool\n",
        "{\n",
        "    let explicit: bool = wrapper.choose<bool>(true);\n",
        "    let inferred: i32 = wrapper.choose(7);\n",
        "\n",
        "    return explicit;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let selections = compilation
        .semantic_selections(key)
        .unwrap_or_else(|error| panic!("generic method selections must publish: {error:?}"));

    assert!(
        selections.diagnostics().is_empty(),
        "generic method selection must be diagnostic-free: {:?}",
        selections.diagnostics()
    );

    assert_eq!(
        selections
            .value()
            .entries()
            .iter()
            .filter(|entry| matches!(entry.selection(), SemanticSelection::Call(_)))
            .count(),
        2
    );
}

#[test]
fn tuple_projections_preserve_receiver_capability_for_method_calls() {
    let compilation = compilation(concat!(
        "module app;\n",
        "struct Wrapper<T>\n",
        "{\n",
        "    value: T;\n",
        "}\n",
        "impl Wrapper<T>\n",
        "{\n",
        "    func choose<U>(pos value: U) -> U\n",
        "    {\n",
        "        return value;\n",
        "    }\n",
        "}\n",
        "func main(pos values: (Wrapper<i32>, bool)) -> i32\n",
        "{\n",
        "    return values.0.choose(7);\n",
        "}\n",
    ));

    let selections = compilation
        .semantic_selections(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("tuple-projected method selection must publish: {error:?}"));

    assert!(
        selections.diagnostics().is_empty(),
        "tuple-projected method selection must be diagnostic-free: {:?}",
        selections.diagnostics()
    );

    assert!(
        selections
            .value()
            .entries()
            .iter()
            .any(|entry| { matches!(entry.selection(), SemanticSelection::Call(_)) })
    );
}

#[test]
fn generic_instance_method_diagnostics_count_only_method_arguments() {
    let compilation = compilation(concat!(
        "module app;\n",
        "struct Wrapper<T>\n",
        "{\n",
        "    value: T;\n",
        "}\n",
        "impl Wrapper<T>\n",
        "{\n",
        "    func choose<U>(pos value: U) -> U\n",
        "    {\n",
        "        return value;\n",
        "    }\n",
        "}\n",
        "func main(pos wrapper: Wrapper<i32>)\n",
        "{\n",
        "    let value = wrapper.choose<bool, i32>(true);\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let selections = compilation
        .semantic_selections(key)
        .unwrap_or_else(|error| panic!("generic method diagnostics must publish: {error:?}"));

    let diagnostic = selections
        .diagnostics()
        .by_kind(DiagnosticKind::CheckingIncompatibleCandidate)
        .next()
        .unwrap_or_else(|| panic!("generic argument count diagnostic must exist"));

    let rejections = selection_rejections(diagnostic);

    assert!(rejections.rejections().iter().any(|rejection| {
        matches!(
            rejection.reason(),
            DiagnosticSelectionRejectionReason::GenericArgumentCount { provided: 2, maximum: 1 }
        )
    }));
}

#[test]
fn explicit_generic_self_uses_the_enclosing_named_type() {
    let compilation = compilation(
        r#"
        module example;
        func identity<T>(pos value: &T) -> &T { return value; }
        struct Holder<T> {
            value: T;
            func observe() -> &Self { return identity<Self>(&self); }
        }
    "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");
}

#[test]
fn declared_constraints_select_implementations_for_types_built_from_a_parameter() {
    let source = |constraint: &str| {
        format!(
            r#"
                module app;

                trait Size
                {{
                    const SIZE: u32;
                    static func count() -> u32;
                    func size() -> u32;
                }}

                struct Wrapper<T> {{ value: T; }}

                impl Wrapper<T>(Size)
                    with(T: Size)
                {{
                    const SIZE: u32 = 1;
                    static func count() -> u32 {{ return 2; }}
                    func size() -> u32 {{ return 3; }}
                }}

                func need<T>() with(T: Size) {{}}

                func member<T>(value: &Wrapper<T>) -> u32 {constraint} {{ return value.size(); }}
                func nested<T>(value: &Wrapper<Wrapper<T>>) -> u32 {constraint} {{ return value.size(); }}
                func function<T>() -> u32 {constraint} {{ return Wrapper<T>(Size).count(); }}
                func constant<T>() -> u32 {constraint} {{ return Wrapper<T>(Size).SIZE; }}
                func argument<T>() {constraint} {{ need<Wrapper<Wrapper<T>>>(); }}
            "#
        )
    };

    let constrained = compilation(&source("with(T: Size)"));

    assert!(
        constrained.check_diagnostics().is_empty(),
        "{:#?}",
        constrained.check_diagnostics()
    );

    let unconstrained = compilation(&source(""));

    for function in ["member", "nested", "function", "constant", "argument"] {
        let key = source_function_body_key(&unconstrained, function);
        let checked = unconstrained.semantic_selections(key).expect("a checked body has selections");

        assert!(checked.diagnostics().has_errors(), "{function}");
    }
}

#[test]
fn a_constraint_that_nothing_decides_is_not_satisfied() {
    const DECLARATIONS: &str = r#"
        module app;

        trait Size { const SIZE: u32; }
        struct Low {}
        struct First<T> { value: T; }
        struct Second<T> { value: T; }

        impl Low(Size) { const SIZE: u32 = 5; }

        impl First<T>(Size)
            with(Second<T>: Size)
        {
            const SIZE: u32 = 1;
        }

        impl Second<T>(Size)
            with(First<T>: Size)
        {
            const SIZE: u32 = 1;
        }

        func need<T>() with(T: Size) {}
        func above<const N: u32>() with(N > 3) {}
        func sized<T>() with(T: Size, T.SIZE > 3) {}
        func both<T, const N: u32>() with(N > 3) {}
    "#;

    let valid = compilation(&format!(
        r#"
            {DECLARATIONS}

            func call<T, const N: u32>()
                with(T: Size, T.SIZE > 3, N > 3)
            {{
                above<N>();
                sized<T>();
                sized<Low>();
                both<T, 4>();
                both<T, N>();
            }}
        "#
    ));

    assert!(valid.check_diagnostics().is_empty(), "{:#?}", valid.check_diagnostics());

    for (call, expected) in [
        ("need<First<Low>>()", DiagnosticKind::CheckingTypeLacksTrait),
        ("need<First<T>>()", DiagnosticKind::CheckingTypeLacksTrait),
        ("above<N>()", DiagnosticKind::CheckingNoApplicableCandidate),
        ("sized<T>()", DiagnosticKind::CheckingNoApplicableCandidate),
        ("both<T, N>()", DiagnosticKind::CheckingNoApplicableCandidate),
        ("both<T, 2>()", DiagnosticKind::CheckingNoApplicableCandidate),
    ] {
        let source = format!("{DECLARATIONS} func call<T, const N: u32>() with(T: Size) {{ {call}; }}");
        let kinds = diagnostic_kinds(compilation(&source).check_diagnostics());

        assert!(kinds.contains(&expected), "{call}: {kinds:?}");
    }
}

#[test]
fn a_type_path_calls_the_static_function_of_an_implemented_trait() {
    let source = |call: &str| {
        format!(
            r#"
                module app;

                trait Size {{ static func count(pos extra: u32) -> u32; }}
                struct Low {{}}
                impl Low(Size) {{ static func count(pos extra: u32) -> u32 {{ return extra; }} }}

                func call() -> u32 {{ return {call}; }}
            "#
        )
    };

    let valid = compilation(&source("Low.count(2)"));

    assert!(valid.check_diagnostics().is_empty(), "{:#?}", valid.check_diagnostics());

    let key = source_function_body_key(&valid, "call");
    let selections = valid.semantic_selections(key).expect("a checked body has selections");

    assert!(matches!(
        only_call_selection(selections.value()).selection(),
        SemanticSelection::Call(_)
    ));

    for (call, expected) in [
        ("Low.other(2)", DiagnosticKind::BindingUnresolvedName),
        ("Low.count(true)", DiagnosticKind::CheckingIncompatibleExpressionType),
    ] {
        let kinds = diagnostic_kinds(compilation(&source(call)).check_diagnostics());

        assert!(kinds.contains(&expected), "{call}: {kinds:?}");
    }
}

#[test]
fn an_implementation_that_needs_a_constant_condition_applies_where_the_caller_states_it() {
    let source = r#"
        module app;

        trait Keyed
        {
            func key() -> u32;
        }

        trait Flag
        {
            const ON: bool;
        }

        struct Item<T>
        {
            value: T;
        }

        impl Item<T>(Keyed) with(T: Flag, T(Flag).ON)
        {
            func key() -> u32 { return 0; }
        }

        func use_key<I>(pos item: &I) -> u32 with(I: Keyed)
        {
            return item.key();
        }

        func stated<T>(pos item: &Item<T>) -> u32 with(T: Flag, T(Flag).ON)
        {
            return use_key<Item<T>>(item);
        }

        func unstated<T>(pos other: &Item<T>) -> u32 with(T: Flag)
        {
            return use_key<Item<T>>(other);
        }
    "#;

    let errors = crate::support::fixtures::source_errors(source);

    // Only the caller that doesn't state the condition fails to select the implementation.
    assert_eq!(
        errors,
        [(DiagnosticKind::CheckingTypeLacksTrait, "use_key<Item<T>>(other)".to_owned())]
    );
}

#[test]
fn a_constraint_on_a_type_built_from_a_parameter_gives_its_values_the_members_of_the_trait() {
    let source = |constraint: &str| {
        format!(
            "module app;
            trait Size {{ func size() -> u32; }}
            trait Holder {{ type Item; func item() -> &Item; }}
            struct Wrap<T> {{ value: T; }}
            func wrapped<T>(pos value: &Wrap<T>) -> u32 {constraint} {{ return value.size(); }}
            func projected<T>(pos value: &T) -> u32 with(T: Holder, T(Holder).Item: Size) {{ return value.item().size(); }}"
        )
    };

    let constrained = compilation(&source("with(Wrap<T>: Size)"));

    assert!(
        constrained.check_diagnostics().is_empty(),
        "{:?}",
        constrained.check_diagnostics()
    );

    let missing = compilation(&source(""));
    let errors = missing.check_diagnostics();

    assert!(
        errors.iter().any(|error| error.kind() == DiagnosticKind::BindingUnresolvedName),
        "{errors:?}"
    );
}

#[test]
fn a_generic_function_calls_itself_without_type_arguments() {
    let compilation = compilation(
        r#"
            module app;

            trait Shape<T> { func area(pos value: &T) -> usize; }

            func repeat<T>(pos value: &T, pos count: usize) -> usize
            {
                if count == 0 { return 2; }

                return repeat(value, count - 1);
            }

            func measure<T>(pos shape: &view Shape<T>, pos count: usize) -> usize
            {
                if count == 0 { return 2; }

                return measure(shape, count - 1);
            }

            func caller(pos shape: &view Shape<i32>) -> usize
            {
                return measure(shape, 3);
            }
        "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn a_call_that_misses_a_constant_condition_names_it() {
    for (caller, condition) in [
        (
            "func caller(pos value: &i32) { _ = check<bool>(value); }",
            "app.are_equal<i32, bool>()",
        ),
        ("func caller<T>(pos value: &T) { _ = check<bool>(value); }", "app.holds<T>()"),
        ("func caller() { _ = sized<2, 0>(); }", "N > 3"),
        ("func caller() { _ = sized<4, 1>(); }", "M == 0"),
    ] {
        let compilation = compilation(&format!(
            "module app; \
             const func holds<T>() -> bool {{ return true; }} \
             const func are_equal<Left, Right>() -> bool {{ return false; }} \
             func check<Target, Source>(pos value: &Source) -> bool \
                 with(holds<Source>(), are_equal<Source, Target>()) {{ return true; }} \
             func sized<const N: usize, const M: usize>() -> usize with(N > 3, M == 0) {{ return N; }} \
             {caller}"
        ));

        let diagnostics = compilation.check_diagnostics();

        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingNoApplicableCandidate);

        let errors = diagnostics.errors().collect::<Vec<_>>();

        let [error] = errors[..] else {
            panic!("only the call is wrong: {errors:#?}");
        };

        let rendered = DiagnosticRenderer::english().render(error);

        let [note] = rendered.notes() else {
            panic!("the call has one note: {rendered:#?}");
        };

        assert_eq!(
            note.message(),
            format!("This call has to meet `{condition}`, a condition in the `with(...)` clause of the function.")
        );
    }
}
