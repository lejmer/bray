//! What still holds after a `catch` when its body stopped at a call that panicked.

use bray_diagnostics::DiagnosticKind::{self, CheckingConflictingBorrow, CheckingUseOfMovedStorage};

use super::support::fixtures::assert_source_errors;

/// Checks bodies that own `pair` and can call `may_panic`.
fn assert_errors(cases: &[(&str, &[(DiagnosticKind, &str)])]) {
    for (body, expected) in cases {
        let source = format!(
            r"
            module app;

            struct Item {{ mut id: i32; }}

            struct Pair {{ mut left: Item; mut right: Item; }}

            func make() -> Item {{ return {{ id = 1 }}; }}

            func eat(pos item: Item) {{}}

            func may_panic() {{}}

            func run(mut pos pair: Pair) -> i32
            {{
                {body}
            }}"
        );

        assert_source_errors(&source, expected, body);
    }
}

#[test]
fn a_value_moved_in_a_catch_is_gone_after_it() {
    assert_errors(&[
        (
            "_ = catch { eat(pair.left); yield unit; }; return pair.left.id;",
            &[(CheckingUseOfMovedStorage, "pair.left.id")],
        ),
        ("_ = catch { eat(pair.left); yield unit; }; return pair.right.id;", &[]),
        (
            "_ = catch { eat(pair.left); yield unit; }; pair.left = make(); return pair.left.id;",
            &[],
        ),
        // Each call can panic before the value is back.
        (
            "_ = catch { eat(pair.left); pair.left = make(); yield unit; }; return pair.left.id;",
            &[(CheckingUseOfMovedStorage, "pair.left.id")],
        ),
        (
            "_ = catch { may_panic(); pair.left = make(); yield unit; }; return pair.left.id;",
            &[],
        ),
    ]);
}

#[test]
fn a_borrow_that_a_panic_leaves_in_place_stays_active_after_the_catch() {
    assert_errors(&[
        (
            "let mut last = &pair.left; _ = catch { last = &pair.right; may_panic(); last = &pair.left; yield unit; }; pair.right.id = 3; return last.id;",
            &[(CheckingConflictingBorrow, "pair.right.id")],
        ),
        (
            "let mut last = &pair.left; last = &pair.right; may_panic(); last = &pair.left; pair.right.id = 3; return last.id;",
            &[],
        ),
    ]);
}
