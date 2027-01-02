use bray_diagnostics::DiagnosticKind;
use bray_messages::DiagnosticRenderer;
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const HELPERS: &str = r#"
    module app;

    const LIMIT: u32 = 10;

    const func is_below(pos value: u32, limit: u32 = LIMIT) -> bool
        executes(pure, total)
    {
        return value < limit;
    }

    const func is_after(pos value: u32, start: u32 = value, end: u32 = start) -> bool
        executes(pure, total)
    {
        return value >= end;
    }

    func need_below(pos value: u32)
        requires(is_below(value))
    {
    }
"#;

/// Checks declarations and compares what they report.
fn assert_errors(source: &str, expected: &[(DiagnosticKind, &str)]) {
    let errors = source_errors(&format!("{HELPERS}{source}"));

    let errors = errors.iter().map(|(kind, text)| (*kind, text.as_str())).collect::<Vec<_>>();

    assert_eq!(errors, expected, "{source}");
}

#[test]
fn a_call_in_a_clause_can_omit_an_argument() {
    for source in [
        // The body's own call omits the argument too, passes the same value or compares the values itself.
        r#"
            func check(pos value: u32)
            {
                if is_below(value)
                {
                    need_below(value);
                }
            }
        "#,
        r#"
            func check_with(pos value: u32)
            {
                if is_below(value, limit = 10)
                {
                    need_below(value);
                }
            }
        "#,
        r#"
            func compare(pos value: u32)
            {
                if value < 10
                {
                    need_below(value);
                }
            }
        "#,
        "func known() { need_below(9); }",
        // A clause knows what the default is.
        r#"
            func bounded(pos value: u32)
                requires(is_below(value))
                ensures(value < 10)
            {
            }
        "#,
        // A default can read the arguments before it, which can be omitted too.
        r#"
            func reflexive(pos value: u32)
                ensures(is_after(value))
            {
            }
        "#,
        // A clause of the function that has the default can use it.
        r#"
            const func below(pos value: u32, limit: u32 = LIMIT) -> bool
                requires(limit > 0)
                ensures(result == is_below(value, limit = limit))
                executes(pure, total)
            {
                return value < limit;
            }

            func rely(pos value: u32)
                requires(below(value))
                ensures(is_below(value))
            {
            }
        "#,
    ] {
        assert_errors(source, &[]);
    }
}

#[test]
fn an_omitted_argument_is_not_any_other_value() {
    assert_errors(
        r#"
            func check(pos value: u32)
            {
                if is_below(value, limit = 20)
                {
                    need_below(value);
                }
            }
        "#,
        &[(DiagnosticKind::CheckingRequirementNotProven, "need_below(value)")],
    );

    assert_errors(
        r#"
            func bounded(pos value: u32)
                requires(is_below(value))
                ensures(value < 9)
            {
            }
        "#,
        &[(DiagnosticKind::CheckingPostconditionNotProven, "value < 9")],
    );
}

#[test]
fn an_unproven_requirement_shows_the_call_as_it_was_written() {
    let source = format!(
        r#"{HELPERS}
            const func between(pos value: u32, low: u32 = 1, high: u32 = 9) -> bool
                requires(high > value)
                executes(pure, total)
            {{
                return value > low && value < high;
            }}

            func need_between(pos value: u32) requires(value < 5 && between(value, high = 5)) {{}}

            func check(pos value: u32)
            {{
                need_below(value);

                if value < 5
                {{
                    need_between(value);
                }}

                let _ = between(value);
            }}
        "#
    );

    let messages = compilation(&source)
        .check_diagnostics()
        .iter()
        .map(|diagnostic| DiagnosticRenderer::english().render(diagnostic).message().to_owned())
        .collect::<Vec<_>>();

    assert_eq!(
        messages,
        [
            "cannot establish call requirement `app.is_below(value)`",
            "cannot establish call requirement `(value < 5 && app.between(value, ..., 5))`",
            "cannot establish call requirement `(high > value)`",
        ]
    );
}

