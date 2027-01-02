use bray_diagnostics::{DiagnosticKind, SeverityKind};

use crate::test_support::compilation;

/// Returns the kind of each error in a module with `declarations`, and the source of its labels.
fn errors(declarations: &str) -> Vec<(DiagnosticKind, Vec<String>)> {
    let source = format!("module app; {declarations}");

    let compilation = compilation(&source);

    compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            if diagnostic.kind() == DiagnosticKind::CheckingContractAssertionUnderTotal {
                bray_testing::assert_goal_state_diagnostic(diagnostic);
            }

            let labels = diagnostic.labels().iter().map(|label| {
                compilation
                    .text_span(label.span())
                    .range()
                    .slice_str(&source)
                    .expect("a label lies in the source")
                    .to_owned()
            });

            (diagnostic.kind(), labels.collect())
        })
        .collect()
}

/// Checks that the only error is the assertion, under a `promise` that the declaration never panics.
fn assert_rejected(declarations: &str, assertion: &str, promise: &str) {
    assert_eq!(
        errors(declarations),
        [(
            DiagnosticKind::CheckingContractAssertionUnderTotal,
            vec![assertion.to_owned(), promise.to_owned()]
        )],
        "{declarations}"
    );
}

#[test]
fn a_declaration_that_never_panics_cannot_assert_a_postcondition() {
    let source =
        "module app; const func unchanged(pos value: i32) -> i32 ensures(assert(result > 0)) { return value; }";

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation(source).check_diagnostics(),
        DiagnosticKind::CheckingContractAssertionUnderTotal,
    );

    for (declaration, promise) in [
        (
            "const func unchanged(pos value: i32) -> i32 ensures(assert(result > 0)) { return value; }",
            "const",
        ),
        (
            "func unchanged(pos value: i32) -> i32 executes(total) ensures(assert(result > 0)) { return value; }",
            "total",
        ),
        (
            "struct Cell { value: i32; func read() -> i32 executes(pure, total) ensures(assert(result > 0)) { return self.value; } }",
            "total",
        ),
        (
            "trait Read { func read() -> i32 executes(total) ensures(assert(result > 0)); }",
            "total",
        ),
        (
            "const VALUE: i32 = (const lambda(pos value: i32) -> i32 ensures(assert(result > 0)) { return value; })(1);",
            "const",
        ),
        (
            "func caller() { let positive = lambda(pos value: i32) -> i32 executes(total) ensures(assert(result > 0)) { return value; }; }",
            "total",
        ),
        (
            "func caller(run: func(pos value: i32) -> i32 executes(total) ensures(assert(result > 0))) {}",
            "total",
        ),
    ] {
        assert_rejected(declaration, "assert(result > 0)", promise);
    }
}

#[test]
fn the_body_is_not_reported_again_when_it_proves_nothing() {
    assert_rejected(
        r#"const func unchanged(pos value: i32) -> i32 ensures(assert(result > 0, "positive")) { return value; }
        const VALUE: i32 = unchanged(0);"#,
        r#"assert(result > 0, "positive")"#,
        "const",
    );
}

#[test]
fn a_guarded_promise_rejects_the_assertions_it_always_covers() {
    let rejected = |contract: &str| {
        assert_rejected(
            &format!("func unchanged(pos value: i32) -> i32 {contract} {{ return value; }}"),
            "assert(result > 0)",
            "total",
        );
    };

    rejected("executes(total) when(value > 5) { ensures(assert(result > 0)) }");
    rejected("when(value > 5) { executes(total) ensures(assert(result > 0)) }");
    rejected("when(value > 5) { executes(total) when(value < 10) { ensures(assert(result > 0)) } }");
}

#[test]
fn an_assertion_outside_a_guarded_promise_holds_where_both_apply() {
    let check = |contract: &str| {
        errors(&format!("func unchanged(pos value: i32) -> i32 {contract} {{ return value; }}"))
            .into_iter()
            .map(|(kind, _)| kind)
            .collect::<Vec<_>>()
    };

    for contract in [
        "ensures(assert(result > 0))",
        "executes(pure) ensures(assert(result > 0))",
        "when(value > 5) { executes(total) } ensures(assert(result > 0))",
        "when(value > 5) { executes(total) } when(value < 10) { ensures(assert(result > 0)) }",
        "when(value > 5) { when(value < 10) { executes(total) } ensures(assert(result > 0)) }",
    ] {
        assert_eq!(check(contract), [], "{contract}");
    }

    assert_eq!(
        check("when(value >= 0) { executes(total) } when(value < 10) { ensures(assert(result > 0)) }"),
        [DiagnosticKind::CheckingExecutionGuaranteeNotProven]
    );
}

#[test]
fn requirements_and_bodies_of_total_declarations_can_assert() {
    for declaration in [
        r#"const func unchanged(pos value: i32) -> i32 requires(assert(value > 0, "positive")) ensures(result > 0) { return value; }"#,
        "func unchanged(pos value: i32) -> i32 requires(value > 0) executes(total) { assert(value > 0); return value; }",
        "func next(pos value: u32) -> u32 requires(value < 1000) ensures(result > value) executes(total) { return value + 1; }",
    ] {
        assert_eq!(errors(declaration), [], "{declaration}");
    }
}

#[test]
fn an_implementation_can_assert_more_than_its_trait_unless_the_trait_promises_total() {
    // The check runs before the body, so the promise of the member itself covers it.
    for (modifier, promise, expected) in [
        ("", "", vec![]),
        ("", "executes(total)", vec![DiagnosticKind::CheckingExecutionGuaranteeNotProven]),
        ("", "requires(n < 3) executes(total)", vec![]),
        // Each call of a `const` member ends normally too.
        ("const", "", vec![DiagnosticKind::CheckingExecutionGuaranteeNotProven]),
        ("const", "requires(n < 3)", vec![]),
        ("const", "requires(assert(n < 3))", vec![]),
    ] {
        let declarations = format!(
            r#"
            trait Source {{ {modifier} func at(pos n: i32) -> i32 {promise}; }}

            struct Table {{}}

            impl Table(Source)
            {{
                {modifier} func at(pos n: i32) -> i32
                    requires(assert(n < 3))
                    ensures(result < 3)
                    executes(total)
                {{
                    return n;
                }}
            }}
            "#
        );

        let kinds = errors(&declarations).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>();

        assert_eq!(kinds, expected, "{modifier} {promise}");
    }
}
