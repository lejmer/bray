//! Proofs with conditions about every element of a sequence.

use bray_diagnostics::DiagnosticKind;

use super::test_support::compilation;

const DECLARATIONS: &str = "
    module app;

    struct Span { low: i32; high: i32; }

    predicate all_zero(values: &[u8]) = all({ each value in values.* { yield value.* == 0; } });

    predicate sorted(values: &[i32]) =
        all({ each index in 1..values.length() { yield values[index - 1] <= values[index]; } });
";

/// Checks a body whose only possible error is a postcondition that it doesn't establish.
fn assert_body(function: &str, is_proven: bool) {
    let source = format!("{DECLARATIONS}{function}");
    let expected = (!is_proven).then_some(DiagnosticKind::CheckingPostconditionNotProven);

    bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
}

/// Checks which postconditions follow from the requirements alone.
fn assert_follow(cases: &[(&str, &str, &str)], is_proven: bool) {
    for (parameters, requires, ensures) in cases {
        assert_body(
            &format!("func follow({parameters}) requires({requires}) ensures({ensures}) {{}}"),
            is_proven,
        );
    }
}

#[test]
fn a_condition_about_every_element_holds_for_each_one() {
    assert_follow(
        &[
            (
                "values: &[i32], index: usize",
                "index < values.length(), all({ each value in values.* { yield value.* > 0; } })",
                "values[index] > 0",
            ),
            (
                "values: &[i32]",
                "values.length() > 5, sorted(values = values)",
                "values[4] <= values[5]",
            ),
            (
                "spans: &[Span], index: usize",
                "index < spans.length(), all({ each span in spans.* { yield span.low <= span.high; } })",
                "spans[index].low <= spans[index].high",
            ),
            (
                "rows: &[[i32; 4]], row: usize, column: usize",
                "row < rows.length(), column < 4, \
                 all({ each cells in rows.* { yield all({ each cell in cells.* { yield cell.* > 0; } }); } })",
                "rows[row][column] > 0",
            ),
            (
                "limit: usize, at: usize",
                "at < limit, all({ each number in 0..limit { yield number * number < 100; } })",
                "at * at < 100",
            ),
            (
                "values: &[i32], index: usize",
                "index < values.length(), !any({ each value in values.* { yield value.* <= 0; } })",
                "values[index] > 0",
            ),
        ],
        true,
    );
}

#[test]
fn a_condition_about_every_element_says_nothing_about_others() {
    assert_follow(
        &[
            // The first element is left out.
            (
                "values: &[i32], index: usize",
                "index < values.length(), all({ each value in values[1..] { yield value.* > 0; } })",
                "values[index] > 0",
            ),
            (
                "limit: usize, at: usize",
                "at <= limit, all({ each number in 0..limit { yield number * number < 100; } })",
                "at * at < 100",
            ),
            (
                "values: &[i32], others: &[i32]",
                "values.length() == others.length(), all({ each value in values.* { yield value.* > 0; } })",
                "all({ each value in others.* { yield value.* > 0; } })",
            ),
            (
                "values: &[i32]",
                "values.length() > 5, sorted(values = values)",
                "values[5] <= values[4]",
            ),
        ],
        false,
    );
}

#[test]
fn a_condition_about_every_element_holds_for_parts_and_from_parts() {
    assert_follow(
        &[
            (
                "values: &[u8], split: usize",
                "split <= values.length(), all_zero(values = &values.*)",
                "all_zero(values = &values[..split]), all_zero(values = &values[split..])",
            ),
            (
                "values: &[u8], split: usize",
                "split <= values.length(), all_zero(values = &values[..split]), all_zero(values = &values[split..])",
                "all_zero(values = &values.*)",
            ),
            ("values: &[u8]", "values.length() == 0", "all_zero(values = &values.*)"),
            (
                "values: &[u8], index: usize",
                "index < values.length(), values[index] == 0",
                "all_zero(values = &values[index..index + 1])",
            ),
            (
                "values: &[u8], index: usize",
                "index < values.length(), all_zero(values = &values[..index]), values[index] == 0",
                "all_zero(values = &values[..index + 1])",
            ),
            (
                "values: &[i32], index: usize",
                "index < values.length(), values[index] <= 0",
                "any({ each value in values.* { yield value.* <= 0; } })",
            ),
        ],
        true,
    );

    assert_follow(
        &[
            // Nothing says that element 4 is zero.
            (
                "values: &[u8]",
                "values.length() > 5, all_zero(values = &values[..4]), all_zero(values = &values[5..])",
                "all_zero(values = &values.*)",
            ),
            ("values: &[u8]", "values.length() == 1", "all_zero(values = &values.*)"),
        ],
        false,
    );
}

#[test]
fn a_write_changes_only_what_holds_for_its_element() {
    let function = |parameters, ensures, body| {
        format!(
            "func change(pos values: &mut [u8], {parameters})
                requires(first < values.length(), second < values.length(), all_zero(values = &values.*))
                ensures({ensures})
            {{
                {body}
            }}"
        )
    };

    let indices = "first: usize, second: usize";

    for (ensures, body) in [
        ("all_zero(values = &values.*)", "values[first] = 0;"),
        ("all_zero(values = &values.*)", "values[first] = values[second];"),
        (
            "all_zero(values = &values.*)",
            "let held = values[first]; values[first] = values[second]; values[second] = held;",
        ),
        // The second write repairs the first.
        ("all_zero(values = &values.*)", "values[first] = 1; values[first] = 0;"),
        (
            "all_zero(values = &values[..first]), all_zero(values = &values[first + 1..])",
            "values[first] = 1;",
        ),
    ] {
        assert_body(&function(indices, ensures, body), true);
    }

    for (ensures, body) in [
        ("all_zero(values = &values.*)", "values[first] = 1;"),
        ("all_zero(values = &values.*)", "values[first] = 1; values[second] = 0;"),
        ("all_zero(values = &values[first..])", "values[first] = 1;"),
    ] {
        assert_body(&function(indices, ensures, body), false);
    }
}