#[test]
fn a_default_can_not_lead_a_clause_back_to_itself() {
    // The clause omits the argument itself, or calls a function that does.
    for clause in [
        "value > 0 || limited(value)",
        "value > 0 || indirect(value)",
    ] {
        let source = format!(
            r#"
                const func limited(pos value: u32, limit: u32 = next(value)) -> bool
                    executes(pure, total)
                {{
                    return value <= limit;
                }}

                const func indirect(pos value: u32) -> bool
                    executes(pure, total)
                {{
                    return limited(value);
                }}

                const func next(pos value: u32) -> u32
                    requires({clause})
                    executes(pure, total)
                {{
                    return value;
                }}
            "#
        );

        assert_errors(
            &source,
            &[(DiagnosticKind::CheckingRecursiveCondition, &format!("requires({clause})"))],
        );
    }
}

#[test]
fn a_field_default_can_not_lead_a_clause_back_to_itself() {
    assert_errors(
        r#"
            struct Limit { value: u32 = next(0); }

            const func limit() -> u32
                executes(pure, total)
            {
                let limit: Limit = {};

                return limit.value;
            }

            const func next(pos value: u32) -> u32
                requires(value <= limit())
                executes(pure, total)
            {
                return value;
            }
        "#,
        &[(DiagnosticKind::CheckingRecursiveCondition, "requires(value <= limit())")],
    );
}

#[test]
fn an_argument_that_needs_its_name_is_reported_with_the_name() {
    let declarations = "module app;
        struct Point { x: i32; }
        impl Point { construct made(x: i32) -> Self { return { x = x }; } func moved(by: i32) -> i32 { return by; } }
        union Token {
            Number(value: i64); Pair(pos first: i64, second: i64); Twin(x: i64, y: i64);
            Filled(x: i64, y: i64 = 1, z: i64);
        }
        func take(value: i32) {}
        func both(pos first: i32, second: i32) {}
        func pair(x: i32, y: i32) {}
        func filled(x: i32, y: i32 = 1, z: i32) {}
        trait Sized { func sized(by: i32) -> i32; }
        impl PointSized = Point(Sized) { func sized(by: i32) -> i32 { return by; } }
        func generic<T>(value: T) with(disposable<T>()) {}";

    for (body, argument, message, help) in [
        (
            "let token = Token.Number(5);",
            "5",
            "the argument for 'value' needs its name",
            "write `value = 5`",
        ),
        (
            "let token: Token = Number(5);",
            "5",
            "the argument for 'value' needs its name",
            "write `value = 5`",
        ),
        (
            "let token: Token = .Number(5 + 1);",
            "5 + 1",
            "the argument for 'value' needs its name",
            "write `value = 5 + 1`",
        ),
        (
            "let token = Token.Pair(1, 2);",
            "2",
            "the argument for 'second' needs its name",
            "write `second = 2`",
        ),
        (
            "let made = Point.made(5);",
            "5",
            "the argument for 'x' needs its name",
            "write `x = 5`",
        ),
        (
            "let moved = point.moved(5);",
            "5",
            "the argument for 'by' needs its name",
            "write `by = 5`",
        ),
        ("take(5);", "5", "the argument for 'value' needs its name", "write `value = 5`"),
        (
            "take(true);",
            "true",
            "the argument for 'value' needs its name",
            "write `value = true`",
        ),
        (
            "both(1, 2);",
            "2",
            "the argument for 'second' needs its name",
            "write `second = 2`",
        ),
        (
            "let size = point.sized(5);",
            "5",
            "the argument for 'by' needs its name",
            "write `by = 5`",
        ),
        (
            "let size = point(Sized).sized(5);",
            "5",
            "the argument for 'by' needs its name",
            "write `by = 5`",
        ),
        (
            "let act: func(value: i32) = take; act(5);",
            "5",
            "the argument for 'value' needs its name",
            "write `value = 5`",
        ),
        ("pair(1, y = 2);", "1", "the argument for 'x' needs its name", "write `x = 1`"),
        ("filled(1, x = 2);", "1", "the argument for 'z' needs its name", "write `z = 1`"),
        ("pair(1, x = 2);", "1", "the argument for 'y' needs its name", "write `y = 1`"),
        (
            "let token = Token.Twin(1, x = 2);",
            "1",
            "the argument for 'y' needs its name",
            "write `y = 1`",
        ),
        (
            "let token = Token.Filled(1, x = 2);",
            "1",
            "the argument for 'z' needs its name",
            "write `z = 1`",
        ),
        (
            "generic(5);",
            "5",
            "the argument for 'value' needs its name",
            "write `value = 5`",
        ),
    ] {
        let source = format!("{declarations} func caller(pos point: &Point) {{ {body} }}");
        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingUnnamedArgument);

        assert_eq!(
            source_errors(&source),
            [(DiagnosticKind::CheckingUnnamedArgument, argument.to_owned())],
            "{body}"
        );

        let error = diagnostics.iter().next().expect("the call has an error");
        let rendered = DiagnosticRenderer::english().render(error);

        assert_eq!(rendered.message(), message, "{body}");

        assert_eq!(
            rendered.notes().iter().map(|note| note.message()).collect::<Vec<_>>(),
            [help],
            "{body}"
        );
    }

    // An argument that no parameter is left for has no name to add.
    for body in [
        "take(value = 1, 2);",
        "both(1, second = 2, 3);",
        "both(1, 2, 3, 4);",
    ] {
        assert_eq!(
            source_errors(&format!("{declarations} func caller() {{ {body} }}")).len(),
            1,
            "{body}"
        );
    }
}

