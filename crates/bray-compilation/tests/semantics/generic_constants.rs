use bray_diagnostics::{DiagnosticKind, DiagnosticRelatedLocationKind};
use bray_messages::DiagnosticRenderer;
use bray_testing::{assert_goal_state_diagnostic_kind, assert_goal_state_diagnostic_outcome};

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    module app;

    const ZERO: usize = 0;

    struct Sized<const N: usize> { values: [u8; 1 / N]; }

    struct Outer<const N: usize> { inner: Sized<N>; }

    union Choice<const N: usize>
    {
        Full(value: Sized<N>);
        Empty;
    }

    struct Plain<const N: usize> { values: [u8; N]; }

    func make<const N: usize>() -> usize
    {
        const HALF: usize = 10 / N;

        return HALF;
    }

    func through<const N: usize>() -> usize { return make<N>(); }

    func argument<const N: usize>() -> usize { return make<1 / N>(); }
"#;

/// Checks declarations and compares the text that each division by zero points at, in source order.
fn assert_divisions(declarations: &str, expected: &[&str]) {
    let source = format!("{DECLARATIONS}{declarations}");

    let expected = expected
        .iter()
        .map(|text| (DiagnosticKind::CheckingConstantDivisionByZero, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&source), expected, "{declarations}");
}

#[test]
fn a_type_whose_constants_fail_for_its_arguments_is_an_error_where_it_is_used() {
    assert_divisions(
        r#"
            struct Field { value: Sized<0>; }

            func parameter(pos value: &Sized<0>) {}

            func allowed(pos value: &Sized<1>, pos plain: &Plain<0>) {}

            func local(pos value: &Sized<2>)
            {
                let nothing: Sized<ZERO>? = none;
            }
        "#,
        &["Sized<0>", "&Sized<0>", "Sized<ZERO>?"],
    );
}

#[test]
fn a_type_that_passes_its_arguments_on_is_an_error_where_it_is_used() {
    assert_divisions(
        r#"
            func outer(pos value: &Outer<0>) {}

            func choice(pos value: &[Choice<0>]) {}

            func allowed(pos first: &Outer<1>, pos second: &Choice<1>) {}

            func open<const N: usize>(pos value: &Outer<N>) {}
        "#,
        &["&Outer<0>", "&[Choice<0>]"],
    );
}

#[test]
fn a_call_whose_constants_fail_for_its_arguments_is_an_error() {
    assert_divisions(
        r#"
            func calls() -> usize
            {
                let good = make<2>() + through<1>() + argument<1>();

                return good + make<0>() + through<0>() + argument<0>() + argument<2>();
            }
        "#,
        &[
            "make<0>()",
            "through<0>()",
            "argument<0>()",
            "argument<2>()",
        ],
    );
}

#[test]
fn a_destructor_whose_constants_fail_for_its_type_is_an_error_where_the_type_is_used() {
    assert_divisions(
        r#"
            struct Guard<const N: usize>
            {
                value: u8;

                destruct()
                {
                    const PART: usize = 8 / N;

                    let kept = PART;
                }
            }

            func good(guard: Guard<2>) {}

            func bad(guard: Guard<0>) {}
        "#,
        &["Guard<0>"],
    );
}

#[test]
fn a_call_with_a_target_sized_argument_checks_the_constraints_of_the_function() {
    let source = r#"
        module app;

        func limited<const N: usize>() -> usize
            with(N > 1)
        {
            return N;
        }

        func good() -> usize { return limited<2>(); }

        func bad() -> usize { return limited<1>(); }
    "#;

    assert_eq!(
        source_errors(source),
        [(DiagnosticKind::CheckingNoApplicableCandidate, "limited<1>()".to_owned())],
    );
}

#[test]
fn a_type_with_a_target_sized_argument_checks_its_constraints_where_it_is_written() {
    let source = r#"
        module app;

        struct Limited<const N: usize>
            with(N > 1)
        {
            value: u8;
        }

        func good(pos value: &Limited<2>) {}

        func bad(pos value: &Limited<1>) {}
    "#;

    assert_eq!(
        source_errors(source),
        [(
            DiagnosticKind::CheckingGenericTypeConstraintUnsatisfied,
            "&Limited<1>".to_owned(),
        )],
    );
}

#[test]
fn a_call_that_selects_an_implementation_follows_its_constants() {
    assert_divisions(
        r#"
            trait Counted { func count() -> usize; }

            struct Items<const N: usize> { value: u8; }

            impl Items<N>(Counted)
            {
                func count() -> usize
                {
                    let values: [u8; 1 / N] = [0; 1 / N];

                    return values.length();
                }
            }

            func counted<T>(pos value: &T) -> usize
                with(T: Counted)
            {
                return value.count();
            }

            func calls(pos good: &Items<1>, pos bad: &Items<0>) -> usize
            {
                return counted<Items<1>>(good) + counted<Items<0>>(bad);
            }
        "#,
        &["counted<Items<0>>(bad)"],
    );
}

