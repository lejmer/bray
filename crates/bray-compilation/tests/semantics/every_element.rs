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
fn a_loop_that_fills_each_element_says_what_every_element_is() {
    for body in [
        "for index in 0..values.length() { values[index] = 0; }",
        "for value in mut values.* { value.* = 0; }",
        "for value in mut values.* { if value.* != 0 { value.* = 0; } }",
        "let mut index: usize = 0; while index < values.length() { values[index] = 0; index += 1; }",
        "if values.length() == 0 { return; } values[0] = 0; for value in mut values[1..] { value.* = 0; }",
    ] {
        assert_body(
            &format!("func fill(values: &mut [u8]) ensures(all_zero(values = &values.*)) {{ {body} }}"),
            true,
        );
    }

    for (parameters, clauses, body) in [
        (
            "values: &mut [u8], index: usize",
            "requires(index < values.length()) ensures(values[index] == 0)",
            "for value in mut values.* { value.* = 0; }",
        ),
        (
            "values: &mut [u8], count: usize",
            "requires(count <= values.length()) ensures(all_zero(values = &values[..count]))",
            "for index in 0..count { values[index] = 0; }",
        ),
        (
            "spans: &mut [Span]",
            "ensures(all({ each span in spans.* { yield span.low <= span.high; } }))",
            "for index in 0..spans.length() { spans[index] = Span { low = 1, high = 2 }; }",
        ),
    ] {
        assert_body(&format!("func fill({parameters}) {clauses} {{ {body} }}"), true);
    }

    assert_body(
        "func fill() -> [u8; 9] ensures(all({ each index in 0..result.length() { yield result[index] == 0; } }))
        {
            let mut values: [u8; 9] = [1; 9];
            for value in mut values { value.* = 0; }
            return values;
        }",
        true,
    );

    assert_body(
        "func zero(pos value: &mut u8) ensures(value.* == 0) { value.* = 0; }

        func fill(values: &mut [u8]) ensures(all_zero(values = &values.*))
        {
            for value in mut values.* { zero(value); }
        }",
        true,
    );
}

#[test]
fn a_loop_that_misses_an_element_does_not_say_what_every_element_is() {
    for body in [
        "for index in 1..values.length() { values[index] = 0; }",
        "for index in 1..values.length() { values[index - 1] = 0; }",
        "for index in 0..values.length() { if index == 3 { break; } values[index] = 0; }",
        "for index in 0..values.length() { if index == 3 { return; } values[index] = 0; }",
        "for index in 0..values.length() { if index == 3 { continue; } values[index] = 0; }",
        "let mut index: usize = 0; while index < values.length() { values[index] = 0; index += 2; }",
        "for value in mut values.* { if value.* == 9 { break; } value.* = 0; }",
        "for value in mut values.* { if value.* == 9 { continue; } value.* = 0; }",
        "for value in mut values.* { value.* = 0; value.* = 1; }",
        "for value in mut values[1..] { value.* = 0; }",
        "if values.length() < 3 { return; } values[0] = 0; for value in mut values[2..] { value.* = 0; }",
        "for value in mut values.* { value.* = 0; } if values.length() > 2 { values[1] = 2; }",
    ] {
        assert_body(
            &format!("func fill(values: &mut [u8]) ensures(all_zero(values = &values.*)) {{ {body} }}"),
            false,
        );
    }
}

#[test]
fn a_loop_that_tests_each_element_says_what_every_element_is() {
    for (body, is_proven) in [
        (
            "for index in 0..values.length() { if values[index] != 0 { return false; } } return true;",
            true,
        ),
        ("for value in values.* { if value.* != 0 { return false; } } return true;", true),
        (
            "let mut ok = true; for value in values.* { if value.* != 0 { ok = false; } } return ok;",
            true,
        ),
        (
            "let mut bad = false; for value in values.* { if value.* != 0 { bad = true; } } return !bad;",
            true,
        ),
        (
            "for value in values.* { if value.* == 0 { return false; } } return true;",
            false,
        ),
        ("for value in values.* { if value.* != 0 { return true; } } return true;", false),
        (
            "let mut ok = true; for value in values.* { ok = value.* == 0; } return ok;",
            false,
        ),
    ] {
        assert_body(
            &format!("func is_zero(values: &[u8]) -> bool ensures(!result || all_zero(values = values)) {{ {body} }}"),
            is_proven,
        );
    }

    assert_body(
        "func is_sorted(values: &[i32]) -> bool ensures(!result || sorted(values = values))
        {
            for index in 1..values.length() { if values[index - 1] > values[index] { return false; } }
            return true;
        }",
        true,
    );
}

#[test]
fn a_loop_inside_a_loop_says_what_every_element_is() {
    for (body, is_proven) in [
        (
            "for row in 0..rows.length() { for column in 0..rows[row].length() { rows[row][column] = 0; } }",
            true,
        ),
        ("for row in mut rows.* { for cell in mut row.* { cell.* = 0; } }", true),
        (
            "let columns: usize = 2; \
             for row in 0..rows.length() { for column in 0..columns { rows[row][column] = 0; } }",
            false,
        ),
    ] {
        assert_body(
            &format!(
                "func fill(rows: &mut [[u8; 4]]) \
                 ensures(all({{ each index in 0..rows.length() {{ yield rows[index][2] == 0; }} }})) {{ {body} }}"
            ),
            is_proven,
        );
    }
}

#[test]
fn a_fold_in_a_body_says_what_every_element_is() {
    for (body, is_proven) in [
        ("return all({ each value in values.* { yield value.* == 0; } });", true),
        (
            "if all({ each value in values.* { yield value.* == 0; } }) { return true; } return false;",
            true,
        ),
        (
            "if any({ each value in values.* { yield value.* != 0; } }) { return false; } return true;",
            true,
        ),
        (
            "assert(all({ each value in values.* { yield value.* == 0; } })); return true;",
            true,
        ),
        ("return !all({ each value in values.* { yield value.* == 0; } });", false),
        ("return any({ each value in values.* { yield value.* == 0; } });", false),
        ("return all({ each value in values[1..] { yield value.* == 0; } });", false),
    ] {
        assert_body(
            &format!("func is_zero(values: &[u8]) -> bool ensures(!result || all_zero(values = values)) {{ {body} }}"),
            is_proven,
        );
    }
}

#[test]
fn an_element_can_be_the_index_of_a_written_element() {
    for (body, is_proven) in [
        (
            "let mut next: [usize; 2] = [0; 2]; \
             while next[1] < values.length() { values[next[1]] = 0; next[1] += 1; }",
            true,
        ),
        // Nothing says that the inner loop starts with the first element in each round of the outer one.
        (
            "let mut next: [usize; 2] = [0; 2]; \
             for row in 0..3 { while next[1] < values.length() \
             { if values[next[1]] != 0 { values[next[1]] = 0; } next[1] += 1; } }",
            false,
        ),
    ] {
        assert_body(
            &format!("func fill(values: &mut [u8]) ensures(all_zero(values = &values.*)) {{ {body} }}"),
            is_proven,
        );
    }
}
