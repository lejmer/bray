use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

const DECLARATIONS: &str = r#"
    module app;

    const ZERO: usize = 0;

    func runtime() -> usize { return 3; }

    const func large(pos value: usize) -> usize
        requires(value > 10)
        executes(pure, total)
    {
        return value;
    }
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

#[test]
fn a_constant_in_a_function_has_its_value_at_each_use() {
    assert_errors(
        r#"
            func returned() -> u32
                ensures(result == 7)
            {
                const VALUE: u32 = 7;

                return VALUE;
            }

            func branches(pos condition: bool) -> u32
                ensures(result >= 7, result <= 8)
            {
                const VALUE: u32 = 7;
                const NEXT: u32 = VALUE + 1;

                if condition { return NEXT; }

                return VALUE;
            }

            func nullable() -> u32?
            {
                const MAYBE: u32? = 5;

                return MAYBE;
            }

            func matched(pos value: u32) -> u32
            {
                const FIRST: u32 = 4;
                const SECOND: u32 = FIRST + 1;

                match value
                {
                    case FIRST { return 1; }
                    case SECOND { return 2; }
                    case _ { return 3; }
                }
            }
        "#,
        &[],
    );
}

#[test]
fn a_constant_in_a_function_can_be_an_array_length() {
    assert_errors(
        r#"
            func plain() -> usize
            {
                const LENGTH: usize = 2;
                let values: [u8; LENGTH] = [1, 2];

                return values.length();
            }

            func generic<const N: usize>() -> usize
            {
                const LENGTH: usize = N + 1;
                let values: [u8; LENGTH] = [0; LENGTH];

                return values.length();
            }

            func use_generic() -> usize { return generic<3>(); }
        "#,
        &[],
    );
}

#[test]
fn a_lambda_can_name_the_constants_around_it() {
    assert_errors(
        r#"
            func outer() -> usize
            {
                const SIZE: usize = 2;

                let picked = lambda () -> usize
                {
                    const DOUBLE: usize = SIZE * 2;

                    return SIZE + DOUBLE;
                };

                return picked();
            }

            func hidden() -> usize
            {
                const SIZE: usize = 2;
                let picked = lambda (pos SIZE: usize) -> usize { return SIZE; };

                return picked(3);
            }
        "#,
        &[],
    );
}

#[test]
fn a_constant_in_a_function_needs_a_constant_value() {
    assert_errors(
        r#"
            func call() -> usize
            {
                const WRONG: usize = runtime();

                return WRONG;
            }

            func generic<T>() -> usize
            {
                const WRONG: usize = 1 / 0;

                return WRONG;
            }

            func overflow() -> u8
            {
                const FULL: u8 = 255;
                const WRONG: u8 = FULL + 1;

                return WRONG;
            }

            func requirement() -> usize
            {
                const WRONG: usize = large(3);

                return WRONG;
            }

            const func cycle() -> usize
            {
                const WRONG: usize = cycle();

                return WRONG;
            }
        "#,
        &[
            (DiagnosticKind::CheckingInvalidConstantExpression, "runtime()"),
            (DiagnosticKind::CheckingConstantDivisionByZero, "1 / 0"),
            (DiagnosticKind::CheckingConstantValueNotRepresentable, "FULL + 1"),
            (DiagnosticKind::CheckingConstantCallRequirementNotProven, "large(3)"),
            (DiagnosticKind::CheckingCyclicConstantDefinition, "cycle()"),
        ],
    );
}

#[test]
fn an_array_length_needs_a_constant_value_wherever_it_is_written() {
    assert_errors(
        r#"
            struct Field { values: [u8; 1 / ZERO]; }

            union Payload { Values(items: [u8; large(4)]); }

            const TABLE: [u8; 2 / ZERO] = [0; 1];

            func signature(pos values: [u8; 3 / ZERO]) -> [u8; 4 / ZERO]
            {
                panic("never called");
            }

            func local()
            {
                let values: [u8; large(5)] = [0; 1];
            }

            struct Sized<const N: usize> { value: u32; }

            impl Sized<6 / ZERO>
            {
                func read() -> u32 { return self.value; }
            }

            func constrained<T>(pos value: &T) with(T == Sized<7 / ZERO>) {}
        "#,
        &[
            (DiagnosticKind::CheckingConstantDivisionByZero, "1 / ZERO"),
            (DiagnosticKind::CheckingConstantCallRequirementNotProven, "large(4)"),
            (DiagnosticKind::CheckingConstantDivisionByZero, "2 / ZERO"),
            (DiagnosticKind::CheckingConstantDivisionByZero, "3 / ZERO"),
            (DiagnosticKind::CheckingConstantDivisionByZero, "4 / ZERO"),
            (DiagnosticKind::CheckingConstantCallRequirementNotProven, "large(5)"),
            (DiagnosticKind::CheckingConstantDivisionByZero, "6 / ZERO"),
            (DiagnosticKind::CheckingConstantDivisionByZero, "7 / ZERO"),
        ],
    );
}

#[test]
fn an_array_length_that_needs_its_own_type_is_a_cycle() {
    assert_errors(
        r#"
            const func recurse() -> usize
            {
                let values: [u8; recurse()] = [0; 1];

                return 1;
            }
        "#,
        &[(DiagnosticKind::CheckingCyclicConstantDefinition, "recurse()")],
    );
}

