use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

const DECLARATIONS: &str = r#"
    module app;

    func stop() -> never { panic("stop"); }

    func plain(pos value: bool) {}
"#;

fn assert_errors(declarations: &str, expected: &[(DiagnosticKind, &str)]) {
    let expected = expected
        .iter()
        .map(|(kind, text)| (*kind, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(
        source_errors(&format!("{DECLARATIONS}{declarations}")),
        expected,
        "{declarations}"
    );
}

#[test]
fn a_call_that_never_returns_fits_every_stated_type() {
    assert_errors(
        r#"
            struct Settings { limit: u32 = stop(); }

            func by_default(pos value: u32 = stop()) -> u32 { return value; }

            func local()
            {
                let value: u32 = stop();
            }

            func optional()
            {
                let value: u32? = stop();
            }

            func assigned()
            {
                let mut value: u32 = 1;

                value = stop();
            }

            func returned() -> u32 { return stop(); }
        "#,
        &[],
    );
}

#[test]
fn a_constant_or_static_cannot_come_from_a_call_that_never_returns() {
    assert_errors(
        r#"
            const LIMIT: u32 = stop();

            static CURRENT: u32 = stop();
        "#,
        &[
            (DiagnosticKind::CheckingInvalidConstantExpression, "stop()"),
            (DiagnosticKind::CheckingInvalidConstantExpression, "stop()"),
        ],
    );
}

#[test]
fn a_function_name_takes_the_type_that_its_context_expects() {
    assert_errors(
        r#"
            func fitting() -> func(pos value: bool)
            {
                let maybe: (func(pos value: bool))? = plain;
                let equal: func(pos value: bool) = plain;

                return plain;
            }

            func number() -> i32 { return plain; }

            func local()
            {
                let value: i32? = plain;
            }

            func unknown()
            {
                let value = plain;
            }
        "#,
        &[
            (DiagnosticKind::CheckingIncompatibleExpressionType, "plain"),
            (DiagnosticKind::CheckingIncompatibleExpressionType, "plain"),
            (DiagnosticKind::CheckingCannotInferExpressionType, "plain"),
        ],
    );
}

#[test]
fn a_value_becomes_present_in_only_one_nullable_type() {
    assert_errors(
        r#"
            struct Empty {}

            func one_level(pos inner: i32?)
            {
                let number: i32? = 3;
                let empty: Empty? = {};
                let mut outer: (i32?)? = inner;

                outer = inner;
                outer = none;
            }

            func initialized()
            {
                let value: (i32?)? = 3;
            }

            func assigned(mut pos value: (i32?)?)
            {
                value = 4;
            }

            func returned() -> (bool?)? { return true; }
        "#,
        &[
            (DiagnosticKind::CheckingIncompatibleExpressionType, "3"),
            (DiagnosticKind::CheckingIncompatibleExpressionType, "4"),
            (DiagnosticKind::CheckingIncompatibleExpressionType, "true"),
        ],
    );
}

#[test]
fn an_error_is_not_repeated_as_an_unknown_type() {
    assert_errors(
        r#"
            struct Cell { value: i32; }

            func one(pos value: u32) -> u32 { return value; }
            func two(pos value: bool) -> u32 { return 1; }
            overload pick = {one, two}

            func missing_method(pos cell: &Cell) -> i32 { return cell.missing(1); }

            func inside_a_sum(pos cell: &Cell)
            {
                let value = 1 + cell.missing(1);
            }

            func no_arm() -> u32 { return pick("text"); }

            func beside_it(pos cell: &Cell)
            {
                let known = cell.missing(1);
                let unknown = none;
            }

            func later_uses(pos cell: &Cell) -> i32
            {
                let copy = cell.missing(1);
                let value = copy.value;

                return copy.read(value) + 1;
            }
        "#,
        &[
            (DiagnosticKind::BindingUnresolvedName, "cell.missing"),
            (DiagnosticKind::BindingUnresolvedName, "cell.missing"),
            (DiagnosticKind::CheckingIncompatibleCandidate, "pick(\"text\")"),
            (DiagnosticKind::BindingUnresolvedName, "cell.missing"),
            (DiagnosticKind::CheckingCannotInferExpressionType, "none"),
            (DiagnosticKind::BindingUnresolvedName, "cell.missing"),
        ],
    );
}

#[test]
fn an_error_in_a_variable_is_not_repeated_where_the_variable_is_used() {
    assert_errors(
        r#"
            func show<T>(pos value: &T) {}

            func unmatched_pattern()
            {
                let (a, b) = 5;
                let negative = -a;
                let sum = a + b;
                let pair = (-a, 1);
                let nested = 1 + (2 * -b);

                a.run();
                show(&a);
                show(&-b);
            }

            func wrong_value()
            {
                let count: u32 = "text";
                let negative = -count;

                show(&count);
            }

            func missing_value()
            {
                let value = missing;
                let negative = -value;

                show(&negative);
            }

            func missing_elements()
            {
                let (values, count) = 5;

                for value in values
                {
                    show(&value);
                }
            }

            func another_error()
            {
                let (a, b) = 5;
                let unknown = (-a, none);
            }
        "#,
        &[
            (DiagnosticKind::CheckingIncompatiblePattern, "(a, b)"),
            (DiagnosticKind::CheckingIncompatibleExpressionType, "\"text\""),
            (DiagnosticKind::BindingUnresolvedName, "missing"),
            (DiagnosticKind::CheckingIncompatiblePattern, "(values, count)"),
            (DiagnosticKind::CheckingIncompatiblePattern, "(a, b)"),
            (DiagnosticKind::CheckingCannotInferExpressionType, "none"),
        ],
    );
}
