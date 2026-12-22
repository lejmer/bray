//! Programs that don't work yet. Each one gets the errors that say what is wrong, and never stops the compiler.

use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = r"
    module app;

    struct Item { id: i32; }

    struct Sized<const N: usize> { value: i32; }

    union Color { Red; }

    trait Capacity
    {
        const VALUE: usize;
        const VALUES: [i32; VALUE] = [7; VALUE];
    }

    trait Shown { func show(); }

    const func capacity<T>() -> usize with(T: Capacity) { return T(Capacity).VALUE; }
";

/// Checks the kind of each error and the text that it points at. A syntax error has no text.
fn assert_errors(declarations: &str, expected: &[(DiagnosticKind, &str)]) {
    let source = format!("{DECLARATIONS}{declarations}");

    let expected = expected
        .iter()
        .map(|(kind, text)| (*kind, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&source), expected, "{declarations}");
}

#[test]
fn a_type_a_trait_or_a_module_is_not_a_value() {
    let wrong_kind = DiagnosticKind::BindingWrongNameKind;

    for (declarations, name) in [
        ("func f() -> i32 { return Item; }", "Item"),
        ("func f() { let value = Color; }", "Color"),
        ("func f() { let value = app.Item; }", "app.Item"),
        ("func f() { let value = app; }", "app"),
        ("func f() { let value = 1..Item; }", "Item"),
        ("func f() { let value = &Shown; }", "Shown"),
        ("func f<T>(pos value: T) { let other = (T, 1); }", "T"),
        ("func f(mut pos value: Item) { value = Item; }", "Item"),
        ("func f(pos value: i32) {} func g() { f(Item); }", "Item"),
        ("const N: i32 = Item + 1;", "Item"),
        ("static N: i32 = Item;", "Item"),
    ] {
        assert_errors(declarations, &[(wrong_kind, name)]);
    }

    assert_errors(
        r"
            func f() -> Color { return Color.Red; }

            func g() -> app.Item { return app.Item { id = 1 }; }

            func h<T>() -> usize with(T: Capacity) { return T(Capacity).VALUE; }
        ",
        &[],
    );

    assert_goal_state_diagnostic_kind(
        compilation("module app; struct Item {} func f() -> i32 { return Item; }").check_diagnostics(),
        DiagnosticKind::BindingWrongNameKind,
    );
}

#[test]
fn a_member_that_a_value_does_not_have_is_reported() {
    for (parameter, member) in [
        ("(i32, bool)", "value.2"),
        ("(i32, bool)", "value.99999999999999999999"),
        ("(i32, bool)", "value.first"),
        ("&(i32, bool)", "value.2"),
        ("Item", "value.0"),
        ("Item", "value.name"),
        ("i32", "value.0"),
        ("T", "value.0"),
        ("func()", "value.0"),
    ] {
        assert_errors(
            &format!("func f<T>(pos value: {parameter}) {{ let member = {member}; }}"),
            &[(DiagnosticKind::CheckingNoApplicableCandidate, member)],
        );
    }

    assert_errors("func f(pos value: (i32, bool)) -> bool { return value.1; }", &[]);

    assert_goal_state_diagnostic_kind(
        compilation("module app; func f(pos value: (i32, bool)) -> i32 { return value.2; }").check_diagnostics(),
        DiagnosticKind::CheckingNoApplicableCandidate,
    );
}

#[test]
fn a_constant_that_needs_broken_code_gets_only_the_error_of_that_code() {
    let unresolved = (DiagnosticKind::BindingUnresolvedName, "Missing");

    let missing_constant = (
        DiagnosticKind::CheckingMissingTraitFulfillment,
        "impl ItemCapacity = Item(Capacity) {}",
    );

    for (declarations, error) in [
        ("const N: Missing = 1;", unresolved),
        ("const N: Missing = [7; 3];", unresolved),
        ("const M: Missing = 1; const N: i32 = M + 1;", unresolved),
        (
            "const func count<const N: Missing>() -> usize { return 1; } const N: usize = count<3>();",
            unresolved,
        ),
        ("func f(pos value: i64) -> i32 { return value as Missing; }", unresolved),
        (
            "impl ItemCapacity = Item(Capacity) {} const N: usize = capacity<Item>();",
            missing_constant,
        ),
        (
            "impl ItemCapacity = Item(Capacity) {} func f() -> usize { return Item(Capacity).VALUES.length(); }",
            missing_constant,
        ),
        (
            "impl ItemCapacity = Item(Capacity) { const VALUE: i32 = 3; } const N: usize = capacity<Item>();",
            (DiagnosticKind::CheckingIncompatibleTraitFulfillment, "const VALUE: i32 = 3;"),
        ),
    ] {
        assert_errors(declarations, &[error]);
    }

    assert_errors(
        r"
            impl ItemCapacity = Item(Capacity) { const VALUE: usize = 3; }

            const N: [i32; 3] = Item(Capacity).VALUES;
        ",
        &[],
    );
}
