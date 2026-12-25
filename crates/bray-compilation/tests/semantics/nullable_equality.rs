//! What `==` says about nullable values and strings in conditions.

use bray_diagnostics::DiagnosticKind;

use crate::test_support::compilation;

/// Asserts that every one of the declarations has no error.
fn assert_accepted(declarations: &str) {
    let compilation = compilation(&format!("module app; {declarations}"));

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{declarations}: {:?}",
        compilation.check_diagnostics()
    );
}

/// Asserts that the declarations have as many errors as `count`, all of one kind.
fn assert_rejected(declarations: &str, kind: DiagnosticKind, count: usize) {
    let compilation = compilation(&format!("module app; {declarations}"));
    let diagnostics = compilation.check_diagnostics();

    assert_eq!(diagnostics.by_kind(kind).count(), count, "{declarations}: {diagnostics:?}");
    assert_eq!(diagnostics.iter().count(), count, "{declarations}: {diagnostics:?}");
}

#[test]
fn a_nullable_result_can_be_compared_with_a_value() {
    assert_accepted(
        "
        func literal() -> usize? ensures(result == 1) { return 1; }
        func parameter(pos value: usize) -> usize? ensures(result == value) { return value; }
        func character(pos value: char) -> char? ensures(result == value) { return value; }
        func different() -> usize? ensures(result != 1) { return 2; }
        func nothing(pos value: usize) -> usize? ensures(result != value) { return none; }
        func nested(pos value: usize?) -> usize?? ensures(result == value) { return value; }
        ",
    );

    assert_rejected(
        "
        func literal() -> usize? ensures(result == 1) { return 2; }
        func nothing() -> usize? ensures(result == 1) { return none; }
        func parameter(pos value: usize) -> usize? ensures(result == value) { return 1; }
        func different(pos value: usize) -> usize? ensures(result != 1) { return value; }
        ",
        DiagnosticKind::CheckingPostconditionNotProven,
        4,
    );
}

#[test]
fn two_nullable_values_can_be_compared() {
    assert_accepted(
        "
        func same(pos value: usize?) -> usize? ensures(result == value) { return value; }
        func rebuilt(pos value: usize?) -> usize? ensures(result == value)
        {
            if let ?number = value { return number; }
            return none;
        }
        ",
    );

    assert_rejected(
        "func other(pos value: usize?) -> usize? ensures(result == value) { return none; }",
        DiagnosticKind::CheckingPostconditionNotProven,
        1,
    );
}

#[test]
fn a_caller_and_a_branch_can_use_an_equality_of_nullable_values() {
    assert_accepted(
        "
        func one() -> usize? ensures(result == 1) { return 1; }
        func needs_one(pos value: usize?) requires(value == 1) {}
        func needs(pos value: usize) requires(value == 1) {}
        func pass() { needs_one(one()); needs_one(1); }
        func look() { if let ?number = one() { needs(number); } }
        func test(pos value: usize?) { if value == 1 { needs_one(value); } }
        func leave(pos value: usize?) { if value != 1 { return; } needs_one(value); }
        func pair(pos left: usize?, pos right: usize?) requires(right == 1) { if left == right { needs_one(left); } }
        ",
    );
}

#[test]
fn real_numbers_in_nullable_values_can_not_replace_each_other() {
    assert_rejected(
        "
        func needs(pos value: r64?) requires(value matches ?1.0) {}
        func other(pos left: r64?, pos right: r64?) requires(right matches ?1.0) { if left == right { needs(left); } }
        ",
        DiagnosticKind::CheckingRequirementNotProven,
        1,
    );
}

#[test]
fn strings_can_be_compared_in_a_branch() {
    assert_accepted(
        "
        func needs_ready(pos value: &string) requires(value.* == \"ready\") {}
        func test(pos value: &string) { if value.* == \"ready\" { needs_ready(value); } }
        func leave(pos value: &string) { if \"ready\" != value.* { return; } needs_ready(value); }
        func borrowed(pos value: &string) { if value == \"ready\" { needs_ready(value); } }
        func owned(pos value: string) { if value == \"ready\" { needs_ready(&value); } }
        func field(pos value: &Name) { if value.text == \"ready\" { needs_ready(&value.text); } }
        struct Name { text: string; }
        ",
    );

    assert_rejected(
        "
        func needs_ready(pos value: &string) requires(value.* == \"ready\") {}
        func other(pos value: &string) { if value.* == \"later\" { needs_ready(value); } }
        func changed(pos value: &mut string)
        {
            if value.* == \"ready\" { value.* = \"later\"; needs_ready(&value.*); }
        }
        ",
        DiagnosticKind::CheckingRequirementNotProven,
        2,
    );
}
