//! What a trait member promises in a `when(...)` group with a static guard, for its implementations and its callers.

use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

const DECLARATIONS: &str = r#"
    module app;

    struct Item { mut id: i32; }
    struct Heavy {}
    struct Provider {}

    trait Indexer<T>
    {
        func at(pos value: &T) -> usize
            when(T: Copyable) { executes(total) ensures(result < 3) };
    }

    trait Chooser<T>
    {
        func choose(pos seen: &T, pos left: &Item, pos right: &Item) -> &Item
            when(T: Copyable) { borrows(left) };
    }
"#;

fn assert_valid(source: &str) {
    let application = compilation(&format!("{DECLARATIONS}{source}"));
    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
}

fn assert_rejected(source: &str, kind: DiagnosticKind) {
    let application = compilation(&format!("{DECLARATIONS}{source}"));

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), kind);
}

/// Implements `Indexer` for a type with a contract that the body keeps.
fn indexer(ty: &str, contract: &str, index: u32) -> String {
    format!("impl Provider(Indexer<{ty}>) {{ func at(pos value: &{ty}) -> usize {contract} {{ return {index}; }} }}")
}

#[test]
fn an_implementation_promises_what_its_trait_member_promises_for_its_types() {
    for contract in [
        "executes(total) ensures(result < 3)",
        "executes(total) ensures(result == 2)",
        "when(i32: Copyable) { executes(total) ensures(result < 3) }",
    ] {
        assert_valid(&indexer("i32", contract, 2));
    }

    assert_rejected(
        &indexer("i32", "executes(total)", 7_000_000),
        DiagnosticKind::CheckingPostconditionNotProven,
    );

    assert_rejected(
        &indexer("i32", "ensures(result < 3)", 2),
        DiagnosticKind::CheckingExecutionGuaranteeNotProven,
    );
}

#[test]
fn an_implementation_owes_nothing_for_a_guard_that_its_types_dont_meet() {
    assert_valid(&indexer("Heavy", "", 7_000_000));
}

#[test]
fn a_generic_implementation_promises_under_the_guard_of_its_trait_member() {
    let source = |contract: &str| {
        format!(
            r#"
                struct Any<T> {{ item: T; }}

                impl Any<T>(Indexer<T>) {{ func at(pos value: &T) -> usize {contract} {{ return 2; }} }}
            "#
        )
    };

    assert_valid(&source("executes(total) ensures(result < 3)"));
    assert_valid(&source("when(T: Copyable) { executes(total) ensures(result < 3) }"));

    assert_rejected(&source("executes(total)"), DiagnosticKind::CheckingPostconditionNotProven);
}

#[test]
fn an_implementation_keeps_the_guarded_clauses_of_its_trait_member() {
    let source = |ty: &str, result: &str| {
        format!(
            r#"
                impl Provider(Chooser<{ty}>)
                {{
                    func choose(pos seen: &{ty}, pos left: &Item, pos right: &Item) -> &Item {{ return {result}; }}
                }}
            "#
        )
    };

    assert_valid(&source("i32", "left"));
    assert_valid(&source("Heavy", "right"));
    assert_rejected(&source("i32", "right"), DiagnosticKind::CheckingUndeclaredResultBorrow);
}

#[test]
fn a_call_relies_on_the_clauses_of_the_groups_whose_static_guards_hold() {
    let source = |ty: &str| {
        format!(
            r#"
                func caller<C>(pos chooser: &C, pos seen: &{ty}) -> i32
                    with(C: Chooser<{ty}>)
                {{
                    let left: Item = {{ id = 1 }};
                    let mut right: Item = {{ id = 2 }};
                    let picked = chooser.choose(seen, &left, &right);

                    right.id = 3;

                    return picked.id;
                }}
            "#
        )
    };

    assert_valid(&source("i32"));
    assert_rejected(&source("Heavy"), DiagnosticKind::CheckingConflictingBorrow);
}

