use bray_diagnostics::DiagnosticKind;
use bray_messages::DiagnosticRenderer;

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
            "cannot establish call requirement `((value < 5) && app.between(value, ..., 5))`",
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