#[test]
fn a_call_of_a_trait_default_follows_its_constants_for_each_type() {
    assert_divisions(
        r#"
            trait Halved
            {
                const COUNT: usize;

                func half() -> usize
                {
                    const HALF: usize = 10 / Self.COUNT;

                    return HALF;
                }
            }

            struct One {}

            impl OneHalved = One(Halved) { const COUNT: usize = 1; }

            struct Zero {}

            impl ZeroHalved = Zero(Halved) { const COUNT: usize = 0; }

            func half_of<T>(pos value: &T) -> usize with(T: Halved) { return value.half(); }

            func constrained(pos one: &One, pos zero: &Zero) -> usize { return half_of(one) + half_of(zero); }

            func direct(pos one: &One, pos zero: &Zero) -> usize { return one.half() + zero.half(); }
        "#,
        &["half_of(zero)", "zero.half()"],
    );
}

#[test]
fn an_operator_of_a_generic_declaration_follows_the_constants_of_its_implementation() {
    assert_divisions(
        r#"
            struct Row<const N: usize> { first: i32; }

            impl RowAdd = Row<N>(Add<Row<N>>)
            {
                type Output = usize;

                func add(pos rhs: &Row<N>) -> usize
                {
                    const HALF: usize = 10 / N;

                    return HALF;
                }
            }

            func sum<T>(pos left: &T, pos right: &T) -> usize with(T: Add<T>, T(Add<T>).Output == usize)
            {
                return left.* + right.*;
            }

            func sums(pos good: &Row<1>, pos bad: &Row<0>) -> usize { return sum(good, good) + sum(bad, bad); }
        "#,
        &["sum(bad, bad)"],
    );
}

#[test]
fn a_declaration_that_applies_itself_to_other_arguments_is_searched_once() {
    assert_divisions(
        r#"
            struct Node<const N: usize> { next: box Node<N>?; values: [u8; 4 / N]; }

            func good(pos value: &Node<2>) {}

            func bad(pos value: &Node<0>) {}
        "#,
        &["&Node<0>"],
    );
}

#[test]
fn a_constraint_that_can_fail_is_an_error_only_where_it_is_written() {
    let source = r#"
        module app;

        struct Limited<const N: usize>
            with(10 / N > 1)
        {
            value: u8;
        }

        func limited<const N: usize>() -> usize
            with(10 / N > 2)
        {
            return N;
        }

        func parameter(pos good: &Limited<2>, pos bad: &Limited<0>) {}

        func calls() -> usize { return limited<2>() + limited<0>(); }
    "#;

    assert_eq!(
        source_errors(source),
        ["10 / N > 1", "10 / N > 2"].map(|text| (DiagnosticKind::CheckingExecutionGuaranteeNotProven, text.to_owned())),
    );
}

#[test]
fn a_constant_with_an_error_of_its_own_gives_no_other_error() {
    assert_divisions(
        r#"
            const WRONG: usize = 1 / ZERO;

            struct Table<const N: usize> { values: [u8; N + WRONG]; }

            func table(pos value: &Table<1>) {}

            func call<const N: usize>() -> usize
            {
                const INNER: usize = N + WRONG;
                const OTHER: usize = 2 / ZERO;

                return INNER + OTHER;
            }

            func calls() -> usize { return call<1>(); }
        "#,
        &["1 / ZERO", "2 / ZERO"],
    );
}

#[test]
fn a_failed_constant_shows_the_declaration_that_computes_it() {
    let compilation = compilation(&format!("{DECLARATIONS} func bad(pos value: &Sized<0>) {{}}"));
    let diagnostics = compilation.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingConstantDivisionByZero);

    assert!(diagnostics.errors().all(|diagnostic| {
        diagnostic
            .related_locations()
            .iter()
            .any(|related| related.kind() == DiagnosticRelatedLocationKind::ConstantWithoutValue)
    }));
}

