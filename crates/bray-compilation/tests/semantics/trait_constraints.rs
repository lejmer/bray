//! Constraints that a trait states about the type that implements it.

use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = "module app;
    trait Named { func name() -> i32; }
    trait Source { type Item; }
    trait Shown with(Self: Named) { func show() -> i32 { return self.name(); } func own() -> i32 { return 1; } }
    trait Paired<T> with(Self: Holds<T>) {}
    trait Holds<T> {}
    trait Copied with(Self: Copyable) { func again() -> i32 { return 1; } }
    trait Flags with(Self: Source, Self(Source).Item == bool) {}
    trait Moved with(transferable<Self>()) {}
    struct Plain {}
    struct Wrap<T> { value: T; }
    struct Owner { value: box i32; }
    ";

/// Checks the errors of some declarations, with the source that each one is about.
#[track_caller]
fn assert_errors(source: &str, expected: &[(DiagnosticKind, &str)]) {
    let expected = expected
        .iter()
        .map(|(kind, text)| (*kind, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&format!("{DECLARATIONS}{source}")), expected, "{source}");
}

#[test]
fn an_implementing_type_meets_the_constraints_on_self() {
    let named = "impl Plain(Named) { func name() -> i32 { return 1; } }";

    for source in [
        &format!("{named} impl Plain(Shown) {{}}"),
        "impl Plain(Holds<i32>) {} impl Plain(Paired<i32>) {}",
        "impl i32(Copied) {}",
        "impl Plain(Source) { type Item = bool; } impl Plain(Flags) {}",
        "impl Plain(Moved) {}",
        "impl Wrap<T>(Holds<T>) with(T: Copyable) {} impl Wrap<T>(Paired<T>) with(T: Copyable) {}",
        "impl Wrap<T>(Paired<T>) with(Wrap<T>: Holds<T>) {}",
        "impl Wrap<T>(Moved) with(transferable<T>()) {}",
    ] {
        assert_errors(source, &[]);
    }
}

#[test]
fn an_implementation_replaces_a_default_member_with_a_constraint_on_self() {
    let declarations = "trait Counted<T> {
            func count() -> i32 with(Self: Counted<T>) { return 0; }
            func first() -> i32 with(Self: Source, Self(Source).Item == T) { return 0; }
        }
        impl Wrap<T>(Source) { type Item = T; } ";

    let implementation = |count: &str| {
        format!(
            "{declarations} impl Wrap<T>(Counted<T>) {{
                func count() -> i32 with({count}) {{ return 1; }}
                func first() -> i32 with(Self: Source, Self(Source).Item == T) {{ return 1; }}
            }}"
        )
    };

    assert_errors(&implementation("Self: Counted<T>"), &[]);
    assert_errors(&implementation("Wrap<T>: Counted<T>"), &[]);

    let source = implementation("Self: Holds<T>");

    let kinds = source_errors(&format!("{DECLARATIONS}{source}"))
        .into_iter()
        .map(|(kind, _)| kind)
        .collect::<Vec<_>>();

    assert_eq!(kinds, [DiagnosticKind::CheckingIncompatibleTraitFulfillment]);
}

#[test]
fn an_implementing_type_that_misses_a_constraint_on_self_is_rejected() {
    let unmet = DiagnosticKind::CheckingTraitConstraintUnsatisfied;
    let condition = DiagnosticKind::CheckingTypeConditionNotSatisfied;

    for (other, implementation, kind) in [
        ("", "impl Plain(Shown) {}", unmet),
        ("impl Plain(Holds<bool>) {} ", "impl Plain(Paired<i32>) {}", unmet),
        ("", "impl Owner(Copied) {}", unmet),
        ("impl Plain(Source) { type Item = i32; } ", "impl Plain(Flags) {}", unmet),
        // The other implementation needs a type parameter that is copyable.
        (
            "impl Wrap<T>(Holds<T>) with(T: Copyable) {} ",
            "impl Wrap<T>(Paired<T>) {}",
            unmet,
        ),
        ("", "impl Wrap<T>(Moved) {}", condition),
    ] {
        assert_errors(&format!("{other}{implementation}"), &[(kind, implementation)]);
    }

    assert_goal_state_diagnostic_kind(
        compilation(&format!("{DECLARATIONS}impl Plain(Shown) {{}}")).check_diagnostics(),
        DiagnosticKind::CheckingTraitConstraintUnsatisfied,
    );
}

#[test]
fn naming_a_trait_does_not_prove_its_constraints_on_self() {
    for source in [
        "func through(pos value: &view Shown) -> i32 { return value.show(); }",
        "func through(pos value: &view Paired<i32>) {}",
        "func through(pos value: &view Copied) {}",
        "func generic<S>(pos value: &S) -> i32 with(S: Shown) { return value.show(); }",
        "func generic<S, T>(pos value: &S) with(S: Paired<T>) {}",
        "struct Holder { value: box view Shown; }",
    ] {
        assert_errors(source, &[]);
    }
}