#[test]
fn a_type_equality_can_name_a_type_with_generic_arguments() {
    assert_errors(
        r#"
            struct Sized<const N: usize> { value: u32; }

            func constrained<T>(pos value: &T) -> u32
                with(T == Sized<7>)
            {
                return value.value;
            }
        "#,
        &[],
    );
}

#[test]
fn a_wrong_constant_gets_one_error() {
    assert_errors(
        r#"
            const WRONG: u32 = "text";
            const USES: u32 = WRONG + 1;
            const MISSING: u32 = nothing;
            const DIVIDED: usize = 1 / ZERO;
            const AGAIN: usize = DIVIDED + 1;

            struct Bounded<const N: usize>
                with(N > DIVIDED)
            {
                value: u32;
            }

            func bounded(pos value: &Bounded<4>) {}

            func local() -> usize
            {
                const INNER: usize = "inner";
                const NEXT: usize = INNER + 1;
                let values: [u8; INNER] = [0; INNER];

                return NEXT + AGAIN;
            }
        "#,
        &[
            (DiagnosticKind::CheckingIncompatibleExpressionType, "\"text\""),
            (DiagnosticKind::BindingUnresolvedName, "nothing"),
            (DiagnosticKind::CheckingConstantDivisionByZero, "1 / ZERO"),
            (DiagnosticKind::CheckingIncompatibleExpressionType, "\"inner\""),
        ],
    );
}

#[test]
fn an_array_with_a_wrong_count_gets_one_error() {
    assert_errors(
        r#"
            func local()
            {
                const WRONG: usize = "text";

                let named = [0; WRONG];
                let divided = [0; 1 / ZERO];
                let missing = [0; nothing];
                let mistyped = [0; "three"];
                let expected: [u8; 3] = [0; 2 / ZERO];
                let nested = [[0; 3 / ZERO]; 2];
            }
        "#,
        &[
            (DiagnosticKind::CheckingIncompatibleExpressionType, "\"text\""),
            (DiagnosticKind::CheckingConstantDivisionByZero, "1 / ZERO"),
            (DiagnosticKind::BindingUnresolvedName, "nothing"),
            (DiagnosticKind::CheckingIncompatibleExpressionType, "\"three\""),
            (DiagnosticKind::CheckingConstantDivisionByZero, "2 / ZERO"),
            (DiagnosticKind::CheckingConstantDivisionByZero, "3 / ZERO"),
        ],
    );
}

#[test]
fn a_name_in_a_type_that_does_not_exist_is_reported_as_such() {
    assert_errors(
        r#"
            struct Sized<const N: usize> { value: u32; }

            struct Field { values: [u8; nothing]; }

            func signature(pos value: &Sized<absent + 1>) {}

            func local()
            {
                let values: [u8; missing] = [0; 1];
            }
        "#,
        &[
            (DiagnosticKind::BindingUnresolvedName, "nothing"),
            (DiagnosticKind::BindingUnresolvedName, "absent"),
            (DiagnosticKind::BindingUnresolvedName, "missing"),
        ],
    );
}

#[test]
fn a_constant_cannot_read_a_value_that_exists_only_at_run_time() {
    for (body, name) in [
        ("const A: usize = count;", "count"),
        ("const A: usize = count + 1;", "count"),
        ("const A: usize = count.length();", "count"),
        ("let local: usize = 1; const A: usize = local;", "local"),
        ("let (first, second) = (1, 2); const A: usize = second;", "second"),
        ("let values: [u8; count] = [0; 1];", "count"),
        ("let values: [u8; count + 1] = [0; 1];", "count"),
        ("for index in 0..3 { const A: usize = index; }", "index"),
        ("if let ?inner = maybe { const A: usize = inner; }", "inner"),
        ("while let ?inner = maybe { const A: usize = inner; }", "inner"),
        ("match maybe { case ?inner { const A: usize = inner; } case none {} }", "inner"),
        (
            "let picked = lambda (pos given: usize) -> usize { const A: usize = given; return A; };",
            "given",
        ),
    ] {
        assert_errors(
            &format!("func outer(pos count: usize, pos maybe: usize?) {{ {body} }}"),
            &[(DiagnosticKind::BindingRuntimeValueInConstant, name)],
        );
    }

    let application =
        crate::test_support::compilation("module app; func outer(pos count: usize) { const A: usize = count; }");

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::BindingRuntimeValueInConstant,
    );
}

#[test]
fn a_constant_cannot_read_parameters_in_a_signature_or_self() {
    assert_errors(
        r#"
            func signature(pos count: usize, pos values: &[u8; count]) {}

            struct Counter { value: usize; }

            impl Counter
            {
                func read() -> usize
                {
                    const A: usize = self.value;

                    return A;
                }
            }
        "#,
        &[
            (DiagnosticKind::BindingRuntimeValueInConstant, "count"),
            (DiagnosticKind::BindingRuntimeValueInConstant, "self"),
        ],
    );
}

#[test]
fn a_name_is_unresolved_where_its_scope_has_ended() {
    for body in [
        "{ let inner: usize = 1; } const A: usize = inner;",
        "const A: usize = inner; let inner: usize = 1;",
        "if let ?inner = maybe {} else { const A: usize = inner; }",
        "for inner in 0..3 {} const A: usize = inner;",
        "match maybe { case ?inner {} case none { const A: usize = inner; } }",
        "let picked = lambda (pos inner: usize) -> usize { return inner; }; const A: usize = inner;",
    ] {
        assert_errors(
            &format!("func outer(pos maybe: usize?) {{ {body} }}"),
            &[(DiagnosticKind::BindingUnresolvedName, "inner")],
        );
    }
}