#[test]
fn a_constant_from_an_array_length_is_the_constant_of_a_type() {
    for (declarations, body) in [
        (
            "func add<const N: usize>(pos numbers: &[i32; N], row: &Row<N>) {}",
            "add(&numbers, row = &row); add<2>(&numbers, row = &row);",
        ),
        (
            "func add<const N: usize>(pos row: &Row<N>, numbers: &[i32; N]) {}",
            "add(&row, numbers = &numbers);",
        ),
        (
            "trait Matches {}
            impl PairMatches = ([i32; N], Row<N>)(Matches) {}
            func add<T>(pos value: &T) with(T: Matches) {}",
            "add<([i32; 2], Row<2>)>(&(numbers, row));",
        ),
        (
            "trait Matches {}
            impl EqualMatches = ([i32; N], Row<N>)(Matches) {}
            impl OtherMatches = ([i32; 2], Row<3>)(Matches) {}",
            "",
        ),
    ] {
        let source = format!(
            "module app;

            struct Row<const N: usize> {{ first: i32; }}
            {declarations}

            func run(pos numbers: [i32; 2], row: Row<2>) {{ {body} }}"
        );

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
    }
}

#[test]
fn a_parameter_of_array_type_takes_an_array_of_its_length() {
    let declarations = |argument: &str| {
        format!(
            r#"
    module app;

    const PAIR: [usize; 2] = [5, 6];

    func second<const VALUES: [usize; 2]>() -> usize {{ return VALUES[1]; }}

    func use() -> usize {{ return second<{argument}>(); }}
"#
        )
    };

    for argument in ["PAIR", "[5, 6]", "[7; 2]"] {
        assert_eq!(source_errors(&declarations(argument)), [], "{argument}");
    }

    assert_eq!(
        source_errors(&declarations("[5, 6, 7]")),
        [(DiagnosticKind::CheckingIncompatibleExpressionType, "[5, 6, 7]".to_owned())]
    );
}

/// Declarations whose const parameter types name other parameters.
const DEPENDENT: &str = "
    module app;

    struct Tagged<T, const VALUE: T> { inner: T; }

    impl Tagged<E, TAG> { const func tag() -> usize with(E: Copyable) { return 1; } }

    impl Tagged<usize, SIZE>
    {
        const func size() -> usize { return SIZE; }

        const func add<const MORE: [usize; 2]>() -> usize { return SIZE % 100 + MORE[1] % 100; }
    }

    struct Rows<const N: usize, const VALUES: [usize; N]> { items: [u8; VALUES[N - 1]]; }

    struct Holder<T, const N: usize> { items: [T; N]; }

    impl Holder<E, COUNT>
    {
        const func pick<const PLACES: [usize; COUNT]>() -> usize with(COUNT > 1) { return PLACES[1]; }

        static const func sum<const PLACES: [usize; COUNT]>() -> usize with(COUNT > 1) { return PLACES[0] % 100 + PLACES[1] % 100; }

        const func value<const VALUE: E>() -> usize with(E: Copyable) { return 3; }
    }

    trait Reads<T, const N: usize>
    {
        static const func first<const VALUE: T>() -> usize;

        const func at<const PLACES: [T; N]>() -> usize;
    }

    struct Low {}

    impl LowReads = Low(Reads<usize, 2>)
    {
        static const func first<const VALUE: usize>() -> usize { return VALUE; }

        const func at<const PLACES: [usize; 2]>() -> usize { return PLACES[1]; }
    }

    const func pick<T, const VALUE: T>() -> T with(T: Copyable) { return VALUE; }

    const func last<const N: usize, const VALUES: [usize; N]>() -> usize with(N > 0) { return VALUES[N - 1]; }

    const func through<T, const VALUE: T>() -> T with(T: Copyable) { return pick<T, VALUE>(); }

    const func through_all<const N: usize, const VALUES: [usize; N]>() -> usize with(N > 0)
    {
        return last<N, VALUES>();
    }

    const func tag_of<T, const VALUE: T>(pos tagged: &Tagged<T, VALUE>) -> T with(T: Copyable) { return VALUE; }

    const func at<T>(pos value: &T) -> usize with(T: Reads<usize, 2>) { return value.at<[7, 9]>(); }

    const func constructed() -> usize
    {
        let tagged = Tagged<usize, 5> { inner = 1 };
        let holder = Holder<u8, 2> { items = [1, 2] };

        return tagged.size() % 100 + tagged.add<[1, 2]>() % 100 + tag_of(&tagged) % 100 + tagged.tag() % 100
            + holder.pick<[3, 4]>() % 100 + holder.value<200>() % 100;
    }

    const func referenced() -> usize
    {
        let read: const func() -> usize = pick<usize, 12>;
        let sum: const func() -> usize = Holder<u8, 2>.sum<[8, 9]>;
        let first: const func() -> usize = Low.first<4>;

        return read() % 100 + sum() % 100 + first() % 100 + referenced_through<Low>() % 100;
    }

    const func referenced_through<T>() -> usize with(T: Reads<usize, 2>)
    {
        let first: const func() -> usize = T.first<5>;

        return first();
    }
