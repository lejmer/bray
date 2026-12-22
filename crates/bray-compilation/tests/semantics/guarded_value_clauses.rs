//! `borrows(...)` and `writes(...)` clauses in `when(...)` groups of callable types and lambdas.

use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

const DECLARATIONS: &str = r#"
    module app;

    struct Item { mut id: i32; }
    struct Slot { mut item: &Item; }

    callable Pick = func(pos left: &Item, pos right: &Item, use_left: bool) -> &Item
        borrows(left, right)
        when(use_left)
        {
            borrows(left)
        };

    callable Reset = func(pos first: &mut Item, pos second: &mut Item, count: i32)
        writes(first, second)
        when(count == 0)
        {
            writes(first)
        };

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

    func pick_right(pos left: &Item, pos right: &Item, use_left: bool) -> &Item
        borrows(left, right)
    {
        return right;
    }

    func reset_both(pos first: &mut Item, pos second: &mut Item, count: i32)
        writes(first, second)
    {
        first.id = 0;
        second.id = 0;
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

/// Changes the right item while the result of `choose` is in use.
fn changes_right(modifier: &str, choose: &str, call: &str) -> String {
    format!(
        r#"
            {modifier} func caller(pos given: Pick, pos flag: bool) -> i32
            {{
                let left: Item = {{ id = 1 }};
                let mut right: Item = {{ id = 2 }};
                let choose = {choose};
                let picked = {call};

                right.id = 3;

                return picked.id;
            }}
        "#
    )
}

const LAMBDA: &str = r#"lambda(pos left: &Item, pos right: &Item, use_left: bool) -> &Item
        borrows(left, right)
        when(use_left) { borrows(left) }
    {
        if use_left { return left; }

        return right;
    }"#;

#[test]
fn a_call_of_a_value_keeps_only_what_the_groups_of_its_type_allow_whose_guards_hold() {
    for choose in ["given", LAMBDA] {
        for (use_left, valid) in [("true", true), ("false", false), ("flag", false)] {
            let source = changes_right("", choose, &format!("choose(&left, &right, use_left = {use_left})"));

            if valid {
                assert_valid(&source);
            } else {
                assert_rejected(&source, DiagnosticKind::CheckingConflictingBorrow);
            }
        }
    }
}

#[test]
fn an_awaited_call_relies_on_the_groups_whose_guards_hold() {
    let declaration = r#"
        async func later(pos left: &Item, pos right: &Item, use_left: bool) -> &Item
            borrows(left, right)
            when(use_left) { borrows(left) }
        {
            if use_left { return left; }

            return right;
        }
    "#;

    for (use_left, valid) in [("true", true), ("flag", false)] {
        let caller = changes_right("async", "given", &format!("await later(&left, &right, use_left = {use_left})"));

        let source = format!("{declaration}{caller}");

        if valid {
            assert_valid(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingConflictingBorrow);
        }
    }
}

#[test]
fn a_call_of_a_value_changes_only_what_the_groups_of_its_type_name() {
    for (count, valid) in [("0", true), ("count", false)] {
        let source = format!(
            r#"
                func caller(pos reset: Reset, pos count: i32) -> i32
                    ensures(result == 5)
                {{
                    let mut first: Item = {{ id = 1 }};
                    let mut second: Item = {{ id = 5 }};

                    reset(&mut first, &mut second, count = {count});

                    return second.id;
                }}
            "#
        );

        if valid {
            assert_valid(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingPostconditionNotProven);
        }
    }
}

#[test]
fn a_lambda_keeps_its_groups() {
    let returns = |body: &str| {
        format!(
            r#"
                func form() -> Pick
                {{
                    return lambda(pos left: &Item, pos right: &Item, use_left: bool) -> &Item
                        borrows(left, right)
                        when(use_left) {{ borrows(left) }}
                    {{
                        {body}
                    }};
                }}
            "#
        )
    };

    assert_valid(&returns("if use_left { return left; } return right;"));

    assert_rejected(&returns("return right;"), DiagnosticKind::CheckingUndeclaredResultBorrow);

    let changes = |change: &str| {
        format!(
            r#"
                func form() -> Reset
                {{
                    return lambda(pos first: &mut Item, pos second: &mut Item, count: i32)
                        writes(first, second)
                        when(count == 0) {{ writes(first) }}
                    {{
                        {change}
                    }};
                }}
            "#
        )
    };

    assert_valid(&changes("first.id = 0; if count != 0 { second.id = 1; }"));
    assert_rejected(&changes("second.id = 1;"), DiagnosticKind::CheckingWriteSetExceeded);
}

#[test]
fn a_body_that_starts_with_a_guard_relies_on_it_in_the_calls_it_makes() {
    for (use_left, valid) in [("use_left", true), ("!use_left", false)] {
        let source = format!(
            r#"
                func forward(pos left: &Item, pos right: &Item, use_left: bool) -> &Item
                    borrows(left, right)
                    when(use_left) {{ borrows(left) }}
                {{
                    return pick(left, right, use_left = {use_left});
                }}
            "#
        );

        if valid {
            assert_valid(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingUndeclaredResultBorrow);
        }
    }

    // The guard speaks of the value at the start of the body.
    assert_rejected(
        r#"
            func forward(pos left: &Item, pos right: &Item, use_left: &mut bool) -> &Item
                borrows(left, right)
                when(use_left.*) { borrows(left) }
            {
                use_left.* = false;

                return pick(left, right, use_left = use_left.*);
            }
        "#,
        DiagnosticKind::CheckingUndeclaredResultBorrow,
    );
}

#[test]
fn a_conversion_keeps_what_the_groups_of_the_target_allow() {
    let first = "callable First = func(pos left: &Item, pos right: &Item, use_left: bool) -> &Item borrows(left)";

    for (target, value, valid) in [
        ("Pick", "pick", true),
        ("Pick", "pick_right", false),
        ("Reset", "reset_both", false),
        ("First", "pick", true),
    ] {
        let source = format!("{first} requires(use_left); func form() -> {target} {{ return {value}; }}");

        if valid {
            assert_valid(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingIncompatibleExpressionType);
        }
    }

    // Nothing proves the guard for a target that also accepts `false`.
    assert_rejected(
        &format!("{first}; func form() -> First {{ return pick; }}"),
        DiagnosticKind::CheckingIncompatibleExpressionType,
    );
}

#[test]
fn a_group_names_only_what_the_callable_has() {
    let group = "when(flag) { borrows(missing) }";

    for source in [
        format!("callable Named = func(pos item: &Item, flag: bool) -> &Item {group};"),
        format!("func named(pos item: &Item, flag: bool) -> &Item {group} {{ return item; }}"),
        format!("trait Named {{ func named(pos item: &Item, flag: bool) -> &Item {group}; }}"),
        format!(
            "func form() {{ let named = lambda(pos item: &Item, flag: bool) -> &Item {group} {{ return item; }}; }}"
        ),
    ] {
        assert_rejected(&source, DiagnosticKind::BindingUnresolvedName);
    }
}
