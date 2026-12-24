//! A unary operator before `trusted`, `try`, `await` or `catch` also applies to a binary operation after the keyword.

use bray_compilation::Compilation;
use bray_diagnostics::{DiagnosticBag, DiagnosticKind, DiagnosticSuggestion};
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const DECLARATIONS: &str = "
    trusted module app;

    func first() -> bool { return true; }
    func second() -> bool { return true; }
    func number() -> i32 { return 1; }
    func tried() -> Result<bool, i32> { return Ok(true); }
    async func awaited() -> bool { return true; }
";

fn source_of(body: &str) -> String {
    format!("{DECLARATIONS} async func example() -> Result<unit, i32> {{ {body} return Ok(unit); }}")
}

/// Returns the source after the edits of one suggestion.
fn corrected(compilation: &Compilation, source: &str, suggestion: &DiagnosticSuggestion) -> String {
    let mut corrected = source.to_owned();

    for edit in suggestion.edits().iter().rev() {
        let range = compilation
            .text_span(edit.span())
            .range()
            .to_usize_range()
            .expect("a source fits in memory");

        corrected.replace_range(range, edit.replacement());
    }

    corrected
}

#[test]
fn a_unary_operator_that_covers_an_operation_behind_a_keyword_gives_a_warning() {
    for (expression, limited, grouped) in [
        (
            "!trusted first() || second()",
            "!(trusted first()) || second()",
            "!trusted (first() || second())",
        ),
        (
            "!trusted first() && second()",
            "!(trusted first()) && second()",
            "!trusted (first() && second())",
        ),
        (
            "!trusted first() == second()",
            "!(trusted first()) == second()",
            "!trusted (first() == second())",
        ),
        (
            "!trusted first() || second() || first()",
            "!(trusted first()) || second() || first()",
            "!trusted (first() || second() || first())",
        ),
        (
            "!await awaited() || second()",
            "!(await awaited()) || second()",
            "!await (awaited() || second())",
        ),
        (
            "!try tried() || second()",
            "!(try tried()) || second()",
            "!try (tried() || second())",
        ),
        (
            "!trusted await awaited() || second()",
            "!(trusted await awaited()) || second()",
            "!trusted await (awaited() || second())",
        ),
        ("-trusted number() + 1", "-(trusted number()) + 1", "-trusted (number() + 1)"),
        (
            "!catch first() || second()",
            "!(catch first()) || second()",
            "!catch (first() || second())",
        ),
    ] {
        let source = source_of(&format!("let value = {expression};"));
        let compilation = compilation(&source);

        let warnings = compilation
            .check_diagnostics()
            .by_kind(DiagnosticKind::BindingUnaryOperatorCoversOperation)
            .cloned()
            .collect::<DiagnosticBag>();

        assert_eq!(
            warnings.iter().count(),
            1,
            "{expression}: {:?}",
            compilation.check_diagnostics()
        );

        assert_goal_state_diagnostic_kind(&warnings, DiagnosticKind::BindingUnaryOperatorCoversOperation);

        let suggestions = warnings.iter().next().expect("there is a warning").suggestions();

        assert_eq!(
            corrected(&compilation, &source, &suggestions[0]),
            source.replace(expression, limited)
        );

        assert_eq!(
            corrected(&compilation, &source, &suggestions[1]),
            source.replace(expression, grouped)
        );
    }
}

#[test]
fn parentheses_or_no_operation_give_no_warning() {
    for expression in [
        "!(trusted first()) || second()",
        "!trusted (first() || second())",
        "!trusted first()",
        "second() || trusted first() || second()",
        "!second() || trusted first()",
        "!(try tried()) || second()",
        "trusted !first() || second()",
    ] {
        let compilation = compilation(&source_of(&format!("let value = {expression};")));

        let warnings = compilation
            .check_diagnostics()
            .by_kind(DiagnosticKind::BindingUnaryOperatorCoversOperation)
            .count();

        assert_eq!(warnings, 0, "{expression}");
    }
}
