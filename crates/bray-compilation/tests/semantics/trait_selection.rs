use crate::test_support::{compilation, source_function_body_key};
use bray_bound_tree::{BoundCallableTarget, SemanticSelection};
use bray_diagnostics::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue, DiagnosticKind};
use bray_symbols::TypeData;
use bray_testing::{assert_goal_state_diagnostic_kind, assert_goal_state_diagnostic_outcome};

#[test]
fn trait_default_bodies_dispatch_calls_through_the_implementing_witness() {
    let compilation = compilation(concat!(
        "module app;\n",
        "trait Counter\n",
        "{\n",
        "    func count() -> i32;\n",
        "    func doubled() -> i32\n",
        "    {\n",
        "        return self.count() + self.count();\n",
        "    }\n",
        "}\n",
    ));

    let key = crate::test_support::source_trait_callable_member_body_key(&compilation, "doubled");

    let selections = compilation
        .semantic_selections(key)
        .unwrap_or_else(|error| panic!("trait default selection must publish: {error:?}"));

    assert!(selections.diagnostics().is_empty(), "{:?}", selections.diagnostics());

    let calls = selections
        .value()
        .entries()
        .iter()
        .filter(|entry| {
            matches!(
                entry.selection(),
                SemanticSelection::Call(call) if call.resolution().trait_dispatch().is_some()
            )
        })
        .count();

    assert_eq!(calls, 2);
}

#[test]
fn omitted_trait_members_select_the_trait_owned_default_body() {
    let compilation = compilation(concat!(
        "module app;\n",
        "trait Counter\n",
        "{\n",
        "    func count() -> i32;\n",
        "    func doubled() -> i32\n",
        "    {\n",
        "        return self.count() + self.count();\n",
        "    }\n",
        "}\n",
        "struct Value\n",
        "{\n",
        "    count: i32;\n",
        "}\n",
        "impl ValueCounter = Value(Counter)\n",
        "{\n",
        "    func count() -> i32\n",
        "    {\n",
        "        return self.count;\n",
        "    }\n",
        "}\n",
        "using ValueCounter;\n",
        "func read(pos value: &Value) -> i32\n",
        "{\n",
        "    return value.doubled();\n",
        "}\n",
    ));

    let key = source_function_body_key(&compilation, "read");

    let selections = compilation
        .semantic_selections(key.clone())
        .unwrap_or_else(|error| panic!("trait default call selection must publish: {error:?}"));

    assert!(selections.diagnostics().is_empty(), "{:?}", selections.diagnostics());

    let selected = selections
        .value()
        .entries()
        .iter()
        .find_map(|entry| match entry.selection() {
            SemanticSelection::Call(call) => Some(call.resolution()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("trait default call must be selected"));

    assert!(matches!(
        selected.target(),
        BoundCallableTarget::Declaration(instance)
            if matches!(
                instance.definition().symbol(),
                bray_symbols::AnySymbolId::TraitCallableMember(_)
            )
    ));

    assert_eq!(selected.implementation_witnesses().len(), 1);

    let lowered = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("trait default call must lower: {error:?}"));

    assert!(lowered.diagnostics().is_empty(), "{:?}", lowered.diagnostics());
}

#[test]
fn selected_trait_defaults_normalize_associated_types_from_the_witness() {
    let compilation = compilation(concat!(
        "module app;\n",
        "trait Sequence\n",
        "{\n",
        "    type Element;\n",
        "    func compare(pos value: &Element) -> bool;\n",
        "    func contains(pos value: &Element) -> bool\n",
        "    {\n",
        "        return self.compare(value);\n",
        "    }\n",
        "}\n",
        "struct Numbers {}\n",
        "impl NumbersSequence = Numbers(Sequence)\n",
        "{\n",
        "    type Element = i32;\n",
        "    func compare(pos value: &i32) -> bool\n",
        "    {\n",
        "        return value == 1;\n",
        "    }\n",
        "}\n",
        "using NumbersSequence;\n",
        "func read(pos numbers: &Numbers, pos value: &i32) -> bool\n",
        "{\n",
        "    return numbers.contains(value);\n",
        "}\n",
    ));

    let key = source_function_body_key(&compilation, "read");

    let selections = compilation
        .semantic_selections(key)
        .unwrap_or_else(|error| panic!("trait default selection must publish: {error:?}"));

    assert!(
        selections.diagnostics().is_empty(),
        "associated types in the selected default signature must resolve: {:?}",
        selections.diagnostics()
    );
}

#[test]
fn participating_trait_methods_bind_direct_generic_arguments() {
    let compilation = compilation(concat!(
        "module app;\n",
        "trait Mapper\n",
        "{\n",
        "    func default_map<T>(pos value: T) -> T\n",
        "    {\n",
        "        return value;\n",
        "    }\n",
        "    func explicit_map<T>(pos value: T) -> T;\n",
        "}\n",
        "struct Value {}\n",
        "impl ValueMapper = Value(Mapper)\n",
        "{\n",
        "    func explicit_map<T>(pos value: T) -> T\n",
        "    {\n",
        "        return value;\n",
        "    }\n",
        "}\n",
        "using ValueMapper;\n",
        "func read(pos value: &Value) -> i32\n",
        "{\n",
        "    return value.default_map<i32>(1) + value.explicit_map<i32>(2);\n",
        "}\n",
    ));

    let key = source_function_body_key(&compilation, "read");

    let selections = compilation
        .semantic_selections(key.clone())
        .unwrap_or_else(|error| panic!("generic trait calls must select: {error:?}"));

    assert!(selections.diagnostics().is_empty(), "{:?}", selections.diagnostics());

    let lowered = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("generic trait calls must lower: {error:?}"));

    assert!(lowered.diagnostics().is_empty(), "{:?}", lowered.diagnostics());
}

