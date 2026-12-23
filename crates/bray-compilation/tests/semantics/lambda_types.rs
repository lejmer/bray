//! The types that lambdas get from the places that they are written in.

use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

const DECLARATIONS: &str = r#"
    module app;

    struct Node { mut id: i32; }

    callable Visit = func(pos node: &mut Node);
    callable Look = func(pos node: &mut Node) writes();

    struct Visitor { visit: Visit; name: string = ""; }
    struct Slot<T> { visit: T; }
    union Step { Go(pos visit: Visit); Stay; }

    func run(pos visit: Visit) {}
    func look(pos visit: Look) {}
    func maybe(pos visit: Visit?) {}
    func both(pos visits: [Visit; 2]) {}
    func flag() -> bool { return true; }

    func apply<T>(pos value: T, visit: func(pos value: &mut T)) -> T with(disposable<T>()) { return value; }
    func map<T, U>(pos value: &T, change: func(pos value: &T) -> U borrows()) -> U { return change(value); }
    func beside<T>(pos value: T, pos visit: Visit) with(disposable<T>()) {}
    func echo<T>(pos value: T) -> T { return value; }
"#;

/// A lambda that promises more than `Visit` states.
const QUIET: &str = "lambda(pos node: &mut Node) writes() {}";

/// A lambda that promises less than `Look` states.
const LOUD: &str = "lambda(pos node: &mut Node) { node.id = 1; }";

fn assert_accepted(source: &str) {
    assert_eq!(source_errors(&format!("{DECLARATIONS}{source}")), [], "{source}");
}

/// Checks that the only error says that `value` doesn't have the type of its place.
fn assert_mismatch(source: &str, value: &str) {
    assert_eq!(
        source_errors(&format!("{DECLARATIONS}{source}")),
        [(DiagnosticKind::CheckingIncompatibleExpressionType, value.to_owned())],
        "{source}"
    );
}

#[test]
fn a_lambda_that_promises_more_gets_the_type_of_its_place() {
    for body in [
        format!("run({QUIET});"),
        format!("run(visit = {QUIET});"),
        format!("let visit: Visit = {QUIET};"),
        format!("let mut visit: Visit = {LOUD}; visit = {QUIET};"),
        format!("let visitor: Visitor = {{ visit = {QUIET} }};"),
        format!("let visitor = Visitor {{ visit = {QUIET} }};"),
        format!("let slot = Slot<Visit> {{ visit = {QUIET} }};"),
        format!("let slot: Slot<Visit> = {{ visit = {QUIET} }};"),
        format!("let step: Step = .Go({QUIET});"),
        format!("both([{QUIET}, {LOUD}]);"),
        format!("let visits: [Visit; 2] = [{QUIET}, {LOUD}];"),
        format!("let visits: [Visit; 2] = [{QUIET}; 2];"),
        format!("let visits: (Visit, i32) = ({QUIET}, 1);"),
        format!("let visit: Visit = if flag() {{ yield {QUIET}; }} else {{ yield {LOUD}; }};"),
        format!("run(if flag() {{ yield {LOUD}; }} else {{ yield {QUIET}; }});"),
        format!("let visit: Visit = match flag() {{ case true {{ yield {QUIET}; }} case _ {{ yield {LOUD}; }} }};"),
        format!("maybe({QUIET});"),
        format!("let visit: Visit? = {QUIET};"),
        format!("let visit: Visit? = if flag() {{ yield {QUIET}; }} else {{ yield none; }};"),
        format!("let visit = {QUIET} as Visit; run(visit);"),
        format!("echo<Visit>({QUIET});"),
        format!("let visit: Visit = loop {{ break {QUIET}; }};"),
        format!("let visit: box Visit = box({QUIET});"),
        format!("let visit: &Visit = &{QUIET};"),
        format!("beside(true, {QUIET});"),
        format!("beside(true, if flag() {{ yield {QUIET}; }} else {{ yield {LOUD}; }});"),
    ] {
        assert_accepted(&format!("func caller() {{ {body} }}"));
    }

    assert_accepted(&format!("func caller() -> Visit {{ return {QUIET}; }}"));
    assert_accepted(&format!("struct Defaulted {{ visit: Visit = {QUIET}; }}"));

    assert_accepted(&format!(
        "func defaulted(visit: Visit = {QUIET}) {{}} func caller() {{ defaulted(); }}"
    ));
}

