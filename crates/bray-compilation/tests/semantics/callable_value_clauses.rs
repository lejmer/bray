use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    trusted module app;

    trusted predicate witnessed();

    using core.memory;

    struct Item { mut id: i32; }
    struct Slot { mut item: &Item; }

    func first(pos left: &Item, pos right: &Item) -> &Item borrows(&left) { return left; }
    func either(pos left: &Item, pos right: &Item) -> &Item { return right; }
    func sets(pos left: &mut Item, pos right: &mut Item) writes(left) { left.id = 1; }
    func anything(pos left: &mut Item, pos right: &mut Item) {}
    func quiet(pos left: &mut Item, pos right: &mut Item) executes(pure, total) {}
    func number(pos left: &Item, pos right: &Item) -> i32 { return left.id; }
"#;

fn assert_accepted(source: &str) {
    let application = compilation(&format!("{DECLARATIONS}{source}"));
    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
}

fn assert_rejected(source: &str, kind: DiagnosticKind) {
    assert_goal_state_diagnostic_kind(compilation(&format!("{DECLARATIONS}{source}")).check_diagnostics(), kind);
}

/// Checks a body in which the result of `pick` lives while `right` changes.
fn result_outlives_change_of_right(pick: &str) -> String {
    format!(
        r#"
        func caller() -> i32
        {{
            let left: Item = {{ id = 1 }};
            let mut right: Item = {{ id = 2 }};
            let pick = {pick};
            let kept = pick(&left, &right);

            right.id = 3;

            return kept.id;
        }}
        "#
    )
}

#[test]
fn a_call_of_a_lambda_keeps_only_what_its_borrows_clause_names() {
    assert_accepted(&result_outlives_change_of_right(
        "lambda(pos left: &Item, pos right: &Item) -> &Item borrows(&left) { return left; }",
    ));

    assert_rejected(
        &result_outlives_change_of_right("lambda(pos left: &Item, pos right: &Item) -> &Item { return left; }"),
        DiagnosticKind::CheckingConflictingBorrow,
    );
}

#[test]
fn a_call_through_a_parameter_keeps_only_what_its_type_names() {
    for (clause, valid) in [
        ("borrows(&left)", true),
        ("borrows(&right)", false),
        ("", false),
    ] {
        let source = format!(
            r#"
            func caller(pos pick: func(pos left: &Item, pos right: &Item) -> &Item {clause}) -> i32
            {{
                let left: Item = {{ id = 1 }};
                let mut right: Item = {{ id = 2 }};
                let kept = pick(&left, &right);

                right.id = 3;

                return kept.id;
            }}
            "#
        );

        if valid {
            assert_accepted(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingConflictingBorrow);
        }
    }
}

#[test]
fn a_lambda_returns_only_what_its_borrows_clause_names() {
    assert_rejected(
        r#"
        func caller()
        {
            let pick = lambda(pos left: &Item, pos right: &Item) -> &Item borrows(&left) { return right; };
        }
        "#,
        DiagnosticKind::CheckingUndeclaredResultBorrow,
    );
}

#[test]
fn a_type_parameter_is_no_place_for_a_lent_borrow_in_a_call_of_a_local_lambda() {
    let source = |pick: &str, call: &str| {
        format!(
            r#"
            func caller<T>(pos make: func(pos item: &Item) -> T) -> T
            {{
                let mut item: Item = {{ id = 1 }};
                {pick}
                let kept = {call}(&item, make);

                item.id = 2;

                return kept;
            }}
            "#
        )
    };

    let own = "lambda(pos item: &Item, pos make: func(pos item: &Item) -> T) -> T { return make(&SHARED); }";
    let shared = "static SHARED: Item = { id = 1 };";

    assert_accepted(&format!("{shared}{}", source(&format!("let pick = {own};"), "pick")));
    assert_accepted(&format!("{shared}{}", source("", &format!("({own})"))));

    // The body can't tell what the value is after an assignment.
    assert_rejected(
        &format!("{shared}{}", source(&format!("let mut pick = {own}; pick = {own};"), "pick")),
        DiagnosticKind::CheckingConflictingBorrow,
    );
}

