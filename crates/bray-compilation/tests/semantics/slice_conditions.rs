use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

const HELPERS: &str = r#"
    module app;

    const func first(pos values: &[u32]) -> u32
        requires(values.length() > 0)
        executes(pure, total)
    {
        return values[0];
    }

    func need_seven(pos values: &[u32])
        requires(values.length() > 0 && first(values) == 7)
    {
    }

    func need_two(pos values: &[u32])
        requires(values.length() == 2)
    {
    }
"#;

/// Checks a function and compares what it reports.
fn assert_errors(body: &str, expected: &[(DiagnosticKind, &str)]) {
    let errors = source_errors(&format!("{HELPERS}{body}"));

    let errors = errors.iter().map(|(kind, text)| (*kind, text.as_str())).collect::<Vec<_>>();

    assert_eq!(errors, expected, "{body}");
}

#[test]
fn a_clause_can_name_a_slice() {
    for body in [
        // The length of a slice is the distance of its bounds.
        r#"
            func closed(pos values: &[u32])
                requires(values.length() >= 3)
                ensures(values[1..3].length() == 2)
            {
            }
        "#,
        r#"
            func from(pos values: &[u32], pos start: usize)
                requires(start <= values.length())
                ensures(values[start..].length() == values.length() - start)
            {
            }
        "#,
        r#"
            func up_to(pos values: &[u32], pos end: usize)
                requires(end <= values.length())
                ensures(values[..end].length() == end)
            {
            }
        "#,
        // An element of a slice is an element of the whole sequence.
        r#"
            func element(pos values: &[u32])
                requires(values.length() >= 3)
                requires(values[1..3][0] == 7)
                ensures(values[1] == 7)
            {
            }
        "#,
        r#"
            func element_at(pos values: &[u32], pos start: usize, pos index: usize)
                requires(start < values.length() && index < values.length() - start)
                requires(values[start..][index] == 7)
                ensures(values[start + index] == 7)
            {
            }
        "#,
        // A slice of a slice counts from the start of the first one.
        r#"
            func nested(pos values: &[u32])
                requires(values.length() >= 5)
                requires(values[1..5][1..3][0] == 7)
                ensures(values[2] == 7)
            {
            }
        "#,
    ] {
        assert_errors(body, &[]);
    }
}

#[test]
fn a_clause_and_the_body_name_the_same_slice() {
    for body in [
        r#"
            func pass(pos values: &[u32])
                requires(values.length() >= 3)
                requires(first(&values[1..3]) == 7)
            {
                need_seven(&values[1..3]);
                need_two(&values[1..3]);
            }
        "#,
        r#"
            func pass_named(pos values: &[u32], pos start: usize)
                requires(start < values.length())
                requires(first(&values[start..]) == 7)
            {
                let rest = &values[start..];

                need_seven(rest);
            }
        "#,
        r#"
            func tail(pos values: &[u32]) -> &[u32]
                requires(values.length() >= 3)
                requires(values[1] == 7)
                ensures(result.length() > 0 && result[0] == 7)
            {
                return &values[1..];
            }
        "#,
    ] {
        assert_errors(body, &[]);
    }
}

#[test]
fn a_clause_does_not_say_more_about_a_slice_than_holds() {
    assert_errors(
        r#"
            func longer(pos values: &[u32])
                requires(values.length() >= 3)
                ensures(values[1..3].length() == 3)
            {
            }
        "#,
        &[(DiagnosticKind::CheckingPostconditionNotProven, "values[1..3].length() == 3")],
    );

    // Naming a slice doesn't show that its end lies in the sequence.
    assert_errors(
        r#"
            func outside(pos values: &[u32], pos end: usize)
                requires(values[..end].length() == 2)
                ensures(end <= values.length())
            {
            }
        "#,
        &[
            (
                DiagnosticKind::CheckingExecutionGuaranteeNotProven,
                "requires(values[..end].length() == 2)",
            ),
            (DiagnosticKind::CheckingPostconditionNotProven, "end <= values.length()"),
        ],
    );

    assert_errors(
        r#"
            func other_part(pos values: &[u32])
                requires(values.length() >= 3)
                requires(first(&values[1..3]) == 7)
            {
                need_seven(&values[..2]);
            }
        "#,
        &[(DiagnosticKind::CheckingRequirementNotProven, "need_seven(&values[..2])")],
    );

    assert_errors(
        r#"
            func changed(pos values: &mut [u32])
                requires(values.length() >= 3)
                requires(first(&values[1..3]) == 7)
            {
                values[1] = 0;

                need_seven(&values[1..3]);
            }
        "#,
        &[(DiagnosticKind::CheckingRequirementNotProven, "need_seven(&values[1..3])")],
    );
}

#[test]
fn an_element_at_a_fixed_position_satisfies_its_type() {
    const POSITIVE: &str = r#"
        struct Positive
            requires(self.value > 0)
        {
            value: i32;
        }

        func need_positive(pos value: i32) requires(value > 0) {}
    "#;

    assert_errors(
        &format!(
            r#"{POSITIVE}
                func third(pos values: &[Positive])
                    requires(values.length() > 2)
                {{
                    need_positive(values[2].value);
                }}
            "#
        ),
        &[],
    );

    // Naming a third element doesn't show that there is one.
    assert_errors(
        &format!(
            r#"{POSITIVE}
                func short(pos values: &[Positive])
                    requires(values.length() == 2 && values[2].value == 0)
                {{
                    need_positive(0);
                }}
            "#
        ),
        &[
            (
                DiagnosticKind::CheckingExecutionGuaranteeNotProven,
                "requires(values.length() == 2 && values[2].value == 0)",
            ),
            (DiagnosticKind::CheckingRequirementNotProven, "need_positive(0)"),
        ],
    );
}
