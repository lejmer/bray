//! `borrows(...)` and `writes(...)` clauses in `when(...)` groups with runtime guards.

use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

const DECLARATIONS: &str = r#"
    module app;

    struct Item { mut id: i32; }

    func pick(pos left: &Item, pos right: &Item, use_left: bool) -> &Item
        borrows(left, right)
        when(use_left)
        {
            borrows(left)
        }
    {
        if use_left { return left; }

        return right;
    }

    func reset(pos first: &mut Item, pos second: &mut Item, count: i32)
        writes(first, second)
        when(count == 0)
        {
            writes(first)
        }
    {
        first.id = 0;

        if count != 0 { second.id = count; }
    }

    trait Chooser
    {
        func choose(pos left: &Item, pos right: &Item, use_left: bool) -> &Item
            borrows(left, right)
            when(use_left)
            {
                borrows(left)
            };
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

/// Changes the right item while the result of `pick` is in use.
fn changes_right(use_left: &str) -> String {
    format!(
        r#"
            func caller(pos flag: bool) -> i32
            {{
                let left: Item = {{ id = 1 }};
                let mut right: Item = {{ id = 2 }};
                let picked = pick(&left, &right, use_left = {use_left});

                right.id = 3;

                return picked.id;
            }}
        "#
    )
}

#[test]
fn a_result_depends_only_on_what_the_groups_allow_whose_guards_the_caller_proves() {
    assert_valid(&changes_right("true"));

    for unproven in ["false", "flag"] {
        assert_rejected(&changes_right(unproven), DiagnosticKind::CheckingConflictingBorrow);
    }

    assert_valid(
        r#"
            func caller(pos flag: bool) -> i32
            {
                let left: Item = { id = 1 };
                let mut right: Item = { id = 2 };

                if flag
                {
                    let picked = pick(&left, &right, use_left = flag);

                    right.id = 3;

                    return picked.id;
                }

                return 0;
            }
        "#,
    );
}

#[test]
fn a_body_keeps_the_borrows_of_a_group_where_its_guard_holds() {
    for (body, valid) in [
        ("if use_left { return left; } return right;", true),
        ("if !use_left { return right; } return left;", true),
        ("return left;", true),
        ("if use_left { return right; } return left;", false),
        ("return right;", false),
        ("let mut result = left; if use_left { result = right; } return result;", false),
    ] {
        let source = format!(
            r#"
                func choose(pos left: &Item, pos right: &Item, pos use_left: bool) -> &Item
                    borrows(left, right)
                    when(use_left) {{ borrows(left) }}
                {{
                    {body}
                }}
            "#
        );

        if valid {
            assert_valid(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingUndeclaredResultBorrow);
        }
    }
}

#[test]
fn a_call_changes_only_what_the_groups_allow_whose_guards_the_caller_proves() {
    let caller = |count: &str| {
        format!(
            r#"
                func caller(pos first: &mut Item, pos second: &mut Item, pos count: i32) -> i32
                    requires(second.id == 7)
                    ensures(second.id == 7)
                {{
                    reset(&mut first.*, &mut second.*, count = {count});

                    return 0;
                }}
            "#
        )
    };

    assert_valid(&caller("0"));
    assert_rejected(&caller("count"), DiagnosticKind::CheckingPostconditionNotProven);
}

#[test]
fn a_body_changes_only_what_a_group_names_where_its_guard_holds() {
    for (body, valid) in [
        ("if count != 0 { second.id = count; }", true),
        ("first.id = count;", true),
        ("if count == 0 { second.id = 1; }", false),
        ("second.id = count;", false),
    ] {
        let source = format!(
            r#"
                func change(pos first: &mut Item, pos second: &mut Item, pos count: i32)
                    writes(first, second)
                    when(count == 0) {{ writes(first) }}
                {{
                    {body}
                }}
            "#
        );

        if valid {
            assert_valid(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingWriteSetExceeded);
        }
    }
}

#[test]
fn an_implementation_keeps_the_groups_of_its_trait_member() {
    for (body, valid) in [
        ("if use_left { return left; } return right;", true),
        ("return left;", true),
        ("return right;", false),
    ] {
        let source = format!(
            r#"
                struct Picker {{ id: i32; }}

                impl Picker(Chooser)
                {{
                    func choose(pos left: &Item, pos right: &Item, use_left: bool) -> &Item {{ {body} }}
                }}
            "#
        );

        if valid {
            assert_valid(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingUndeclaredResultBorrow);
        }
    }
}

#[test]
fn a_call_of_an_implementation_relies_on_the_groups_of_its_trait_member() {
    let caller = |use_left: bool| {
        format!(
            r#"
                struct Picker {{ id: i32; }}

                impl Picker(Chooser)
                {{
                    func choose(pos left: &Item, pos right: &Item, use_left: bool) -> &Item {{ return left; }}
                }}

                func caller(pos picker: &Picker) -> i32
                {{
                    let left: Item = {{ id = 1 }};
                    let mut right: Item = {{ id = 2 }};
                    let chosen = picker.choose(&left, &right, use_left = {use_left});

                    right.id = 3;

                    return chosen.id;
                }}
            "#
        )
    };

    assert_valid(&caller(true));
    assert_rejected(&caller(false), DiagnosticKind::CheckingConflictingBorrow);
}

#[test]
fn nested_groups_limit_a_call_together() {
    let source = |second: &str| {
        format!(
            r#"
                func one(pos a: &Item, pos b: &Item, pos c: &Item, pos x: bool, pos y: bool) -> &Item
                    when(x)
                    {{
                        borrows(a, b)
                        when(y) {{ borrows(b, c) }}
                    }}
                {{
                    return b;
                }}

                func caller() -> i32
                {{
                    let mut a: Item = {{ id = 1 }};
                    let b: Item = {{ id = 2 }};
                    let mut c: Item = {{ id = 3 }};
                    let found = one(&a, &b, &c, true, {second});

                    a.id = 4;
                    c.id = 5;

                    return found.id;
                }}
            "#
        )
    };

    assert_valid(&source("true"));
    assert_rejected(&source("false"), DiagnosticKind::CheckingConflictingBorrow);
}
