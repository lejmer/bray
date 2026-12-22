use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

const DECLARATIONS: &str = r#"
    module app;

    struct Record { mut number: usize; }
    union Choice { First(pos number: usize); Second; }

    const func positive(pos value: usize) -> bool
        requires(value > 0)
    {
        return true;
    }

    const func first(pos value: &Choice) -> bool
        requires(value matches .First(_))
    {
        return true;
    }
"#;

/// Checks declarations and compares their errors, each with the source it names, in source order.
fn assert_errors(body: &str, kind: DiagnosticKind, expected: &[&str]) {
    let expected = expected.iter().map(|text| (kind, (*text).to_owned())).collect::<Vec<_>>();

    assert_eq!(source_errors(&format!("{DECLARATIONS}{body}")), expected, "{body}");
}

fn assert_unproven(body: &str, expected: &[&str]) {
    assert_errors(body, DiagnosticKind::CheckingRequirementNotProven, expected);
}

#[test]
fn a_call_in_a_predicate_needs_what_the_predicate_tests_before_it() {
    assert_unproven(
        r#"
            predicate after(value: usize) = value > 0 && positive(value);
            predicate otherwise(value: usize) = value == 0 || positive(value);
            predicate variant(value: &Choice) = value matches .Second || first(value);
            predicate within(limit: usize, value: usize) = value > 0 && value < limit;
            predicate named(value: usize) = within(value = value, limit = 9) && positive(value);
            predicate swapped(value: usize) = within(value = 9, limit = value) && positive(value - 9);
            predicate borrowed(value: &Choice) = value matches .First(_);
            predicate forwarded(value: &Choice) = borrowed(value = value) && first(value);
            predicate before(value: usize) = positive(value) && value > 0;
            predicate never(value: &Choice) = first(value);
        "#,
        &["positive(value)", "first(value)"],
    );
}

const SELECTED: &str = r#"
    trusted module app;

    struct Cursor { count: usize; }

    trusted predicate selected(cursor: &Cursor);

    const func position(pos cursor: &Cursor) -> usize
        requires(trusted selected(cursor = cursor))
    {
        return cursor.count;
    }

    predicate chosen(cursor: &Cursor) = selected(cursor = cursor) && cursor.count < 9;
"#;

#[test]
fn a_call_in_a_predicate_relies_on_the_trusted_predicates_tested_before_it() {
    let body = r#"
        predicate after(cursor: &Cursor) = selected(cursor = cursor) && position(cursor) > 0;
        predicate otherwise(cursor: &Cursor) = !selected(cursor = cursor) || position(cursor) > 0;
        predicate between(cursor: &Cursor) = (selected(cursor = cursor) && cursor.count < 9) && position(cursor) > 0;
        predicate nested(cursor: &Cursor) = chosen(cursor = cursor) && position(cursor) > 0;

        predicate before(cursor: &Cursor) = position(cursor) > 1 && selected(cursor = cursor);
        predicate either(cursor: &Cursor) = selected(cursor = cursor) || position(cursor) > 2;
        predicate other(cursor: &Cursor, second: &Cursor) = selected(cursor = second) && position(cursor) > 3;
    "#;

    let unproven = (
        DiagnosticKind::CheckingTrustedObligationNotProven,
        "position(cursor)".to_owned(),
    );

    assert_eq!(source_errors(&format!("{SELECTED}{body}")), vec![unproven; 3]);
}

#[test]
fn a_requirement_relies_on_the_trusted_ones_before_it() {
    let body = r#"
        func listed(pos cursor: &Cursor) requires(trusted selected(cursor = cursor), position(cursor) > 0) {}
        func joined(pos cursor: &Cursor) requires(trusted selected(cursor = cursor) && position(cursor) > 0) {}
        func reversed(pos cursor: &Cursor) requires(position(cursor) > 0, trusted selected(cursor = cursor)) {}
    "#;

    assert_eq!(
        source_errors(&format!("{SELECTED}{body}")),
        [(
            DiagnosticKind::CheckingTrustedObligationNotProven,
            "position(cursor)".to_owned()
        )]
    );
}

#[test]
fn a_predicate_stands_for_the_trusted_predicates_in_it() {
    let body = r#"
        trusted func select(pos cursor: &Cursor) ensures(trusted selected(cursor = cursor)) {}
        func ask(pos cursor: &Cursor) requires(trusted chosen(cursor = cursor)) {}

        func required(pos cursor: &Cursor) requires(trusted chosen(cursor = cursor)) { _ = trusted position(cursor); }
        func shown(pos cursor: &Cursor) requires(cursor.count < 9) { select(cursor); trusted ask(cursor); }
        func missing(pos cursor: &Cursor) requires(cursor.count < 9) { trusted ask(cursor); }
    "#;

    assert_eq!(
        source_errors(&format!("{SELECTED}{body}")),
        [(DiagnosticKind::CheckingTrustedObligationNotProven, "ask(cursor)".to_owned())]
    );
}