#[test]
fn a_call_of_an_implementation_relies_on_the_clauses_of_its_trait_member() {
    let source = |ty: &str| {
        format!(
            r#"
                struct Any<T> {{ item: T; }}

                impl Any<T>(Chooser<T>)
                {{
                    func choose(pos seen: &T, pos left: &Item, pos right: &Item) -> &Item {{ return left; }}
                }}

                func caller(pos chooser: &Any<{ty}>, pos seen: &{ty}) -> i32
                {{
                    let left: Item = {{ id = 1 }};
                    let mut right: Item = {{ id = 2 }};
                    let picked = chooser.choose(seen, &left, &right);

                    right.id = 3;

                    return picked.id;
                }}
            "#
        )
    };

    assert_valid(&source("i32"));
    assert_rejected(&source("Heavy"), DiagnosticKind::CheckingConflictingBorrow);

    let source = |ty: &str| {
        format!(
            r#"
                @copy
                struct Copied<T> {{ item: T; }}

                trait Selector
                {{
                    func select(pos left: &Item, pos right: &Item) -> &Item
                        when(Self: Copyable) {{ borrows(left) }};
                }}

                impl Copied<T>(Selector)
                {{
                    func select(pos left: &Item, pos right: &Item) -> &Item {{ return left; }}
                }}

                func caller(pos selector: &Copied<{ty}>) -> i32
                {{
                    let left: Item = {{ id = 1 }};
                    let mut right: Item = {{ id = 2 }};
                    let selected = selector.select(&left, &right);

                    right.id = 3;

                    return selected.id;
                }}
            "#
        )
    };

    assert_valid(&source("i32"));
    assert_rejected(&source("Heavy"), DiagnosticKind::CheckingConflictingBorrow);
}

#[test]
fn a_direct_call_relies_on_the_groups_whose_static_guards_hold() {
    let source = |ty: &str, value: &str, flag: bool| {
        format!(
            r#"
                func small<T>(pos value: &T, flag: bool) -> usize
                    when(T: Copyable) {{ ensures(result < 3) when(flag) {{ executes(pure, total) }} }}
                {{
                    return 2;
                }}

                func caller() -> usize
                    ensures(result < 3)
                    executes(pure, total)
                {{
                    let seen: {ty} = {value};

                    return small(&seen, flag = {flag});
                }}
            "#
        )
    };

    assert_valid(&source("i32", "1", true));

    assert_rejected(&source("i32", "1", false), DiagnosticKind::CheckingExecutionGuaranteeNotProven);

    assert_rejected(&source("Heavy", "{}", true), DiagnosticKind::CheckingPostconditionNotProven);
}

#[test]
fn a_group_inside_another_limits_only_calls_that_meet_both_guards() {
    let source = |groups: &str, result: &str| {
        format!(
            r#"
                func choose<T>(pos seen: &T, pos left: &Item, pos right: &Item, flag: bool) -> &Item {groups}
                {{
                    {result}
                }}
            "#
        )
    };

    for groups in [
        "when(flag) { when(T: Copyable) { borrows(left) } }",
        "when(T: Copyable) { when(flag) { borrows(left) } }",
    ] {
        assert_valid(&source(groups, "if flag { return left; } return right;"));

        assert_rejected(&source(groups, "return right;"), DiagnosticKind::CheckingUndeclaredResultBorrow);
    }
}

#[test]
fn a_type_meets_a_refinement_only_with_what_its_groups_promise() {
    let source = |contract: &str| {
        format!(
            r#"
                trait Plain<T> {{ func at(pos value: &T, flag: bool) -> usize; }}

                trait Small<T> = Plain<T>
                {{
                    func at(pos value: &T, flag: bool) -> usize
                        when(T: Copyable) {{ ensures(result < 3) }};
                }}

                impl Provider(Plain<i32>) {{ func at(pos value: &i32, flag: bool) -> usize {contract} {{ return 2; }} }}

                func needs<C>(pos provider: &C) with(C: Small<i32>) {{}}

                func caller()
                {{
                    let provider: Provider = {{}};

                    needs(&provider);
                }}
            "#
        )
    };

    assert_valid(&source("ensures(result < 3)"));
    assert_rejected(&source(""), DiagnosticKind::CheckingNoApplicableCandidate);
}
