//! The `with(...)` clauses of the types that declarations and bodies write.

use bray_diagnostics::{DiagnosticKind, SeverityKind};

use crate::test_support::compilation;

const TYPES: &str = "module app;
    trait Shown { func show(); }
    trait Has<T> {}
    trait Kind { type M; const C: u32; }
    struct Hidden { id: u32; }
    struct Set<T> with(T: Shown) {}
    struct Plain {}";

fn error_kinds(declarations: &str) -> Vec<DiagnosticKind> {
    compilation(&format!("{TYPES}\n{declarations}"))
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| diagnostic.kind())
        .collect()
}

/// Checks that a use of `Set<Hidden>` is one error, and none once `Hidden` meets the clause of `Set`.
fn assert_needs_clause(declarations: &str) {
    let shown = "impl HiddenShown = Hidden(Shown) { func show() {} }";

    assert_eq!(
        error_kinds(declarations),
        [DiagnosticKind::CheckingGenericTypeConstraintUnsatisfied],
        "{declarations}"
    );

    assert_eq!(error_kinds(&format!("{shown} {declarations}")), [], "{declarations}");
}

#[test]
fn a_declaration_needs_the_clauses_of_the_types_that_it_writes() {
    for declarations in [
        "func f(pos set: Set<Hidden>) {}",
        "struct Page { set: Set<Hidden>; }",
        "static SET: Set<Hidden>? = none;",
        "const SET: Set<Hidden>? = none;",
        "impl Plain { type M = Set<Hidden>; }",
        "impl Plain { const SET: Set<Hidden>? = none; }",
        "impl PlainKind = Plain(Kind) { type M = Set<Hidden>; const C: u32 = 1; }",
        "impl PlainHas = Plain(Has<Set<Hidden>>) {}",
        "impl SetHas = Set<Hidden>(Has<u32>) {}",
        "impl Set<Hidden> { func size() -> u32 { return 0; } }",
        "func f<T>(count: u32) with(T: Has<Set<Hidden>>) {}",
        "func f(pos sets: (Set<Hidden>, Set<Hidden>)) {}",
    ] {
        assert_needs_clause(declarations);
    }
}

#[test]
fn a_body_needs_the_clauses_of_the_types_that_it_applies() {
    let functions = "func count<T>() -> u32 { return 0; } func empty<T>(pos example: &T) -> Set<T>? { return none; }";

    for body in [
        "let set: Set<Hidden>? = none;",
        "let set = Set<Hidden> {};",
        "let size = count<Set<Hidden>>();",
        "let set = empty(&hidden);",
        "let set = empty<Hidden>(&hidden);",
    ] {
        assert_needs_clause(&format!("{functions} func f(pos hidden: Hidden) {{ {body} }}"));
    }
}
