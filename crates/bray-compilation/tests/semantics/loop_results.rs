use bray_diagnostics::DiagnosticKind;
use bray_testing::{assert_goal_state_diagnostic_kind, assert_goal_state_diagnostic_outcome};

use crate::test_support::compilation;

const ENDLESS: &str = "
    module app;

    struct Ones { }

    impl Ones(Iterator)
    {
        type Element = usize;

        const mut func next() -> usize executes(pure, total) { return 1; }
    }

    struct Source { }

    impl Source(Iterable)
    {
        type Element = usize;
        type Cursor = Ones;

        const consume func iterate() -> Ones { return { }; }
    }
";

#[test]
fn a_loop_with_a_value_needs_no_else_body_when_only_a_break_ends_it() {
    for body in [
        "return while true { break 5; };",
        "return while count > 0 { break count; };",
        "let source: Source = { }; return for one in move source { if count > 1 { break one; } count = 5; };",
    ] {
        let source = format!(
            "{ENDLESS} func first(pos start: usize) -> usize requires(start > 0) {{ let mut count = start; {body} }}"
        );

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
    }
}

#[test]
fn a_loop_with_a_value_needs_an_else_body_when_it_can_end_without_a_break() {
    for body in [
        "return while count > 0 { break count; };",
        "return for index in 0..count { break index; };",
        "return for index in 0..count { if index == 3 { break index; } };",
    ] {
        let source = format!("module app; func first(pos count: usize) -> usize {{ {body} }}");

        assert_goal_state_diagnostic_kind(
            compilation(&source).check_diagnostics(),
            DiagnosticKind::CheckingElseBodyRequired,
        );
    }
}

#[test]
fn a_loop_over_a_cursor_that_always_has_an_element_only_ends_from_within() {
    let first = "const func first() -> usize { let source: Source = { }; for one in move source { return one; } }";
    let source = format!("{ENDLESS} {first} func main() {{ let filled: [u8; first()] = [5]; }}");

    assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);

    let source = format!("{ENDLESS} {first}").replace("-> usize executes", "-> usize? executes");

    assert_goal_state_diagnostic_kind(
        compilation(&source).check_diagnostics(),
        DiagnosticKind::CheckingCallableResultRequired,
    );
}
