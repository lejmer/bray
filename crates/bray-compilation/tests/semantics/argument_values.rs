//! Arguments that take their type from the parameter that they go to: function names, and expressions such as an `if`
//! that get their value from `yield` or `break`.

use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

const DECLARATIONS: &str = r#"
    module app;

    struct Node { mut id: i32; }

    callable Visit = func(pos node: &mut Node);
    callable Look = func(pos node: &mut Node) writes();

    union Step { Go(pos visit: Visit); Stay; }

    func flag() -> bool { return true; }

    func quiet(pos node: &mut Node) writes() {}
    func loud(pos node: &mut Node) { node.id = 1; }
    func other(pos value: bool) {}
    func ignore<T>(pos value: T) with(disposable<T>()) {}
    func change(pos value: &mut i32) {}
    func keep(pos value: &mut i32) writes() {}

    func look(pos visit: Look) {}
    func look_or_number(pos value: i32) {}
    overload on_look = { look, look_or_number }

    func maybe(pos visit: Visit?) {}
    func maybe_or_number(pos value: i32) {}
    overload on_maybe = { maybe, maybe_or_number }

    func either_look(pos visit: Look) {}
    func either_maybe(pos visit: Visit?) {}
    overload either = { either_look, either_maybe }

    func wide(pos value: i64) {}
    func truth(pos value: bool) {}
    overload on_wide = { wide, truth }

    func small(pos value: i32) {}
    func large(pos value: i64) {}
    overload on_integer = { small, large }

    func optional(pos value: i32?) {}
    func text(pos value: string) {}
    overload on_optional = { optional, text }

    func count(pos visit: func(pos value: i32)) {}
    func count_text(pos value: string) {}
    overload on_count = { count, count_text }

    func run(pos visit: Visit) {}
    func apply<T>(pos value: T, visit: func(pos value: &mut T)) -> T with(disposable<T>()) { return value; }
    func only<T>(visit: func(pos value: &mut T)) {}
    func echo<T>(pos value: T) -> T { return value; }
    func pair<T>(pos first: T, pos second: T) with(disposable<T>()) {}
    func visitor() -> Visit { return loud; }
"#;

/// A lambda that promises what `Look` states.
const QUIET: &str = "lambda(pos node: &mut Node) writes() {}";

/// A lambda that promises less than `Look` states.
const LOUD: &str = "lambda(pos node: &mut Node) { node.id = 1; }";

fn errors(body: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&format!(
        "{DECLARATIONS} func caller(pos known: i32, pos absent: i32?) {{ {body} }}"
    ))
}

fn assert_accepted(body: &str) {
    assert_eq!(errors(body), [], "{body}");
}

fn assert_error(body: &str, kind: DiagnosticKind, source: &str) {
    assert_eq!(errors(body), [(kind, source.to_owned())], "{body}");
}

/// Returns an `if` that yields one of two values.
fn choice(first: &str, second: &str) -> String {
    format!("if flag() {{ yield {first}; }} else {{ yield {second}; }}")
}

#[test]
fn an_overload_takes_a_function_name_that_fits_one_arm() {
    for body in [
        "on_look(quiet);",
        "on_maybe(quiet);",
        "on_maybe(loud);",
        "on_count(ignore<i32>);",
        "on_maybe(visit = quiet);",
    ] {
        assert_accepted(body);
    }

    // The contract doesn't select an arm, so the selected one reports it.
    assert_error("on_look(loud);", DiagnosticKind::CheckingIncompatibleExpressionType, "loud");
}

#[test]
fn an_overload_rejects_a_function_name_that_fits_no_arm_or_several() {
    for body in ["on_look(other)", "either(other)", "on_count(ignore<bool>)"] {
        assert_error(&format!("{body};"), DiagnosticKind::CheckingIncompatibleCandidate, body);
    }

    assert_error("either(quiet);", DiagnosticKind::CheckingAmbiguousCandidate, "either(quiet)");
}