#[test]
fn participating_trait_methods_report_each_ambiguous_implementation() {
    let compilation = compilation(concat!(
        "module app;\n",
        "trait First\n",
        "{\n",
        "    func inspect() -> i32\n",
        "    {\n",
        "        return 1;\n",
        "    }\n",
        "}\n",
        "trait Second\n",
        "{\n",
        "    func inspect() -> i32\n",
        "    {\n",
        "        return 2;\n",
        "    }\n",
        "}\n",
        "struct Value {}\n",
        "impl ValueFirst = Value(First) {}\n",
        "impl ValueSecond = Value(Second) {}\n",
        "func read(pos value: &Value) -> i32\n",
        "{\n",
        "    return value.inspect();\n",
        "}\n",
    ));

    let selections = compilation
        .semantic_selections(source_function_body_key(&compilation, "read"))
        .unwrap_or_else(|error| panic!("ambiguous trait method must recover: {error:?}"));

    let diagnostics = selections.diagnostics();
    let mut ambiguous = diagnostics.by_kind(DiagnosticKind::CheckingAmbiguousCandidate);

    let Some(diagnostic) = ambiguous.next() else {
        panic!("one ambiguous trait method diagnostic expected: {diagnostics:?}");
    };

    assert!(ambiguous.next().is_none(), "{diagnostics:?}");

    let Some(DiagnosticArgValue::SelectionCandidates(candidates)) = diagnostic
        .args()
        .iter()
        .find(|argument| argument.name() == DiagnosticArgName::SelectionCandidates)
        .map(DiagnosticArg::value)
    else {
        panic!("ambiguous trait method must retain its implementations: {diagnostic:?}");
    };

    assert_eq!(candidates.omitted_count(), 0);
    assert_eq!(candidates.candidates().len(), 2);
    assert_eq!(diagnostic.related_locations().len(), 2);

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingAmbiguousCandidate);
}

#[test]
fn a_named_implementation_without_a_trait_is_a_syntax_error() {
    let compilation = compilation("module app; struct Value {} impl Named = Value {}");
    let diagnostics = compilation.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::SyntaxExpectedToken);
}

