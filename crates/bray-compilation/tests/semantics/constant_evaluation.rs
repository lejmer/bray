use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

const DECLARATIONS: &str = r#"
    module app;

    struct Pair { left: u32; right: u32; }

    static COUNT: u32 = 1;
    static PAIR: Pair = { left = 1, right = 2 };

    func plain(pos value: u32) -> u32 executes(pure, total) { return value; }
    const func unchanged(pos value: u32) -> u32 { return value; }
    const func both(pos left: u32, pos right: u32) -> u32 { return left ^ right; }
    const func observed(pos value: &u32) -> u32 { return value.*; }
    const func left(pos pair: &Pair) -> u32 { return pair.left; }
"#;

/// Checks declarations and compares their errors, in source order.
fn assert_errors(declarations: &str, expected: &[(DiagnosticKind, &str)]) {
    let source = format!("{DECLARATIONS}{declarations}");

    let expected = expected
        .iter()
        .map(|(kind, text)| (*kind, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&source), expected, "{declarations}");
}

/// Checks declarations and compares what the compiler can't evaluate in them.
fn assert_not_constant(declarations: &str, expected: &[&str]) {
    let expected = expected
        .iter()
        .map(|text| (DiagnosticKind::CheckingInvalidConstantExpression, *text))
        .collect::<Vec<_>>();

    assert_errors(declarations, &expected);
}

/// Checks declarations and compares the conditions that may have no value.
fn assert_not_defined(declarations: &str, expected: &[&str]) {
    let expected = expected
        .iter()
        .map(|text| (DiagnosticKind::CheckingExecutionGuaranteeNotProven, *text))
        .collect::<Vec<_>>();

    assert_errors(declarations, &expected);
}

#[test]
fn const_functions_do_only_what_the_compiler_can_evaluate() {
    assert_not_constant(
        r#"
            const func calls(pos value: u32) -> u32 { return plain(value); }
            const func reads() -> u32 { return COUNT; }
            const func lends() -> &Pair { return &PAIR; }

            const func catches(pos value: u32) -> u32
            {
                _ = catch { if value == 1 { panic("no"); } yield 1; };

                return 2;
            }

            const func creates(pos value: u32) -> u32
            {
                let copy = lambda (pos input: u32) -> u32 { return input; };

                return copy(value);
            }

            const func evaluated(pos value: u32) -> u32
            {
                let copy = (const lambda(pos input: u32) -> u32 { return input; });

                return copy(unchanged(value));
            }

            const func never(pos value: u32) -> u32
            {
                if value > 2 && value < 2 { return plain(value); }

                return value;
            }
        "#,
        &[
            "plain(value)",
            "return COUNT",
            "&PAIR",
            "panic(\"no\")",
            "lambda (pos input: u32) -> u32 { return input; }",
        ],
    );
}

#[test]
fn defaults_of_const_functions_are_constant() {
    assert_not_constant(
        r#"
            const func shifted(pos value: u32, by: u32 = plain(1)) -> u32 { return value ^ by; }
            const func counted(pos value: u32, by: u32 = COUNT) -> u32 { return value ^ by; }
            const func evaluated(pos value: u32, by: u32 = unchanged(1)) -> u32 { return value ^ by; }
            func runtime(pos value: u32, by: u32 = plain(1)) -> u32 { return value + by; }

            const SHIFTED: u32 = evaluated(1);
        "#,
        &["plain(1)", "COUNT"],
    );
}

#[test]
fn a_default_that_is_not_constant_says_how_to_fix_it() {
    let source =
        format!("{DECLARATIONS}const func shifted(pos value: u32, by: u32 = plain(1)) -> u32 {{ return value ^ by; }}");

    let application = crate::test_support::compilation(&source);
    let diagnostic = bray_testing::single_diagnostic(application.check_diagnostics());
    let rendered = bray_messages::DiagnosticRenderer::english().render(diagnostic);

    assert_eq!(
        rendered.notes().iter().map(|note| note.message()).collect::<Vec<_>>(),
        [
            "A default of a `const` function's parameter must be a constant expression. Use only literals, other \
             constants, values built from them, built-in operators and calls of `const` functions and constructors, or \
             remove the default and pass the value at each call."
        ]
    );
}

