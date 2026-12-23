use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_outcome;

use super::test_support::compilation;

const DECLARATIONS: &str = r#"
    module app;

    struct Point { mut left: i32; mut right: i32; }

    impl Point { func add(pos other: i32) -> i32 { return self.left + other; } }

    func flag() -> bool { return true; }
    func small(pos value: i32) {}
    func lent(pos value: &Point) {}
    func maybe(pos value: i32?) {}
    func run(pos code: func()) {}
    func echo<T>(pos value: T) -> T with(disposable<T>()) { return value; }
    func pair<T>(pos first: T, pos second: T) with(disposable<T>()) {}

    func first(pos value: i32, pos other: bool) {}
    func second(pos value: bool, pos other: i32) {}

    overload pick = { first, second }
"#;

fn assert_outcome(body: &str, expected: Option<DiagnosticKind>) {
    let source = format!("{DECLARATIONS}{body}");

    assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
}

#[test]
fn an_argument_that_never_returns_fits_every_parameter() {
    for body in [
        "small(panic(\"stop\"));",
        "small(return);",
        "small(loop {});",
        "small(if flag() { yield panic(\"stop\"); } else { yield panic(\"never\"); });",
        "small(if flag() { yield 1; } else { yield panic(\"stop\"); });",
        "lent(panic(\"stop\"));",
        "maybe(panic(\"stop\"));",
        "run(panic(\"stop\"));",
        "pair(1 as u8, panic(\"stop\"));",
        "pair(panic(\"stop\"), 1 as u8);",
        "pair(1, panic(\"stop\"));",
        "pair(true, panic(\"stop\"));",
        "pair(flag(), panic(\"stop\"));",
        "pair(panic(\"stop\"), panic(\"never\"));",
        "let point: Point = { left = panic(\"stop\"), right = 1 };",
        "let point = Point { left = 1, right = panic(\"stop\") };",
        "let point: Point = { left = 1, right = 2 }; _ = point.add(panic(\"stop\"));",
        "let value: i32 = echo(panic(\"stop\"));",
        "pick(panic(\"stop\"), 1);",
        "pick(1, panic(\"stop\"));",
    ] {
        assert_outcome(&format!("func example() {{ {body} }}"), None);
    }
}

#[test]
fn an_argument_that_never_returns_rules_out_no_overload() {
    assert_outcome(
        "func example() { pick(panic(\"stop\"), panic(\"never\")); }",
        Some(DiagnosticKind::CheckingAmbiguousCandidate),
    );

    assert_outcome(
        "func example() { pick(panic(\"stop\"), \"text\"); }",
        Some(DiagnosticKind::CheckingIncompatibleCandidate),
    );
}

#[test]
fn the_other_arguments_still_have_to_fit() {
    assert_outcome(
        "func example() { pair(panic(\"stop\"), true); first(panic(\"stop\"), 1); }",
        Some(DiagnosticKind::CheckingIncompatibleExpressionType),
    );
}