#[test]
fn a_call_can_change_every_element() {
    let source = |ensures| {
        format!(
            "func change(pos values: &mut [u8]) {ensures} {{}}

            func forward(pos values: &mut [u8])
                requires(all_zero(values = &values.*))
                ensures(all_zero(values = &values.*))
            {{
                change(values);
            }}"
        )
    };

    assert_body(
        &source("requires(all_zero(values = &values.*)) ensures(all_zero(values = &values.*))"),
        true,
    );

    assert_body(&source(""), false);
}

#[test]
fn a_new_array_says_what_its_elements_are() {
    for (body, is_proven) in [
        ("return [1, 2, 3];", true),
        ("return [1, 0, 3];", false),
        ("return [7; 3];", true),
        ("return [0; 3];", false),
        ("let mut values = [0, 2, 3]; values[0] = 1; return values;", true),
        ("return [positive(), 2, positive()];", true),
        ("return [positive(), 0, positive()];", false),
    ] {
        assert_body(
            &format!(
                "func positive() -> i32 ensures(result > 0) {{ return 5; }}

                func made() -> [i32; 3]
                    ensures(all({{ each value in result {{ yield value.* > 0; }} }}))
                {{
                    {body}
                }}"
            ),
            is_proven,
        );
    }
}

#[test]
fn a_type_can_require_a_condition_of_every_element() {
    for (values, is_proven) in [("[1, 2]", true), ("[1, 0]", false)] {
        let source = format!(
            "module app;

            struct Weights
                requires(all({{ each value in self.values {{ yield value.* > 0; }} }}))
            {{
                values: [i32; 2];
            }}

            func first(pos weights: &Weights) -> i32 ensures(result > 0) {{ return weights.values[0]; }}

            func make() -> Weights {{ return Weights {{ values = {values} }}; }}"
        );

        let expected = (!is_proven).then_some(DiagnosticKind::CheckingRequirementNotProven);

        bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
    }
}

#[test]
fn a_loop_over_positions_establishes_a_condition_of_every_element() {
    let source = r#"
module app;

predicate all_zero(values: &[u8]) = all({ each value in values.* { yield value.* == 0; } });

predicate sorted(values: &[i32]) = all({ each index in 1..values.length() { yield values[index - 1] <= values[index]; } });

func clear(pos values: &mut [u8]) ensures(all_zero(&values.*)) {
    for index in 0..values.length() { values[index] = 0; }
}

func is_zero(pos values: &[u8]) -> bool ensures(!result || all_zero(values)) {
    for index in 0..values.length() { if values[index] != 0 { return false; } }
    return true;
}

func is_sorted(pos values: &[i32]) -> bool ensures(!result || sorted(values)) {
    for index in 1..values.length() { if values[index - 1] > values[index] { return false; } }
    return true;
}

func take(pos values: &[i32]) requires(sorted(values)) {}

func check(pos values: &[i32]) {
    if all({ each index in 1..values.length() { yield values[index - 1] <= values[index]; } }) { take(values); }
}
"#;

    assert_eq!(super::support::fixtures::source_errors(source).len(), 0, "{source}");
}

#[test]
fn a_loop_that_leaves_an_element_out_does_not_establish_the_condition() {
    let source = r#"
module app;

predicate all_zero(values: &[u8]) = all({ each value in values.* { yield value.* == 0; } });

func skips(pos values: &mut [u8]) ensures(all_zero(&values.*)) {
    for index in 1..values.length() { values[index] = 0; }
}

func stops(pos values: &mut [u8]) ensures(all_zero(&values.*)) {
    for index in 0..values.length() { if index == 7 { break; } values[index] = 0; }
}

func undoes(pos values: &mut [u8]) ensures(all_zero(&values.*)) {
    for index in 0..values.length() { values[index] = 0; values[0] = 1; }
}
"#;

    assert_eq!(super::support::fixtures::source_errors(source).len(), 3, "{source}");
}

#[test]
fn a_loop_over_elements_establishes_a_condition_of_every_element() {
    let source = r#"
module app;

predicate all_zero(values: &[u8]) = all({ each value in values.* { yield value.* == 0; } });

func by_element(pos values: &mut [u8]) ensures(all_zero(&values.*)) {
    for value in mut values.* { value.* = 0; }
}
"#;

    assert_eq!(super::support::fixtures::source_errors(source).len(), 0, "{source}");
}

#[test]
fn a_write_through_a_local_borrow_reaches_the_borrowed_place() {
    let source = r#"
module app;

func named(pos values: &mut [u8], pos at: usize) requires(at < values.length()) ensures(values[at] == 0) {
    let value = &mut values[at];
    value.* = 0;
}

func named_rest(pos values: &mut [u8], pos at: usize) requires(at < values.length()) ensures(values[at] == 0) {
    let rest = &mut values.*;
    rest[at] = 0;
}

struct Pair { mut first: i32; mut second: i32; }

func field(pos pair: &mut Pair) ensures(pair.first == 0) {
    let first = &mut pair.first;
    first.* = 0;
}
"#;

    assert_eq!(super::support::fixtures::source_errors(source).len(), 0, "{source}");
}