";

#[test]
fn a_constant_argument_has_the_declared_type_for_the_arguments_before_it() {
    for (value, expected) in [
        ("pick<usize, 5>()", 5),
        ("last<2, [7, 8]>()", 8),
        ("through<usize, 6>()", 6),
        ("through_all<3, [1, 2, 3]>()", 3),
        ("Holder<u8, 2>.sum<[8, 9]>()", 17),
        ("constructed()", 25),
        ("referenced()", 38),
        ("at(&Low {})", 9),
    ] {
        let source = format!("{DEPENDENT} func check() {{ let bytes: [u8; {value}] = [0; {expected}]; }}");

        assert_eq!(source_errors(&source), [], "{value}");
    }

    for declaration in [
        "struct Outer { tagged: Tagged<bool, true>; rows: Rows<2, [1, 3]>; }",
        "struct Outer {} impl Outer { type Small = Tagged<i8, -9>; }",
        "trait Shown {} impl TaggedShown = Tagged<bool, false>(Shown) {}",
        "func rows<const N: usize, const VALUES: [usize; N]>(pos rows: &Rows<N, VALUES>) {}",
    ] {
        assert_eq!(source_errors(&format!("{DEPENDENT} {declaration}")), [], "{declaration}");
    }
}

#[test]
fn self_in_the_type_of_a_const_parameter_is_the_type_of_the_receiver() {
    const SELVES: &str = "
        module app;

        trait Marked
        {
            func one<const VALUE: Self>() -> i32;
            static func all<const VALUES: [Self; 2]>() -> i32;
            func kept<const VALUE: Self>() -> i32 { return 1; }
        }

        impl MarkedInt = i32(Marked)
        {
            func one<const VALUE: Self>() -> i32 { return VALUE; }
            static func all<const VALUES: [Self; 2]>() -> i32 { return VALUES[0]; }
        }

        struct Low { value: i32; }

        impl Low { static func same<const VALUE: Self>() -> i32 { return VALUE.value; } }

        struct Cell<T> { value: T; }

        impl Cell<E> { static func same<const VALUE: Self>() -> i32 { return 1; } }
    ";

    for declaration in [
        "func check<T, const V: T>(pos value: &T) -> i32 with(T: Marked) { return value.one<V>(); }",
        "func check<T, const V: T>(pos value: &T) -> i32 with(T: Marked) { return value.kept<V>(); }",
        "func check<T, const V: [T; 2]>() -> i32 with(T: Marked) { return T.all<V>(); }",
        "func check<T, const V: [T; 2]>() -> i32 with(T: Marked) { return T(Marked).all<V>(); }",
        "func check<T, const V: [T; 2]>() with(T: Marked) { let read: func() -> i32 = T.all<V>; }",
        "func check(pos value: &i32) -> i32 { return value.one<3>() + value.kept<4>() + i32.all<[5, 6]>(); }",
        "func check() { let read: func() -> i32 = i32.all<[5, 6]>; }",
        "func check<const V: Low>() -> i32 { return Low.same<V>(); }",
        "func check<const V: Low>() { let read: func() -> i32 = Low.same<V>; }",
        "func check<T, const V: Cell<T>>() -> i32 { return Cell<T>.same<V>(); }",
        "func check<T, const V: Cell<T>>() { let read: func() -> i32 = Cell<T>.same<V>; }",
    ] {
        assert_eq!(source_errors(&format!("{SELVES} {declaration}")), [], "{declaration}");
    }

    assert_eq!(
        source_errors(&format!(
            "{SELVES} func check<T, const V: i32>(pos value: &T) -> i32 with(T: Marked) {{ return value.one<V>(); }}"
        )),
        [(DiagnosticKind::CheckingIncompatibleExpressionType, "V".to_owned())]
    );
}