#[test]
fn a_lambda_that_promises_too_little_does_not_fit_its_place() {
    for body in [
        format!("look({LOUD});"),
        format!("let visit: Look = {LOUD};"),
        format!("let visit: Look? = {LOUD};"),
        format!("let visits: [Look; 2] = [{QUIET}, {LOUD}];"),
        format!("let visit: Look = if flag() {{ yield {QUIET}; }} else {{ yield {LOUD}; }};"),
        format!("let slot = Slot<Look> {{ visit = {LOUD} }};"),
        format!("echo<Look>({LOUD});"),
    ] {
        assert_mismatch(&format!("func caller() {{ {body} }}"), LOUD);
    }
}

#[test]
fn a_lambda_with_another_signature_does_not_fit_its_place() {
    for lambda in [
        "lambda(pos other: &mut Node) {}",
        "lambda(node: &mut Node) {}",
        "lambda(pos node: &Node) {}",
        "lambda(pos node: &mut Node) -> i32 { return 1; }",
        "const lambda(pos node: &mut Node) {}",
        "async lambda(pos node: &mut Node) {}",
        "@abi(c) lambda(pos node: &mut Node) {}",
    ] {
        assert_mismatch(&format!("func caller() {{ let visit: Visit = {lambda}; }}"), lambda);
    }
}

#[test]
fn a_lambda_keeps_its_own_type_where_no_type_is_expected() {
    // Its own type keeps the promise, so a place that needs the promise takes the value.
    assert_accepted(&format!("func caller() {{ let visit = {QUIET}; look(visit); }}"));

    assert_accepted(&format!(
        "func caller() {{ let visits = [{QUIET}, {QUIET}]; look(visits[0]); }}"
    ));

    assert_accepted(&format!("func caller() {{ look(echo({QUIET})); }}"));

    // Another callable value doesn't take the type of its place.
    assert_mismatch(&format!("func caller() {{ let visit = {QUIET}; run(visit); }}"), "visit");
    assert_accepted(&format!("func caller() {{ let visit = {QUIET}; run(visit as Visit); }}"));

    assert_eq!(
        source_errors(&format!("{DECLARATIONS}func caller() {{ let visits = [{QUIET}, {LOUD}]; }}")),
        [(DiagnosticKind::CheckingDifferentValueTypes, LOUD.to_owned())]
    );
}

#[test]
fn a_called_lambda_keeps_its_own_type() {
    assert_accepted(
        r#"
        func caller() -> i64
        {
            let mut node: Node = { id = 1 };

            (lambda(pos node: &mut Node) writes() {})(&mut node);

            return lambda(pos value: i64) -> i64 { return value; }(1);
        }
        "#,
    );
}

#[test]
fn a_generic_call_reads_its_types_from_a_lambda() {
    for (body, valid) in [
        ("apply(value, visit = lambda(pos value: &mut Node) writes() {});", true),
        ("apply(value, visit = lambda(pos value: &mut i32) writes() {});", false),
        (
            "let id: i64 = map(&value, change = lambda(pos value: &Node) -> i64 executes(pure, total) { return 1; });",
            true,
        ),
        (
            "let id: i32 = map(&value, change = lambda(pos value: &Node) -> i64 { return 1; });",
            false,
        ),
        // Only the body of the lambda sees that its parameter is `mut`.
        (
            "let id: i64 = map(&value, change = lambda(pos mut value: &Node) -> i64 { return 1; });",
            true,
        ),
        // The parameter of the lambda decides the type of the literal.
        ("let id: i64 = apply(1, visit = lambda(pos value: &mut i64) writes() {});", true),
    ] {
        let source = format!("{DECLARATIONS}func caller(pos value: Node) {{ {body} }}");

        assert_eq!(source_errors(&source).is_empty(), valid, "{body}: {:?}", source_errors(&source));
    }
}

#[test]
fn an_overload_takes_a_lambda_that_differs_only_in_its_contract() {
    let overloads = r#"
        callable Count = func(pos value: i32);

        func on_node(pos visit: Visit) {}
        func on_optional(pos visit: Count?) {}
        func on_number(pos value: i32) {}
        overload on = { on_node, on_optional, on_number }

        func strict(pos visit: Look) {}
        func counts(pos value: i32) {}
        overload only = { strict, counts }
    "#;

    assert_accepted(&format!(
        "{overloads} func caller() {{ on({QUIET}); on(lambda(pos value: i32) executes(pure, total) {{}}); on(1); }}"
    ));

    // The contract doesn't select an arm, so the selected one reports it.
    assert_mismatch(&format!("{overloads} func caller() {{ only({LOUD}); }}"), LOUD);

    assert_eq!(
        source_errors(&format!(
            "{DECLARATIONS}{overloads} func caller() {{ on(lambda(pos value: bool) {{}}); }}"
        )),
        [(
            DiagnosticKind::CheckingIncompatibleCandidate,
            "on(lambda(pos value: bool) {})".to_owned()
        )]
    );
}
