//! The `with(...)` clauses of the types that declarations and bodies write.

use bray_diagnostics::{DiagnosticKind, SeverityKind};

use super::support::fixtures::source_errors;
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
    let functions = "func count<T>() -> u32 { return 0; }
        func empty<T>(pos example: &T) -> Set<T>? with(T: Shown) { return none; }";

    for body in [
        "let set: Set<Hidden>? = none;",
        "let set = Set<Hidden> {};",
        "let size = count<Set<Hidden>>();",
    ] {
        assert_needs_clause(&format!("{functions} func f(pos hidden: Hidden) {{ {body} }}"));
    }

    // The function states what its result type needs, so a call that doesn't meet it is the only error.
    for body in [
        "let set = empty(&hidden);",
        "let set = empty<Hidden>(&hidden);",
    ] {
        assert_eq!(
            error_kinds(&format!("{functions} func f(pos hidden: Hidden) {{ {body} }}")),
            [DiagnosticKind::CheckingNoApplicableCandidate],
            "{body}"
        );
    }
}

const OPEN_TYPES: &str = "module app;
    predicate small(value: u32) = value < 10;
    trait Shown { func show() -> u32; }
    struct Set<T> with(T: Shown) { value: T; }
    struct Few<T, const N: u32> with(small(N)) { value: T; }
    struct Fewer<T, const N: u32> with(N < 10) { value: T; }
    struct Chosen<T, const N: u32> with(if N > 3 { yield true; } else { yield N == 1; }) { value: T; }
    struct FewShown<T, const N: u32> with(T: Shown, small(N)) { value: T; }
    func few_shown<T, const N: u32>() with(T: Shown, small(N)) {}";

fn open_type_errors(declarations: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&format!("{OPEN_TYPES}\n{declarations}"))
}

/// Checks that each declaration is right as it is written.
fn assert_open_types_allowed(declarations: &[&str]) {
    for declaration in declarations {
        assert_eq!(open_type_errors(declaration), [], "{declaration}");
    }
}

/// Checks that each declaration has one error, about the type at the given text.
fn assert_open_types_rejected(declarations: &[(&str, &str)]) {
    for (declaration, text) in declarations {
        assert_eq!(
            open_type_errors(declaration),
            [(DiagnosticKind::CheckingGenericTypeConstraintUnsatisfied, (*text).to_owned())],
            "{declaration}"
        );
    }
}

#[test]
fn an_argument_that_stands_for_any_type_has_to_meet_the_clause() {
    assert_open_types_rejected(&[
        ("func f<T>(pos set: &Set<T>) {}", "pos set: &Set<T>"),
        ("struct Page<T> { set: Set<T>; }", "set: Set<T>;"),
        ("func f<const N: u32>(pos few: &Few<u32, N>) {}", "pos few: &Few<u32, N>"),
        (
            "func f<T>(pos value: T) with(disposable<T>()) { let few = Few<T, 15> { value = value }; }",
            "Few<T, 15>",
        ),
        (
            "trait Boxes<U> with(U: Shown) {} struct Plain<T> { value: T; } impl PlainBoxes = Plain<T>(Boxes<T>) {}",
            "impl PlainBoxes = Plain<T>(Boxes<T>) {}",
        ),
    ]);

    assert_open_types_allowed(&[
        "func f<T>(pos set: &Set<T>) with(T: Shown) {}",
        "struct Page<T> with(T: Shown) { set: Set<T>; }",
        "func f<const N: u32>(pos few: &Few<u32, N>) with(small(N)) {}",
        "trait Wraps { func wrap(pos other: &Wrapped<Self>); } struct Wrapped<T> with(T: Wraps) { value: T; }",
    ]);
}