#[test]
fn trait_method_conditions_are_checked_at_calls_without_generic_arguments() {
    let cases = [
        // A condition on `Self` reads the receiver's type.
        (
            "trait Other {} trait Source { func show() with(Self: Other) {} }
             impl ProducerSource = Producer(Source) {} impl ProducerOther = Producer(Other) {}
             func main() { let producer = Producer { marker = 0 }; producer.show(); }",
            None,
        ),
        (
            "trait Other {} trait Source { func show() with(Self: Other) {} }
             impl ProducerSource = Producer(Source) {}
             func main() { let producer = Producer { marker = 0 }; producer.show(); }",
            Some(DiagnosticKind::CheckingNoApplicableCandidate),
        ),
        // The body can call the members of the trait that the condition names.
        (
            "trait Other { func other() -> i32; } trait Source { func show() with(Self: Other) { _ = self.other(); } }
             impl ProducerSource = Producer(Source) {} impl ProducerOther = Producer(Other) { func other() -> i32 { return 1; } }
             func main() { let producer = Producer { marker = 0 }; producer.show(); }",
            None,
        ),
        // A condition on the trait's own type parameter reads the implemented trait's argument.
        (
            "trait Other {} struct Marked {} impl MarkedOther = Marked(Other) {}
             trait Holder<T> { func show() with(T: Other) {} }
             impl ProducerHolder = Producer(Holder<Marked>) {}
             func main() { let producer = Producer { marker = 0 }; producer.show(); }",
            None,
        ),
        (
            "trait Other {} struct Marked {}
             trait Holder<T> { func show() with(T: Other) {} }
             impl ProducerHolder = Producer(Holder<Marked>) {}
             func main() { let producer = Producer { marker = 0 }; producer.show(); }",
            Some(DiagnosticKind::CheckingNoApplicableCandidate),
        ),
        // Generic code calls the method only where its own conditions give the method's.
        (
            "trait Source { type Item; func item() -> Item; func discard() with(disposable<Item>()) { let kept = self.item(); } }
             impl ProducerSource = Producer(Source) { type Item = i32; func item() -> i32 { return 1; } }
             func drop_all<P>(pos producer: P) with(P: Source, disposable<P>(), disposable<P(Source).Item>()) { producer.discard(); }
             func main() { drop_all(Producer { marker = 0 }); }",
            None,
        ),
        (
            "trait Source { type Item; func item() -> Item; func discard() with(disposable<Item>()) { let kept = self.item(); } }
             impl ProducerSource = Producer(Source) { type Item = i32; func item() -> i32 { return 1; } }
             func drop_all<P>(pos producer: P) with(P: Source, disposable<P>()) { producer.discard(); }
             func main() { drop_all(Producer { marker = 0 }); }",
            Some(DiagnosticKind::CheckingTypeConditionNotSatisfied),
        ),
    ];

    for (declarations, expected) in cases {
        let application = compilation(&format!("module app; struct Producer {{ marker: i32; }} {declarations}"));

        let diagnostics = application.check_diagnostics();

        match expected {
            None => assert!(diagnostics.is_empty(), "{declarations}: {diagnostics:?}"),
            Some(kind) => assert_goal_state_diagnostic_kind(diagnostics, kind),
        }
    }
}

#[test]
fn implementations_that_need_themselves_for_ever_larger_types_are_rejected() {
    for declarations in [
        // The constraint wraps the implementing type once more.
        "impl Wrap<T>(Show) with(Wrap<Wrap<T>>: Show) {}
         func use_it() { need<Wrap<i32>>(); }",
        // The constraint puts the type argument in a tuple, and generic code needs the implementation.
        "impl Wrap<T>(Show) with(Wrap<(T,)>: Show) {}
         func use_it<U>() { need<Wrap<U>>(); }",
        // The growing type argument belongs to another struct.
        "struct Pair<T> { left: T; }
         impl Pair<T>(Show) with(Pair<Wrap<T>>: Show) {}
         func use_it() { need<Pair<i32>>(); }",
    ] {
        let application = compilation(&format!(
            "module app; trait Show {{}} struct Wrap<T> {{ value: T; }} func need<T>() with(T: Show) {{}} {declarations}"
        ));

        assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            DiagnosticKind::CheckingGrowingImplementationSearch,
        );
    }
}

/// Constants contain no other constants, so a search whose generic arguments only grow in a constant stops where it
/// needs the same implementation many times without reaching a smaller type. That search nests far deeper than
/// the stack of a test thread holds.
#[test]
fn implementations_that_grow_only_in_constants_are_reported() {
    let application = compilation(
        "module app;
         trait Show {}
         struct Counter<const N: usize> { value: i32; }
         impl Counter<N>(Show) with(Counter<N + 1>: Show) {}
         func need<T>() with(T: Show) {}
         func use_it() { need<Counter<0>>(); }",
    );

    assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingGrowingImplementationSearch,
    );
}

