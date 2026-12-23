use crate::call_requirements::unproven_calls;
use crate::support::fixtures::source_errors;
use crate::test_support::{compilation, diagnostic_kinds};
use bray_diagnostics::DiagnosticKind;

const DECLARATIONS: &str = r#"
    module app;

    trait Size { const SIZE: u32; const LIMIT: u32 = 7; }

    struct Low {}
    struct Wrapper<T> { value: T; }

    impl Low(Size) { const SIZE: u32 = 3; }

    impl Wrapper<T>(Size)
        with(T: Size)
    {
        const SIZE: u32 = T.SIZE + 1;
    }

    func small(pos value: u32) requires(value <= 10) {}
    func equal(pos left: u32, pos right: u32) requires(left == right) {}
    func need<T>(pos value: u32) requires(value <= T.SIZE) with(T: Size) {}
    func within_limit<T>(pos value: u32) requires(value <= T.LIMIT) with(T: Size) {}
    func at_most<const N: u32>(pos value: u32) requires(value <= N) {}
"#;

fn assert_unproven(body: &str, expected: &[&str]) {
    assert_eq!(unproven_calls(&format!("{DECLARATIONS}{body}"), &[]), expected, "{body}");
}

#[test]
fn a_constant_has_its_value_once_the_types_select_one() {
    assert_unproven(
        r#"
            func size_of_it<T>() -> u32 ensures(result == T.SIZE) with(T: Size) { return T.SIZE; }
            const func half<T>() -> u32 with(T: Size) { return T.SIZE / 2; }

            func selected()
            {
                need<Low>(3);
                within_limit<Low>(7);
                need<Wrapper<Low>>(4);
                need<Wrapper<Wrapper<Low>>>(5);
                small(size_of_it<Low>());
                small(half<Wrapper<Low>>());
                at_most<4>(4);
            }

            func too_large() { need<Low>(4); }
            func above_default() { within_limit<Low>(8); }
            func nested() { need<Wrapper<Wrapper<Low>>>(6); }
            func argument() { at_most<4>(5); }
        "#,
        &[
            "need<Low>(4)",
            "within_limit<Low>(8)",
            "need<Wrapper<Wrapper<Low>>>(6)",
            "at_most<4>(5)",
        ],
    );
}

#[test]
fn an_open_constant_is_what_its_implementation_says_about_other_constants() {
    assert_unproven(
        r#"
            func unchanged<T, U>(pos value: u32)
                requires(value <= T.SIZE)
                with(T: Size, U: Size)
            {
                need<T>(value);
                need<Wrapper<T>>(value);
                equal(T.SIZE, T.SIZE);
            }

            func other<T, U>(pos value: u32)
                requires(value <= T.SIZE)
                with(T: Size, U: Size)
            {
                need<Wrapper<U>>(value);
            }

            func replaceable<T>() with(T: Size) { small(T.LIMIT); }
            func parameter<const N: u32>(pos value: u32) requires(value < N) { at_most<N>(value); }
        "#,
        &["need<Wrapper<U>>(value)", "small(T.LIMIT)"],
    );
}

/// An order holds between a value and itself for an integer, and fails for a real number that is not a number.
#[test]
fn a_proof_knows_the_type_of_a_generic_constant() {
    let source = |scalar: &str| {
        format!(
            r#"
                module app;

                trait Size {{ const SIZE: {scalar}; }}

                func parameter<const N: {scalar}>() ensures(N <= N) {{}}

                func member<T>() -> {scalar}
                    ensures(result <= T.SIZE)
                    with(T: Size)
                {{
                    return T.SIZE;
                }}
            "#
        )
    };

    for (scalar, unproven) in [("u32", 0), ("r64", 2)] {
        assert_eq!(
            diagnostic_kinds(compilation(&source(scalar)).check_diagnostics()),
            vec![DiagnosticKind::CheckingPostconditionNotProven; unproven],
            "{scalar}"
        );
    }
}

#[test]
fn a_constant_that_needs_itself_for_another_type_ends_the_search() {
    let errors = source_errors(&format!(
        "{DECLARATIONS}{}",
        r#"
            struct Growing<T> { value: T; }

            impl Growing<T>(Size)
                with(T: Size)
            {
                const SIZE: u32 = Growing<Wrapper<T>>(Size).SIZE;
            }

            func growing<T>(pos value: u32)
                requires(value <= T.SIZE)
                with(T: Size)
            {
                need<Growing<T>>(value);
            }
        "#
    ));

    assert_eq!(
        errors,
        [
            (
                DiagnosticKind::CheckingCyclicConstantDefinition,
                "Growing<Wrapper<T>>(Size).SIZE".to_owned()
            ),
            (
                DiagnosticKind::CheckingRequirementNotProven,
                "need<Growing<T>>(value)".to_owned()
            ),
        ]
    );
}
