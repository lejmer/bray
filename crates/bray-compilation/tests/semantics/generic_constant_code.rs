//! Constant expressions with code that depends on a generic argument, so their values wait for the arguments.

use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

/// Adds the numbers below `N`, which gives 6 for 4.
const SUM: &str = "{ let mut total: usize = 0; for index in total..N { total += index; } yield total; }";

fn errors(declarations: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&format!("module app; {}", declarations.replace("SUM", SUM)))
}

#[test]
fn code_in_a_constant_runs_with_the_generic_arguments_around_it() {
    for body in [
        "const TOTAL: usize = SUM; return TOTAL;",
        "const TOTAL: usize =
         {
             const INNER: usize = { let mut total: usize = 0; for index in total..N { total += 1; } yield total; };
             let mut total: usize = 0;
             for index in total..INNER { total += index; }
             yield total;
         };
         return TOTAL;",
        "const ADD: const func(pos value: usize) -> usize =
         {
             let mut total: usize = 0;
             for index in total..N { total += 1; }
             yield const lambda(pos value: usize) -> usize { return value + N; };
         };
         return ADD(2);",
        "const COUNT: usize = SUM;
         let values: [usize; COUNT] = [1; COUNT];
         let mut sum: usize = 0;
         for value in values { sum += 1; }
         return sum;",
    ] {
        let found = errors(&format!(
            "const func build<const N: usize>() -> usize {{ {body} }}
            func main() -> i32
            {{
                let bytes: [u8; build<4>()] = [0; 6];
                return 0;
            }}"
        ));

        assert_eq!(found, [], "{body}");
    }
}

#[test]
fn code_in_a_constant_of_a_trait_runs_with_the_implementation() {
    let found = errors(
        "trait Size
        {
            const SIZE: usize;

            static const func doubled() -> usize
            {
                const TOTAL: usize = { let mut total: usize = 0; for index in total..SIZE { total += 2; } yield total; };

                return TOTAL;
            }
        }
        struct Low {}
        impl LowSize = Low(Size) { const SIZE: usize = 3; }
        func main() -> i32 { let bytes: [u8; Low.doubled()] = [0; 6]; return 0; }",
    );

    assert_eq!(found, []);
}

#[test]
fn code_in_a_type_runs_with_the_generic_arguments_of_the_declaration() {
    const DECLARATIONS: &str = "
        struct Buffer<const N: usize> { items: [u8; SUM]; }
        func fill<const N: usize>(pos items: &[u8; SUM]) {}";

    assert_eq!(
        errors(&format!(
            "{DECLARATIONS}
            func main() -> i32
            {{
                let buffer: Buffer<4> = {{ items = [0; 6] }};
                fill<4>(&buffer.items);
                return 0;
            }}"
        )),
        []
    );

    assert_eq!(
        errors(&format!(
            "{DECLARATIONS} func main() -> i32 {{ let buffer: Buffer<4> = {{ items = [0; 7] }}; return 0; }}"
        )),
        [(DiagnosticKind::CheckingIncompatibleExpressionType, "[0; 7]".to_owned())]
    );
}

#[test]
fn a_length_that_waits_for_generic_arguments_differs_from_a_number() {
    for length in ["SUM", "Holder<N>.TOTAL", "T.SIZE"] {
        let found = errors(&format!(
            "trait Size {{ const SIZE: usize; }}
            struct Holder<const N: usize> {{ const TOTAL: usize = N * N; }}
            func build<T, const N: usize>() with(T: Size) {{ let values: [usize; {length}] = [1; 6]; }}"
        ));

        assert_eq!(
            found,
            [(DiagnosticKind::CheckingIncompatibleExpressionType, "[1; 6]".to_owned())],
            "{length}"
        );
    }
}

#[test]
fn code_that_waits_for_generic_arguments_is_checked_where_it_is_written() {
    const BEFORE: &str = "
        func effect() -> usize { return 1; }
        const func high(pos value: usize) -> usize requires(value > 5) { return value; }";

    for (code, kind) in [
        (
            "{ let mut total: usize = N; total += missing; yield total; }",
            DiagnosticKind::BindingUnresolvedName,
        ),
        (
            "{ let mut total: usize = N; while total > 0 { total = N; } yield total; }",
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        ),
        (
            "{ let mut total: usize = N; total += effect(); yield total; }",
            DiagnosticKind::CheckingInvalidConstantExpression,
        ),
        (
            "{ let mut total: usize = N; total = high(total); yield total; }",
            DiagnosticKind::CheckingRequirementNotProven,
        ),
    ] {
        for declaration in [
            format!("func build<const N: usize>() -> usize {{ const TOTAL: usize = {code}; return TOTAL; }}"),
            format!("struct Holder<const N: usize> {{ const TOTAL: usize = {code}; }}"),
            format!("struct Buffer<const N: usize> {{ items: [u8; {code}]; }}"),
        ] {
            let found = errors(&format!("{BEFORE} {declaration}"));

            assert_eq!(
                found.iter().map(|(found, _)| *found).collect::<Vec<_>>(),
                [kind],
                "{declaration}: {found:?}"
            );
        }
    }
}

#[test]
fn code_that_fails_for_some_generic_arguments_gives_one_error() {
    let found = errors(
        "const func build<const N: usize>() -> usize
        {
            const TOTAL: usize = { let mut total: usize = 5; total += N; yield total / (N - 4); };

            return TOTAL;
        }
        func main() -> i32
        {
            let good: [u8; build<5>()] = [0; 10];
            let bad: [u8; build<4>()] = [0; 6];
            return 0;
        }",
    );

    assert_eq!(
        found.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
        [DiagnosticKind::CheckingConstantDivisionByZero]
    );
}