#[test]
fn a_constant_argument_of_another_type_is_reported_with_the_declared_type_for_the_arguments() {
    for (declaration, argument, expected, actual) in [
        ("func check() { pick<i32, true>(); }", "true", "i32", "bool"),
        (
            "func check() { last<2, [1, 2, 3]>(); }",
            "[1, 2, 3]",
            "[usize; 2]",
            "[usize; 3]",
        ),
        (
            "func check(pos holder: &Holder<u8, 4>) { holder.pick<[1, 2]>(); }",
            "[1, 2]",
            "[usize; 4]",
            "[usize; 2]",
        ),
        (
            "func check(pos low: &Low) { low.at<[1, 2, 3]>(); }",
            "[1, 2, 3]",
            "[usize; 2]",
            "[usize; 3]",
        ),
        ("func check(pos tagged: &Tagged<i32, true>) {}", "true", "i32", "bool"),
        (
            "func check() { let read: func() -> i32 = pick<i32, true>; }",
            "true",
            "i32",
            "bool",
        ),
        (
            "func check() { let sum: func() -> usize = Holder<u8, 4>.sum<[1, 2]>; }",
            "[1, 2]",
            "[usize; 4]",
            "[usize; 2]",
        ),
        ("func check<T, const VALUE: T>() { pick<i32, VALUE>(); }", "VALUE", "i32", "T"),
        ("func check<T>() with(T: Copyable) { pick<T, 5>(); }", "5", "T", "i32"),
    ] {
        let source = format!("{DEPENDENT} {declaration}");

        assert_eq!(
            source_errors(&source),
            [(DiagnosticKind::CheckingIncompatibleExpressionType, argument.to_owned())],
            "{declaration}"
        );

        let compilation = compilation(&source);
        let errors = compilation.check_diagnostics().errors().collect::<Vec<_>>();
        let rendered = DiagnosticRenderer::english().render(errors[0]);
        let text = rendered.message();

        assert!(
            text.contains(&format!("expected {expected}, but found {actual}")),
            "{declaration}: {text}"
        );
    }
}

#[test]
fn an_error_in_an_earlier_argument_is_reported_once() {
    for declaration in [
        "func check() { last<missing, [1, 2]>(); }",
        "func check(pos tagged: &Tagged<missing, 5>) {}",
    ] {
        assert_eq!(
            source_errors(&format!("{DEPENDENT} {declaration}")),
            [(DiagnosticKind::BindingUnresolvedName, "missing".to_owned())],
            "{declaration}"
        );
    }
}

#[test]
fn the_type_of_a_const_parameter_is_checked_at_its_declaration() {
    for (parameters, kind, place) in [
        (
            "const V: [i32; true]",
            DiagnosticKind::CheckingIncompatibleExpressionType,
            "true",
        ),
        ("const V: [i32; missing]", DiagnosticKind::BindingUnresolvedName, "missing"),
        (
            "const B: bool, const V: [i32; B]",
            DiagnosticKind::CheckingIncompatibleExpressionType,
            "B",
        ),
    ] {
        for declaration in [
            format!("func check<{parameters}>() {{}}"),
            format!("struct Check<{parameters}> {{ first: i32; }}"),
        ] {
            assert_eq!(
                source_errors(&format!("module app; {declaration}")),
                [(kind, place.to_owned())],
                "{declaration}"
            );
        }
    }
}

#[test]
fn many_constant_arguments_can_depend_on_the_arguments_before_them() {
    const COUNT: usize = 40;

    let parameters = (0..COUNT)
        .map(|index| format!("const A{index}: T"))
        .collect::<Vec<_>>()
        .join(", ");

    let arguments = vec!["0"; COUNT].join(", ");
    let nested = (0..COUNT).fold("i32".to_owned(), |inner, _| format!("Link<{inner}, 1, [0]>"));

    assert_eq!(
        source_errors(&format!(
            "module app;

            struct Link<T, const N: usize, const VALUE: [i32; N]> {{ inner: T; }}
            struct List<T, {parameters}> {{ first: T; }}
            trait Listed<T> {{ func listed<{parameters}>() -> i32; }}

            func list<T, {parameters}>() {{}}
            func both(pos left: &List<i32, {arguments}>, pos right: &List<i32, {arguments}>) {{}}
            func linked(pos left: &{nested}, pos right: &{nested}) {{}}

            func check(pos list_value: &List<i32, {arguments}>, pos link: &{nested})
            {{
                list<i32, {arguments}>();
                both(list_value, list_value);
                linked(link, link);
            }}

            func member<U>(pos value: &U) -> i32 with(U: Listed<i32>) {{ return value.listed<{arguments}>(); }}"
        )),
        []
    );
}

#[test]
fn a_const_parameter_can_have_a_type_that_a_trait_member_names() {
    let source = "
        module app;

        trait Holds { type Item; }
        struct Low {}
        impl LowHolds = Low(Holds) { type Item = u8; }

        const func held<T, const VALUE: T(Holds).Item>() -> usize with(T: Holds) { return 1; }
    ";

    assert_eq!(source_errors(&format!("{source} func check() {{ held<Low, 200>(); }}")), []);

    assert_eq!(
        source_errors(&format!("{source} func check() {{ held<Low, true>(); }}")),
        [(DiagnosticKind::CheckingIncompatibleExpressionType, "true".to_owned())]
    );
}