#[test]
fn implementations_needed_for_deep_but_shrinking_types_are_accepted() {
    for declarations in [
        // Each level needs the implementation for the smaller type inside.
        "impl Wrap<T>(Show) with(T: Show) {}
         impl Leaf(Show) {}
         func use_it() { need<Wrap<Wrap<Wrap<Wrap<Leaf>>>>>(); }",
        // A larger type that another implementation provides doesn't grow the search.
        "trait Plain {}
         impl Wrap<T>(Show) with(T: Plain) {}
         impl Leaf(Plain) {}
         impl Leaf(Show) with(Wrap<Leaf>: Show) {}
         func use_it() { need<Leaf>(); }",
        // Generic code relies on its own constraint for the innermost type.
        "impl Wrap<T>(Show) with(T: Show) {}
         func use_it<U>() with(U: Show) { need<Wrap<Wrap<U>>>(); }",
    ] {
        let application = compilation(&format!(
            "module app; trait Show {{}} struct Wrap<T> {{ value: T; }} struct Leaf {{ marker: i32; }}
             func need<T>() with(T: Show) {{}} {declarations}"
        ));

        let diagnostics = application.check_diagnostics();

        assert!(diagnostics.is_empty(), "{declarations}: {diagnostics:?}");
    }
}

#[test]
fn a_borrow_selects_the_implementation_that_borrows() {
    let source = |receiver: &str| {
        format!(
            "module app;

            trait Visit
            {{
                consume func visit() -> i32;
            }}

            struct Item {{}}

            impl ItemVisit = Item(Visit)
            {{
                consume func visit() -> i32 {{ return 1; }}
            }}

            impl BorrowedItemVisit = &Item(Visit)
            {{
                consume func visit() -> i32 {{ return 2; }}
            }}

            func use(pos item: {receiver}) -> i32
            {{
                return item.visit();
            }}"
        )
    };

    for receiver in ["&Item", "Item"] {
        let source = source(receiver);

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
    }
}

#[test]
fn a_method_cannot_consume_what_a_borrow_reaches() {
    let compilation = compilation(
        "module app;

        struct Item {}

        impl Item
        {
            consume func finish() {}
        }

        func run(pos item: &Item)
        {
            item.finish();
        }",
    );

    assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingIncompatibleCandidate);
}

/// An implementation for every argument of the trait, which its subject doesn't mention.
const LIMITED: &str = "module app;

    trait Limited<const LIMIT: i32>
    {
        func limit() -> i32;
        func twice() -> i32;
        func other() -> i32 { return LIMIT; }
        static func shared() -> i32;
    }

    trait Kind { func kind() -> i32; }
    trait Sink<T> { func put(pos value: &T) -> i32; }
    trait Sorted<T> { func sorted() -> i32; }

    struct Line {}

    impl Line(Limited<N>)
    {
        func limit() -> i32 { return N; }
        func twice() -> i32 { return self.limit() + self.limit(); }
        static func shared() -> i32 { return N; }
    }

    impl Line(Sink<V>) { func put(pos value: &V) -> i32 { return 1; } }
    impl Line(Sorted<V>) with(V: Kind) { func sorted() -> i32 { return 1; } }";

#[test]
fn a_use_of_a_member_must_determine_every_parameter_of_its_implementation() {
    for (declaration, name) in [
        ("func f(pos line: Line) -> i32 { return line.limit(); }", "N"),
        ("func f(pos line: &Line) -> i32 { return line.other(); }", "N"),
        ("func f() -> i32 { return Line.shared(); }", "N"),
        ("func f() -> i32 { let shared = Line.shared; return 1; }", "N"),
        // An argument of the call says nothing about the trait that the caller means.
        (
            "func f(pos line: &Line, pos value: &i32) -> i32 { return line.put(value); }",
            "V",
        ),
        // Nothing can meet a constraint on the open parameter either.
        ("func f(pos line: &Line) -> i32 { return line.sorted(); }", "V"),
        (
            "trait Other<const LIMIT: i32> { func limit_of() -> i32; }
            impl Line(Other<M>) { func limit_of() -> i32 { return self.limit(); } }",
            "N",
        ),
    ] {
        let compilation = compilation(&format!("{LIMITED} {declaration}"));
        let diagnostics = compilation.check_diagnostics();

        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingUndeterminedImplementationParameter);

        let reported = diagnostics
            .by_kind(DiagnosticKind::CheckingUndeterminedImplementationParameter)
            .next()
            .expect("the open parameter is reported");

        assert_eq!(
            reported.args().iter().find_map(|argument| match argument.value() {
                DiagnosticArgValue::DeclarationName(name) => Some(name.as_str()),
                _ => None,
            }),
            Some(name),
            "{declaration}"
        );

        // The implementation is in this source.
        assert_eq!(reported.related_locations().len(), 1, "{declaration}");
    }
}

