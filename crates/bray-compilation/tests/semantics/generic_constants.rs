use bray_diagnostics::{DiagnosticKind, DiagnosticRelatedLocationKind};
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