#[test]
fn known_arguments_decide_a_predicate_whatever_the_others_are() {
    assert_open_types_allowed(&[
        "func f<T>(pos few: &Few<T, 3>) {}",
        "func f<T>(pos few: &Fewer<T, 3>) {}",
        "func f<T>(pos chosen: &Chosen<T, 1>, pos other: &Chosen<T, 7>) {}",
        "func f<T>(pos few: &FewShown<T, 3>) with(T: Shown) {}",
        "func f<T>() with(T: Shown) { few_shown<T, 3>(); }",
    ]);

    assert_open_types_rejected(&[
        ("func f<T>(pos few: &Few<T, 15>) {}", "pos few: &Few<T, 15>"),
        ("func f<T>(pos few: &Fewer<T, 15>) {}", "pos few: &Fewer<T, 15>"),
        ("func f<T>(pos chosen: &Chosen<T, 2>) {}", "pos chosen: &Chosen<T, 2>"),
        (
            "func f<T>(pos few: &FewShown<T, 15>) with(T: Shown) {}",
            "pos few: &FewShown<T, 15>",
        ),
        (
            "impl Few<T, 15> { func odd() -> u32 { return 1; } }",
            "impl Few<T, 15> { func odd() -> u32 { return 1; } }",
        ),
    ]);

    assert_eq!(
        open_type_errors("func f<T>() with(T: Shown) { few_shown<T, 15>(); }"),
        [(DiagnosticKind::CheckingNoApplicableCandidate, "few_shown<T, 15>()".to_owned())]
    );
}

#[test]
fn an_implementation_can_rely_on_the_clause_of_its_type() {
    assert_open_types_allowed(&[
        "impl Set<T> { func inner() -> u32 { return self.value.show(); } }",
        "impl Set<T> { func other(pos set: &Set<T>) -> u32 { return set.value.show(); } }",
        "impl SetShown = Set<T>(Shown) { func show() -> u32 { return self.value.show(); } }",
        "impl Few<T, N> { func other(pos few: &Few<u32, N>) -> u32 { return N; } }",
        "impl FewShown<T, N> { func other() { few_shown<T, N>(); } }",
        "struct Owner<T> with(disposable<T>()) { value: T; } impl Owner<T> { func drop_it(pos value: T) {} }",
        "struct Copies<T> with(T: Copyable) { value: T; } impl Copies<T> { func get() -> T { return self.value; } }",
        "struct Plain<T> { value: T; } impl Plain<Set<T>> { func inner() -> u32 { return self.value.value.show(); } }",
    ]);

    assert_eq!(
        open_type_errors(
            "struct Plain<T> { value: T; } impl Plain<T> { func inner() -> u32 { return self.value.show(); } }"
        ),
        [(DiagnosticKind::BindingUnresolvedName, "self.value.show".to_owned())]
    );
}

#[test]
fn a_clause_can_use_a_member_of_its_own_type() {
    assert_open_types_allowed(&["struct Loop<const N: u32> with(N == Loop<1>.SIZE) {}
        impl Loop<N> { const SIZE: u32 = 1; func same(pos other: &Loop<N>) -> u32 { return N; } }"]);
}

#[test]
fn a_view_does_not_have_to_meet_what_a_trait_asks_of_its_implementations() {
    let declarations = "trait Kept<U> with(U: Shown, transferable<Self>()) { func kept() -> u32; }";

    assert_open_types_allowed(&[&format!(
        "{declarations} func f<T>(pos kept: &view Kept<T>) with(T: Shown) {{}}"
    )]);

    assert_open_types_rejected(&[(
        &format!("{declarations} func f<T>(pos kept: &view Kept<T>) {{}}"),
        "pos kept: &view Kept<T>",
    )]);
}

#[test]
fn a_predicate_that_always_fails_is_one_error_where_it_is_written() {
    let predicate = "func plain(pos value: u32) -> bool { return value < 10; }
        predicate broken(value: u32) = plain(value);
        predicate nested(value: u32) = broken(value) && value < 3;";

    for uses in [
        "",
        "func f<const N: u32>() with(broken(N)) {} func g() { f<3>(); }",
        "func f<const N: u32>() with(nested(N)) {} func g() { f<3>(); f<4>(); }",
        "struct Held<const N: u32> with(broken(N)) {} func g(pos held: &Held<3>) {}",
        "struct Held<T, const N: u32> with(broken(N)) { value: T; } func g<T>(pos held: &Held<T, 3>) {}",
    ] {
        assert_eq!(
            open_type_errors(&format!("{predicate} {uses}")),
            [(DiagnosticKind::CheckingInvalidConstantExpression, "plain(value)".to_owned())],
            "{uses}"
        );
    }
}