#[test]
fn conditions_call_only_const_functions() {
    assert_not_constant(
        r#"
            trait Shown { func show(value: u32) requires(plain(value) == 1); }

            predicate named(value: u32) = plain(value) == 2;

            func required(pos value: u32) requires(plain(value) == 3) {}
            func ensured(pos value: u32) ensures(plain(value) == 4 || true) {}
            func guarded(pos value: u32) when(plain(value) == 5) { executes(total) } {}
            func typed(pos op: func(pos value: u32) requires(plain(value) == 6)) {}
            func generic<const N: u32>() with(plain(N) == 7) {}
            func evaluated(pos value: u32) requires(unchanged(value) == 8) {}

            func local()
            {
                let check = lambda (pos value: u32) requires(plain(value) == 9) {};
            }
        "#,
        &[
            "plain(value)",
            "plain(value)",
            "plain(value)",
            "plain(value)",
            "plain(value)",
            "plain(value)",
            "plain(N)",
            "plain(value)",
        ],
    );
}

#[test]
fn conditions_read_no_statics() {
    assert_not_constant(
        r#"
            predicate counted(value: u32) = COUNT == value;

            func required(pos value: u32) requires(left(&PAIR) == value) {}
        "#,
        &["COUNT == value", "&PAIR"],
    );
}

#[test]
fn conditions_need_defined_operations() {
    assert_not_defined(
        r#"
            func indexed(pos values: &[u32], pos index: usize) requires(values[index] > 0) {}
            func bounded(pos values: &[u32], pos index: usize) requires(index < values.length() && values[index] > 0) {}
            func divided(pos value: u32, pos by: u32) requires(value / by == 1) {}
            func nonzero(pos value: u32, pos by: u32) requires(by != 0) requires(value / by == 1) {}
            func powered(pos value: i32, pos by: i32) requires(value ** by == 8) {}
            func positive(pos value: i32, pos by: i32) requires(by >= 0) requires(value ** by == 8) {}
        "#,
        &[
            "requires(values[index] > 0)",
            "requires(value / by == 1)",
            "requires(value ** by == 8)",
        ],
    );
}

#[test]
fn exact_numbers_must_fit_where_a_condition_hands_them_on() {
    assert_not_defined(
        r#"
            func large(pos value: u32) requires(unchanged(value + 1) == 1) {}
            func small(pos value: u32) requires(unchanged(value - 1) == 1) {}
            func chosen(pos value: u32) requires(value < 10) requires(unchanged(value + 1) == 1) {}
            func held(pos value: u32) requires(both(value * 1000, unchanged(value)) > 0) {}
            func compared(pos value: u32) requires(value + 1 > 0) {}
            func before(pos value: u32) requires(value * 1000 + unchanged(value) > 0) {}
            func shown(pos value: u32) requires(observed(&(value + 1)) + unchanged(value) > 0) {}
            func called(pos value: u32) { compared(value); }
        "#,
        &[
            "requires(unchanged(value + 1) == 1)",
            "requires(unchanged(value - 1) == 1)",
            "requires(both(value * 1000, unchanged(value)) > 0)",
            "requires(observed(&(value + 1)) + unchanged(value) > 0)",
        ],
    );
}

#[test]
fn predicates_have_blocks_only_in_generators() {
    let forbidden = DiagnosticKind::CheckingPredicateBlockNotAllowed;

    assert_errors(
        r#"
            predicate block(value: u32) = { yield value == 1; };
            predicate chosen(ready: bool) = match ready { case true { yield true; } case false { yield false; } };
            predicate folded(count: u32) = all({ each value in 0..count { yield value < count; } });
        "#,
        &[
            (forbidden, "{ yield value == 1; }"),
            (
                forbidden,
                "match ready { case true { yield true; } case false { yield false; } }",
            ),
        ],
    );
}

