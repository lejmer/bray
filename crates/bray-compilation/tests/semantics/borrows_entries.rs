use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const PAIR: &str = r#"
    module app;

    struct Inner { mut id: i32; }
    struct Pair { mut left: Inner; mut right: Inner; }
"#;

fn assert_accepted(source: &str) {
    let application = checked(source);
    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
}

fn checked(source: &str) -> Compilation {
    compilation(&format!("{PAIR}{source}"))
}

#[test]
fn a_shared_entry_on_a_mutable_input_lets_the_caller_read_the_part_while_the_result_lives() {
    for (changed, valid) in [
        ("let read: i32 = pair.left.id;", true),
        ("pair.right.id = 2;", true),
        ("pair.left.id = 2;", false),
    ] {
        let source = format!(
            r#"
            func left(pos pair: &mut Pair) -> &Inner borrows(&pair.left) {{ return &pair.left; }}
            func caller(pos pair: &mut Pair) -> i32
            {{
                let part = left(pair);

                {changed}

                return part.id;
            }}
            "#
        );

        if valid {
            assert_accepted(&source);
        } else {
            assert_goal_state_diagnostic_kind(
                checked(&source).check_diagnostics(),
                DiagnosticKind::CheckingConflictingBorrow,
            );
        }
    }
}

#[test]
fn a_body_keeps_only_a_shared_borrow_of_a_part_that_a_shared_entry_names() {
    assert_accepted("func left(pos pair: &mut Pair) -> &Inner borrows(&pair.left) { return &pair.left; }");

    assert_goal_state_diagnostic_kind(
        checked("func left(pos pair: &mut Pair) -> &mut Inner borrows(&pair.left) { return &mut pair.left; }")
            .check_diagnostics(),
        DiagnosticKind::CheckingUndeclaredResultBorrow,
    );
}

#[test]
fn an_entry_cannot_borrow_mutably_what_the_call_is_lent_shared() {
    for declaration in [
        "func left(pos pair: &Pair) -> &Inner borrows(&mut pair.left) { return &pair.left; }",
        "func whole(pos pair: &Pair) -> &Pair borrows(&mut pair) { return pair; }",
    ] {
        assert_goal_state_diagnostic_kind(
            checked(declaration).check_diagnostics(),
            DiagnosticKind::CheckingBorrowsEntryMutableThroughShared,
        );
    }
}

#[test]
fn an_entry_cannot_borrow_an_input_that_the_call_owns() {
    assert_goal_state_diagnostic_kind(
        checked("func left(pos pair: Pair) -> i32 borrows(&pair.left) { return pair.left.id; }").check_diagnostics(),
        DiagnosticKind::CheckingBorrowsEntryOwnedInput,
    );
}

#[test]
fn an_entry_through_a_raw_pointer_names_the_value_stored_where_it_points() {
    for (entry, valid) in [("pointer.*", true), ("pointer", false)] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            struct Bytes {{ mut address: DataPointer<u8>; }}
            @link(name = "native")
            @symbol(name = "pointer_to")
            extern func pointer_to<T>(pos storage: &T) -> DataPointer<T>;
            @link(name = "native")
            @symbol(name = "read")
            extern trusted func read<T>(pos pointer: DataPointer<T>) -> T borrows({entry});
            trusted func copy(pos bytes: Bytes) -> Bytes borrows(bytes)
            {{
                let local: Bytes = bytes;

                return read<Bytes>(pointer_to<Bytes>(&local));
            }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{entry}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
        }
    }
}

/// What a pointer was made from isn't stored where it points.
#[test]
fn an_entry_through_a_raw_pointer_from_a_callable_value_leaves_out_what_the_call_got() {
    let source = r#"
        trusted module app;

        using core.memory;

        struct Bytes { mut address: DataPointer<u8>; }
        struct Selection { address: usize; }
        @link(name = "native")
        @symbol(name = "pointer_to")
        extern func pointer_to(pos selection: &Selection) -> DataPointer<Bytes>;
        @link(name = "native")
        @symbol(name = "read")
        extern trusted func read<T>(pos pointer: DataPointer<T>) -> T borrows(pointer.*);

        trusted func selected(pos selection: &Selection) -> Bytes borrows()
        {
            let pointer = lambda(pos selection: &Selection) -> DataPointer<Bytes>
            {
                return pointer_to(selection);
            };

            return read<Bytes>(pointer(selection));
        }
    "#;

    let application = compilation(source);
    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn an_entry_that_names_a_static_or_external_ties_the_result_to_no_input() {
    for entries in [
        "DEFAULT",
        "&DEFAULT",
        "&DEFAULT.left",
        "app.DEFAULT.left",
        "external",
        "inner, &DEFAULT",
    ] {
        let names_input = entries.starts_with("inner");

        let result = if names_input {
            "inner"
        } else {
            "&DEFAULT.left"
        };

        let source = format!(
            r#"
            static DEFAULT: Pair = {{ left = {{ id = 1 }}, right = {{ id = 2 }} }};
            func left(pos inner: &Inner) -> &Inner borrows({entries}) {{ return {result}; }}
            func caller(pos pair: &mut Pair) -> i32
            {{
                let part = left(&pair.left);

                pair.left.id = 2;

                return part.id;
            }}
            "#
        );

        if names_input {
            assert_goal_state_diagnostic_kind(
                checked(&source).check_diagnostics(),
                DiagnosticKind::CheckingConflictingBorrow,
            );
        } else {
            assert_accepted(&source);
        }
    }
}

#[test]
fn an_entry_cannot_borrow_a_static_mutably() {
    assert_goal_state_diagnostic_kind(
        checked(
            r#"
            static DEFAULT: Inner = { id = 1 };
            func shared() -> &Inner borrows(&mut DEFAULT) { return &DEFAULT; }
            "#,
        )
        .check_diagnostics(),
        DiagnosticKind::CheckingBorrowsEntryMutableThroughShared,
    );
}