#[test]
fn a_missing_or_unknown_argument_is_reported_with_the_names() {
    let declarations = "module app;
        struct Point { x: i32; y: bool = true; z: string; }
        impl Point { func moved(by: i32) -> i32 { return by; } }
        union Token { Pair(pos first: i64, second: i64); }
        func both(pos first: i32, second: u8) {}
        func nothing() {}
        func generic<T>(pos value: T, other: T) with(disposable<T>()) {}";

    for (body, part, message, notes) in [
        (
            "let value = Point { x = 1 };",
            "{ x = 1 }",
            "no value is given for 'z'",
            &["'z' has the type string"][..],
        ),
        (
            "let value: Point = {};",
            "{}",
            "no value is given for 'x' and 'z'",
            &["'x' has the type i32", "'z' has the type string"],
        ),
        (
            "both(1);",
            "both(1)",
            "no value is given for 'second'",
            &["'second' has the type u8"],
        ),
        (
            "point.moved();",
            "point.moved()",
            "no value is given for 'by'",
            &["'by' has the type i32"],
        ),
        (
            "let value: Token = Pair(first = 1);",
            "Pair(first = 1)",
            "no value is given for 'second'",
            &["'second' has the type i64"],
        ),
        (
            "let value = Point { x = 1, w = 2, z = \"\" };",
            "2",
            "there is no parameter or field with the name 'w' here",
            &["possible names: 'x', 'y' and 'z'"],
        ),
        (
            "both(1, other = 3);",
            "3",
            "there is no parameter or field with the name 'other' here",
            &["possible names: 'first' and 'second'"],
        ),
        (
            "generic(1, another = 3);",
            "3",
            "there is no parameter or field with the name 'another' here",
            &["possible names: 'value' and 'other'"],
        ),
        (
            "nothing(other = 3);",
            "3",
            "there is no parameter or field with the name 'other' here",
            &[],
        ),
    ] {
        let source = format!("{declarations} func caller(pos point: &Point) {{ {body} }}");
        let compilation = compilation(&source);

        let error = compilation.check_diagnostics().errors().next().expect("the body has an error");

        let rendered = DiagnosticRenderer::english().render(error);

        assert_eq!(source_errors(&source), [(error.kind(), part.to_owned())], "{body}");
        assert_eq!(rendered.message(), message, "{body}");

        assert_eq!(
            rendered.notes().iter().map(|note| note.message()).collect::<Vec<_>>(),
            notes,
            "{body}"
        );

        if message.starts_with("no value") {
            assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingMissingInput);
        } else {
            assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingUnknownInput);
        }
    }
}
