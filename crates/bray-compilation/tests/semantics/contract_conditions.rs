use crate::test_support::compilation;
use bray_diagnostics::{DiagnosticKind, SeverityKind};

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
    let source = format!("{DECLARATIONS}{body}");
    let application = compilation(&source);
    let diagnostics = application.check_diagnostics();

    let mut errors = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            assert_eq!(diagnostic.kind(), kind, "{body}: {diagnostics:#?}");

            let range = diagnostic.primary_span().expect("the error names source").range();

            (range.start().bytes(), range.slice_str(&source).expect("the error names source"))
        })
        .collect::<Vec<_>>();

    errors.sort_unstable();

    let errors = errors.into_iter().map(|(_, text)| text).collect::<Vec<_>>();

    assert_eq!(errors, expected, "{body}");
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