#[test]
fn a_named_trait_application_determines_the_parameters_of_its_implementation() {
    for declaration in [
        "func f(pos line: &Line) -> i32 { return line(Limited<3>).limit() + line(Limited<4>).twice(); }",
        "func f() -> i32 { return Line(Limited<3>).shared(); }",
        "func f(pos line: &Line, pos value: &i32) -> i32 { return line(Sink<i32>).put(value); }",
        "func f(pos line: &Line) -> i32 with(Line: Limited<3>) { return line.limit(); }",
        "func f<S>(pos value: &S) -> i32 with(S: Limited<3>) { return value.limit(); }
        func g(pos line: &Line) -> i32 { return f<Line>(line); }",
        "func f(pos line: &view Limited<3>) -> i32 { return line.limit(); }",
    ] {
        let compilation = compilation(&format!("{LIMITED} {declaration}"));

        assert_goal_state_diagnostic_outcome(compilation.check_diagnostics(), None, declaration);
    }
}

#[test]
fn one_implementation_for_every_type_is_called_for_the_innermost_type_that_the_receiver_allows() {
    let declarations = "module app;
        trait Source { func take() -> u32; mut func change() -> u32; consume func finish() -> u32; }
        impl T(Source) with(disposable<T>()) {
            func take() -> u32 { return 1; }
            mut func change() -> u32 { return 1; }
            consume func finish() -> u32 { return 1; }
        }
        struct Silent {}";

    for (parameter, call, calls_borrow) in [
        ("source: Silent", "take", false),
        ("source: &Silent", "take", false),
        ("source: &mut Silent", "take", false),
        ("source: &mut Silent", "change", false),
        ("source: box Silent", "finish", false),
        ("source: &Silent", "finish", true),
        ("mut source: &Silent", "change", true),
    ] {
        let source = format!("{declarations} func read(pos {parameter}) -> u32 {{ return source.{call}(); }}");
        let compilation = compilation(&source);

        bray_testing::assert_error_free(compilation.check_diagnostics(), true, &source);

        let key = source_function_body_key(&compilation, "read");

        let selections = compilation
            .semantic_selections(key)
            .unwrap_or_else(|error| panic!("the call must publish its selection: {error:?}"));

        let values = compilation
            .semantic_value_store()
            .unwrap_or_else(|error| panic!("semantic values must be available: {error:?}"));

        let subjects = selections
            .value()
            .entries()
            .iter()
            .filter_map(|entry| match entry.selection() {
                SemanticSelection::Call(call) => call.witnesses().first(),
                _ => None,
            })
            .map(|witness| values.type_data(witness.requirement().subject()))
            .collect::<Vec<_>>();

        let [subject] = subjects.as_slice() else {
            panic!("the body has one call through a trait: {subjects:?}");
        };

        match subject {
            TypeData::Borrow { .. } => assert!(calls_borrow, "{source}"),
            TypeData::Named { .. } => assert!(!calls_borrow, "{source}"),
            _ => panic!("{source}: {subject:?}"),
        }
    }
}

#[test]
fn separate_implementations_for_a_type_and_its_borrow_stay_ambiguous() {
    let compilation = compilation(
        "module app;
        trait Source { func take() -> u32; }
        struct Silent {}
        impl Silent(Source) { func take() -> u32 { return 1; } }
        impl &Silent(Source) { func take() -> u32 { return 2; } }
        func read(pos source: &Silent) -> u32 { return source.take(); }",
    );

    assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingAmbiguousCandidate);
}

#[test]
fn a_method_that_changes_a_borrow_needs_a_mutable_place_that_holds_it() {
    for (subject, parameter, valid) in [
        ("&Silent", "mut source: &Silent", true),
        ("&Silent", "source: &Silent", false),
        ("&Silent", "source: &mut &Silent", true),
        ("&Silent", "source: &&Silent", false),
        ("&mut Silent", "mut source: &mut Silent", true),
        ("&mut Silent", "source: &mut Silent", false),
        ("Silent", "source: &mut Silent", true),
        ("Silent", "source: &mut &Silent", false),
    ] {
        let source = format!(
            "module app;
            trait Source {{ mut func change() -> u32; }}
            struct Silent {{}}
            impl {subject}(Source) {{ mut func change() -> u32 {{ return 1; }} }}
            func read(pos {parameter}) -> u32 {{ return source.change(); }}"
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, &source);

        if !valid {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingIncompatibleCandidate);
        }
    }
}

#[test]
fn a_borrow_of_a_borrow_that_ends_with_the_body_cannot_leave_it() {
    let compilation = compilation(
        "module app;
        struct Silent {}
        func escape(pos source: &Silent) -> &&Silent { return &(&source.*); }",
    );

    assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}