#[test]
fn an_overload_takes_an_argument_whose_values_fit_one_arm() {
    for value in [
        choice("1", "2"),
        choice("1", &choice("2", "3")),
        choice("1", "panic(\"stop\")"),
        choice("panic(\"stop\")", "1"),
        "match flag() { case true { yield 1; } case _ { yield 2; } }".to_owned(),
        "{ yield 1; }".to_owned(),
        "loop { if flag() { break 1; } break 2; }".to_owned(),
    ] {
        assert_accepted(&format!("on_wide({value});"));
        assert_accepted(&format!("on_maybe({value});"));
    }

    for (first, second) in [
        ("quiet", "loud"),
        (QUIET, LOUD),
        (QUIET, "loud"),
        ("loud", QUIET),
    ] {
        assert_accepted(&format!("on_maybe({});", choice(first, second)));
        assert_accepted(&format!("run({});", choice(first, second)));
        assert_accepted(&format!("let step: Step = .Go({});", choice(first, second)));
    }

    assert_accepted(&format!("on_maybe({});", choice("quiet", "none")));
    assert_accepted(&format!("on_look({{ yield {QUIET}; }});"));

    assert_accepted(&format!(
        "on_look(match flag() {{ case true {{ yield {QUIET}; }} case _ {{ yield quiet; }} }});"
    ));
}

#[test]
fn an_overload_rejects_an_argument_with_a_value_that_does_not_fit() {
    // Each value on its own rules out one arm.
    assert_error(
        &format!("on_wide({});", choice("1", "true")),
        DiagnosticKind::CheckingDifferentValueTypes,
        "true",
    );

    let call = format!("on_integer({})", choice("1", "2"));

    assert_error(&format!("{call};"), DiagnosticKind::CheckingAmbiguousCandidate, &call);

    let call = format!("on_maybe({})", choice("true", "false"));

    assert_error(&format!("{call};"), DiagnosticKind::CheckingIncompatibleCandidate, &call);

    // The contract of each value is compared with the parameter of the selected arm.
    for (first, second, wrong) in [("quiet", "loud", "loud"), (QUIET, LOUD, LOUD)] {
        assert_error(
            &format!("on_look({});", choice(first, second)),
            DiagnosticKind::CheckingIncompatibleExpressionType,
            wrong,
        );
    }
}

#[test]
fn a_generic_call_takes_an_argument_whose_values_fit() {
    let promises = "lambda(pos value: &mut i32) writes() {}";
    let states_nothing = "lambda(pos value: &mut i32) {}";

    for (first, second) in [
        (promises, states_nothing),
        ("change", "keep"),
        ("change", promises),
        (promises, "panic(\"stop\")"),
    ] {
        assert_accepted(&format!("apply(1, visit = {});", choice(first, second)));
        assert_accepted(&format!("only(visit = {});", choice(first, second)));
    }

    // The values decide the type of the literal.
    let long = "lambda(pos value: &mut i64) {}";

    assert_accepted(&format!("let value: i64 = apply(1, visit = {});", choice(long, long)));
    assert_accepted(&format!("pair(visitor(), {});", choice("quiet", LOUD)));

    assert_error(
        &format!("only(visit = {});", choice(promises, long)),
        DiagnosticKind::CheckingDifferentValueTypes,
        long,
    );
}

#[test]
fn a_generic_call_reads_its_types_from_a_function_name() {
    for body in [
        "only(visit = change);",
        "pair(visitor(), quiet);",
        "pair(quiet, visitor());",
        // The function keeps its own contract where the call expects no other.
        "look(echo(quiet));",
    ] {
        assert_accepted(body);
    }

    assert_error(
        "run(echo(quiet));",
        DiagnosticKind::CheckingIncompatibleExpressionType,
        "echo(quiet)",
    );

    assert_error(
        "only(visit = other);",
        DiagnosticKind::CheckingNoApplicableCandidate,
        "only(visit = other)",
    );
}

#[test]
fn values_and_nullable_values_have_one_nullable_result_in_any_order() {
    for (first, second) in [
        ("known", "known"),
        ("known", "1"),
        ("1", "known"),
        ("known", "none"),
        ("none", "known"),
        ("known", "absent"),
        ("absent", "known"),
    ] {
        let value = choice(first, second);

        assert_accepted(&format!("optional({value});"));
        assert_accepted(&format!("on_optional({value});"));
        assert_accepted(&format!("optional({});", choice("known", &value)));
        assert_accepted(&format!("let value: i32? = {value};"));
    }

    for (first, second) in [("known", "absent"), ("absent", "known")] {
        let value = choice(first, second);

        assert_accepted(&format!("let value = {value}; optional(value);"));

        assert_error(
            &format!("small({value});"),
            DiagnosticKind::CheckingIncompatibleExpressionType,
            "absent",
        );
    }

    assert_accepted("optional(loop { if flag() { break known; } break absent; });");
}