#[test]
fn a_predicate_reads_a_payload_only_of_the_active_variant() {
    assert_errors(
        r#"
            predicate tested(value: Choice) = value matches .First(_) && value.number > 0;
            predicate untested(value: Choice) = value.number > 0;
        "#,
        DiagnosticKind::CheckingInactiveUnionPayload,
        &["value.number"],
    );
}

#[test]
fn a_requirement_builds_on_those_before_it() {
    assert_unproven(
        r#"
            trait Contracts
            {
                func same_clause(pos value: usize) requires(value > 0, positive(value));
                func next_clause(pos value: usize) requires(value > 0) requires(positive(value));
                func reversed(pos value: usize) requires(positive(value), value > 0);
            }
        "#,
        &["positive(value)"],
    );
}

#[test]
fn a_postcondition_builds_on_requirements_about_what_cannot_change() {
    assert_unproven(
        r#"
            trait Contracts
            {
                func own(pos value: usize) requires(value > 0) ensures(positive(value));

                func shared(pos value: &Record) requires(value.number > 0) ensures(positive(value.number));

                func changed(pos value: &mut Record)
                    requires(value.number > 0)
                    ensures(positive(value.number + 0));

                func established(pos value: &mut Record)
                    ensures(value.number > 0)
                    ensures(positive(value.number));

                func returned() -> usize ensures(result > 0, positive(result));
                func unknown() -> usize ensures(positive(result));
            }
        "#,
        &["positive(value.number + 0)", "positive(result)"],
    );
}

#[test]
fn a_group_adds_its_guards_and_keeps_its_promises() {
    assert_unproven(
        r#"
            trait Contracts
            {
                func nested(pos value: usize) -> usize
                    when(value > 0)
                    {
                        ensures(positive(value))

                        when(value > 2) { ensures(positive(value - 2)) }
                    };

                func outside(pos value: usize) -> usize
                    when(value > 0) { ensures(result > 0) }
                    ensures(positive(result));

                func guard(pos value: usize) when(positive(value)) { ensures(value > 0) };
            }
        "#,
        &["positive(result)", "positive(value)"],
    );
}

#[test]
fn a_callable_type_follows_the_same_rules() {
    assert_unproven(
        r#"
            func required(pos call: func(pos value: usize) requires(value > 0, positive(value))) {}
            func missing(pos call: func(pos value: usize) requires(positive(value))) {}

            func group(pos call: func(pos value: usize) when(value > 1) { ensures(positive(value - 1)) }) {}

            func changed(
                pos call: func(pos value: &mut Record)
                    when(value.number > 0) { ensures(positive(value.number)) }
            )
            {
            }

            func guard(pos call: func(pos value: usize) when(positive(value + 0)) { ensures(value > 0) }) {}
        "#,
        &[
            "positive(value)",
            "positive(value.number)",
            "positive(value + 0)",
        ],
    );
}

#[test]
fn a_lambda_follows_the_same_rules() {
    assert_unproven(
        r#"
            func lambdas()
            {
                let required = lambda(pos value: usize) requires(value > 0, positive(value)) {};
                let missing = lambda(pos value: usize) requires(positive(value)) {};
            }

            func default(
                pos value: usize = (const lambda(pos value: usize) -> usize
                    when(positive(value + 0)) { ensures(value == value) }
                {
                    return value;
                })(1)
            )
            {
            }
        "#,
        &["positive(value)", "positive(value + 0)"],
    );
}

#[test]
fn generic_constraints_hold_inside_the_declaration() {
    assert_unproven(
        r#"
            func body<const count: usize>() -> bool with(count > 2) { return positive(count); }
            func clause<const count: usize>() with(count > 2) requires(positive(count)) {}

            func lambdas<const count: usize>() with(count > 2)
            {
                let inner = lambda() -> bool { return positive(count); };
            }

            func unrelated<const count: usize>() -> bool with(count > 2) { return positive(count - 3); }
            func missing<const count: usize>() requires(positive(count)) {}

            struct Boxed<const count: usize>
                with(count > 2, positive(count))
            {
                number: usize;

                func member() -> bool { return positive(count); }
            }

            struct Reversed<const count: usize>
                with(positive(count), count > 2)
            {
                number: usize;
            }
        "#,
        &["positive(count - 3)", "positive(count)", "positive(count)"],
    );
}

#[test]
fn a_name_that_a_clause_introduces_is_no_input_of_it() {
    for declaration in [
        "struct Scores
            requires(all({ each score in self.values { yield score.* > 0; } }))
        {
            values: [i32; 2];
        }",
        "func call(
            pos check: func(limit: i32, values: &[i32]) requires(all({ each value in values.* { yield value.* < limit; } })),
        ) {}",
    ] {
        assert_errors(declaration, DiagnosticKind::CheckingRequirementNotProven, &[]);
    }
}
