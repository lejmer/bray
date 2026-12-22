//! What the default value of a parameter borrows from the arguments before it.

use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    module app;

    struct Item { mut id: i32; destruct() executes(pure, total) {} }
    struct Zero { id: i32; }
    struct Holder { item: &Item; }

    static ZERO: Zero = { id = 0 };

    func unchanged(pos item: &Item) -> &Item { return item; }
    func hold(pos item: &Item) -> Holder { return { item = item }; }
    func zero(pos item: &Item) -> &i32 borrows() { return &ZERO.id; }
    func end(pos item: Item) {}
"#;

/// Checks a program against the kind of its errors, or as valid without one.
fn assert_checked(source: &str, error: Option<DiagnosticKind>) {
    let application = compilation(&format!("{DECLARATIONS}{source}"));
    let diagnostics = application.check_diagnostics();

    match error {
        Some(kind) => assert_goal_state_diagnostic_kind(diagnostics, kind),
        None => assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}"),
    }
}

#[test]
fn a_default_keeps_only_the_borrows_that_its_expression_makes() {
    for (default, valid) in [
        ("&ZERO.id", true),
        ("zero(item)", true),
        ("&item.id", false),
        ("&unchanged(item).id", false),
        ("&hold(item).item.id", false),
        ("if item.id > 0 { yield &item.id; } else { yield &ZERO.id; }", false),
    ] {
        assert_checked(
            &format!(
                r#"
                func pick(pos item: &Item, pos id: &i32 = {default}) -> &i32 borrows(id) {{ return id; }}

                func caller() -> i32
                {{
                    let mut item: Item = {{ id = 1 }};
                    let id = pick(&item);

                    item.id = 2;

                    return id.*;
                }}
                "#
            ),
            (!valid).then_some(DiagnosticKind::CheckingConflictingBorrow),
        );
    }
}

#[test]
fn a_default_passes_on_what_an_omitted_argument_of_its_own_call_borrows() {
    for (inner, valid) in [("&ZERO.id", true), ("&item.id", false)] {
        assert_checked(
            &format!(
                r#"
                func inner(pos item: &Item, pos id: &i32 = {inner}) -> &i32 borrows(id) {{ return id; }}
                func outer(pos item: &Item, pos id: &i32 = inner(item)) -> &i32 borrows(id) {{ return id; }}

                func caller() -> i32
                {{
                    let mut item: Item = {{ id = 1 }};
                    let id = outer(&item);

                    item.id = 2;

                    return id.*;
                }}
                "#
            ),
            (!valid).then_some(DiagnosticKind::CheckingConflictingBorrow),
        );
    }
}

/// The callee ends the argument that it owns, so nothing that the default borrowed from it can outlast the call.
#[test]
fn a_result_cannot_keep_what_a_default_borrows_from_an_owned_argument() {
    for (parameters, result) in [
        ("pos item: Item, pos kept: &Item = &item", "kept"),
        ("pos item: Item, pos kept: &Item = unchanged(&item)", "kept"),
        ("pos item: Item, pos first: &Item = &item, pos kept: &Item = first", "kept"),
        ("pos item: Item, pos kept: Holder = hold(&item)", "kept.item"),
    ] {
        let declaration = format!("func keep({parameters}) -> &Item borrows({result}) {{ return {result}; }}");

        assert_checked(
            &format!(
                r#"
                {declaration}
                func caller() -> i32 {{ let item: Item = {{ id = 1 }}; let kept = keep(item); return kept.id; }}
                "#
            ),
            Some(DiagnosticKind::CheckingEscapingStorageDependency),
        );

        assert_checked(
            &format!(
                r#"
                {declaration}
                func caller() -> i32 {{ let item: Item = {{ id = 1 }}; return keep(item).id; }}
                "#
            ),
            Some(DiagnosticKind::CheckingEscapingStorageDependency),
        );
    }
}

#[test]
fn a_result_cannot_keep_what_a_default_borrows_from_a_consumed_receiver() {
    assert_checked(
        r#"
        struct Owner { mut item: Item; consume func take(pos kept: &Item = &self.item) -> &Item borrows(kept) { return kept; } }

        func caller() -> i32
        {
            let owner: Owner = { item = { id = 1 } };
            let kept = owner.take();

            return kept.id;
        }
        "#,
        Some(DiagnosticKind::CheckingEscapingStorageDependency),
    );
}

#[test]
fn a_call_can_use_what_a_default_borrows_from_an_owned_argument() {
    assert_checked(
        r#"
        func read(pos item: Item, pos kept: &Item = &item) -> i32 { return kept.id; }
        func caller() -> i32 { let item: Item = { id = 1 }; return read(item); }
        "#,
        None,
    );
}

/// The caller can leave the argument out, so the body can't rely on the two being apart.
#[test]
fn a_body_leaves_a_parameter_alone_while_a_later_one_can_borrow_from_it() {
    for (parameters, body, valid) in [
        ("pos item: Item, pos kept: &Item = &item", "end(item); return kept.id;", false),
        (
            "pos mut item: Item, pos kept: &Item = &item",
            "item = { id = 3 }; return kept.id;",
            false,
        ),
        (
            "pos mut item: Item, pos kept: &Item = &item",
            "item.id = 3; return kept.id;",
            false,
        ),
        (
            "pos item: &mut Item, pos kept: &Item = &item.*",
            "item.id = 3; return kept.id;",
            false,
        ),
        (
            "pos item: Item, pos kept: Holder = hold(&item)",
            "end(item); return kept.item.id;",
            false,
        ),
        (
            "pos item: Item, pos kept: &Item = &item",
            "let id = kept.id; end(item); return id;",
            true,
        ),
        ("pos item: Item, pos kept: &i32 = &ZERO.id", "end(item); return kept.*;", true),
        (
            "pos item: Item, pos kept: &i32 = zero(&item)",
            "end(item); return kept.*;",
            true,
        ),
        (
            "pos holder: Holder, pos kept: &Item = holder.item",
            "let moved = holder; return kept.id;",
            true,
        ),
    ] {
        assert_checked(
            &format!("func check({parameters}) -> i32 {{ {body} }}"),
            (!valid).then_some(DiagnosticKind::CheckingConflictingBorrow),
        );
    }
}

#[test]
fn an_implementation_leaves_a_parameter_alone_that_a_default_of_the_trait_borrows() {
    assert_checked(
        r#"
        trait Read { func read(pos item: Item, pos kept: &Item = &item) -> i32; }
        impl Zero(Read) { func read(pos item: Item, pos kept: &Item) -> i32 { end(item); return kept.id; } }
        "#,
        Some(DiagnosticKind::CheckingConflictingBorrow),
    );
}