#[test]
fn static_initializers_read_no_other_static() {
    assert_not_constant(
        r#"
            static CALLED: u32 = plain(1);
            static READ: u32 = COUNT;
            static PART: u32 = PAIR.left;
            static BORROWED_PART: &u32 = &PAIR.left;
            static BEHIND: u32 = { let held = &PAIR; yield held.left; };
            static WHOLE: &Pair = &PAIR;
            static TABLE: [&u32; 1] = [&COUNT];
            static PANICS: u32 = panic("no");
            static EVALUATED: u32 = unchanged(1 + 2);
        "#,
        &[
            "plain(1)",
            "COUNT",
            "PAIR.left",
            "&PAIR.left",
            "yield held.left",
            "panic(\"no\")",
        ],
    );
}

#[test]
fn statics_may_assert_and_own_values_with_a_finalizer() {
    let declarations = r#"
            struct Resource {}
            impl Resource { finalize() { plain(COUNT); } }

            const func positive(pos value: u32) -> u32 requires(assert(value > 0)) { return value; }
        "#;

    for (initializer, error) in [
        ("static KEPT: Resource = Resource {};", None),
        (
            "static SUM<const N: u32>: u32 = { let number = positive(N); yield number + 1; };",
            None,
        ),
        ("static LOST: u32 = { let lost = Resource {}; yield 0; };", Some("yield 0")),
        (
            "static FAILS<const N: u32>: u32 = { if N > 1 { panic(\"no\"); } yield 0; };",
            Some("panic(\"no\")"),
        ),
    ] {
        let expected = error.map(|text| (DiagnosticKind::CheckingInvalidConstantExpression, text));

        assert_errors(&format!("{declarations}{initializer}"), expected.as_slice());
    }
}

#[test]
fn implementations_may_be_const_where_their_trait_is_not() {
    assert_not_constant(
        r#"
            trait Scored { func score() -> u32; }
            struct Fixed { value: u32; }
            struct Plain { value: u32; }

            impl Fixed(Scored) { const func score() -> u32 { return self.value; } }
            impl Plain(Scored) { func score() -> u32 { return self.value; } }

            impl Fixed(Equatable<Fixed>)
            {
                const func equals(pos rhs: &Fixed) -> bool { return self.value == rhs.value; }
            }

            impl Plain(Equatable<Plain>)
            {
                func equals(pos rhs: &Plain) -> bool { return self.value == rhs.value; }
            }

            predicate fixed_scores(item: Fixed) = item.score() > 1;
            predicate plain_scores(item: Plain) = item.score() > 1;

            const func same_fixed(pos left: Fixed, pos right: Fixed) -> bool { return left == right; }
            const func same_plain(pos left: Plain, pos right: Plain) -> bool { return left == right; }
        "#,
        &["item.score()", "left == right"],
    );
}

#[test]
fn constraints_compare_the_results_of_calls() {
    assert_errors(
        r#"
            const func paired(pos value: u32) -> Pair { return { left = value, right = value }; }

            func called<const N: u32>() with(unchanged(N) == 7) {}
            func part<const N: u32>() with(paired(N).left == 7) {}
            func holds() { called<7>(); part<7>(); }
            func fails() { called<8>(); }
            func typed<I>(pos source: I) with(I: Iterable, I(Iterable).Element == &u32, disposable<I>()) {}
        "#,
        &[(DiagnosticKind::CheckingNoApplicableCandidate, "called<8>()")],
    );
}

#[test]
fn a_local_holds_a_plain_value_as_its_nullable_type() {
    let compilation = crate::test_support::compilation(
        r#"
            module app;

            const PRESENT: bool = present(7);

            const func present(pos value: u32) -> bool
            {
                let held: u32? = value;

                match held
                {
                    case ?inner
                    {
                        return inner == 7;
                    }

                    case none
                    {
                        return false;
                    }
                }
            }
        "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let value = crate::test_support::source_constant_value(&compilation, "PRESENT");

    assert!(
        matches!(value.kind(), bray_symbols::ConstantValueKind::Boolean(true)),
        "{value:?}"
    );
}