#[test]
fn a_lambda_returns_no_lent_borrow_where_its_result_has_no_place_for_one() {
    assert_rejected(
        r#"
        func caller<T>(pos make: func(pos item: &Item) -> T)
        {
            let pick = lambda(pos item: &Item, pos make: func(pos item: &Item) -> T) -> T { return make(item); };
        }
        "#,
        DiagnosticKind::CheckingUndeclaredResultBorrow,
    );
}

#[test]
fn a_lambda_changes_only_what_its_writes_clause_names() {
    for (changed, valid) in [("left", true), ("right", false)] {
        let source = format!(
            r#"
            func caller()
            {{
                let set = lambda(pos left: &mut Item, pos right: &mut Item) writes(left) {{ {changed}.id = 1; }};
            }}
            "#
        );

        if valid {
            assert_accepted(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingWriteSetExceeded);
        }
    }
}

#[test]
fn a_call_through_a_value_stores_nothing_outside_its_writes_clause() {
    for (clause, valid) in [("writes()", true), ("writes(slot)", false), ("", false)] {
        let source = format!(
            r#"
            func caller(pos show: func(pos slot: &mut Slot, pos item: &Item) {clause}) -> i32
            {{
                let old: Item = {{ id = 1 }};
                let mut new: Item = {{ id = 2 }};
                let mut slot: Slot = {{ item = &old }};

                show(&mut slot, &new);

                new.id = 3;

                return slot.item.id;
            }}
            "#
        );

        if valid {
            assert_accepted(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingConflictingBorrow);
        }
    }
}

#[test]
fn an_isolated_postcondition_of_a_lambda_keeps_its_source_out_of_the_result() {
    for (postcondition, valid) in [
        (
            "requires(isolated(storage = source.*, from = target)) ensures(isolated(storage = source.*, from = target))",
            true,
        ),
        ("", false),
    ] {
        let source = format!(
            r#"
            struct Bytes {{ mut address: DataPointer<u8>; mut count: usize; }}

            trusted func copy(pos source: DataPointer<u8>) -> Bytes borrows()
            {{
                let mut bytes: Bytes = {{ address = core.memory.null<u8>(), count = 0 }};

                let fill = lambda(pos target: &mut Bytes, pos source: DataPointer<u8>)
                    writes(target.address[0..target.count]) {postcondition} {{}};

                fill(&mut bytes, source);

                return bytes;
            }}
            "#
        );

        if valid {
            assert_accepted(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingUndeclaredResultBorrow);
        }
    }
}

#[test]
fn a_conversion_keeps_the_result_dependencies_within_the_target() {
    for (function, clause, valid) in [
        ("first", "borrows(&left)", true),
        ("first", "borrows(&left, &right)", true),
        ("first", "", true),
        ("first", "borrows(&right)", false),
        ("either", "borrows(&left)", false),
        ("either", "borrows(&left, &right)", true),
    ] {
        let source = format!(
            r#"
            callable Pick = func(pos left: &Item, pos right: &Item) -> &Item {clause};

            func form() -> Pick {{ return {function}; }}
            "#
        );

        assert_conversion(&source, valid);
    }

    // A result without a place for a borrow depends on nothing.
    assert_accepted(
        r#"
        callable Count = func(pos left: &Item, pos right: &Item) -> i32 borrows();

        func form() -> Count { return number; }
        "#,
    );
}

#[test]
fn a_conversion_keeps_the_write_set_within_the_target() {
    for (function, clause, valid) in [
        ("sets", "writes(left)", true),
        ("sets", "writes(left, right)", true),
        ("sets", "", true),
        ("sets", "writes(right)", false),
        ("anything", "writes(left, right)", false),
        ("anything", "writes(left, right, external)", true),
        ("quiet", "writes()", true),
    ] {
        let source = format!(
            r#"
            callable Change = func(pos left: &mut Item, pos right: &mut Item) {clause};

            func form() -> Change {{ return {function}; }}
            "#
        );

        assert_conversion(&source, valid);
    }
}

fn assert_conversion(source: &str, valid: bool) {
    if valid {
        assert_accepted(source);
    } else {
        assert_rejected(source, DiagnosticKind::CheckingIncompatibleExpressionType);
    }
}
