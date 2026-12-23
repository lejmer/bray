//! What a `with` body can do with its guard and with the value that the guard protects.

use bray_diagnostics::DiagnosticKind::{
    self, CheckingConflictingBorrow, CheckingEscapingStorageDependency, CheckingMissingMutationAuthority,
    CheckingUseOfMovedStorage,
};

use super::support::fixtures::assert_source_errors;

/// Checks bodies that get a lock with a guard that can change the item and one with a guard that can only read it.
fn assert_errors(cases: &[(&str, &[(DiagnosticKind, &str)])]) {
    for (body, expected) in cases {
        let source = format!(
            r"
            module app;

            struct Item {{ mut id: i32; }}

            struct Guard {{ mut item: &mut Item; mut own: Item; }}

            struct Lock
            {{
                mut item: Item;

                mut enter() -> Guard {{ return {{ item = &mut self.item, own = {{ id = 0 }} }}; }}

                exit(pos guard: Guard) {{}}
            }}

            struct ReadGuard {{ item: &Item; }}

            struct ReadLock
            {{
                item: Item;

                enter() -> ReadGuard {{ return {{ item = &self.item }}; }}

                exit(pos guard: ReadGuard) {{}}
            }}

            func eat_guard(pos guard: ReadGuard) {{}}
            func eat_item(pos item: Item) {{}}
            func eat_lock(pos lock: Lock) {{}}
            func look(pos item: &Item) {{}}

            func run(mut pos lock: Lock, mut pos boxed: box Lock, pos read: ReadLock, pos other: Item) -> i32
            {{
                {body}
            }}"
        );

        assert_source_errors(&source, expected, body);
    }
}

#[test]
fn only_a_guard_that_is_declared_mut_changes() {
    assert_errors(&[
        (
            "with guard = lock { guard.own.id = 2; } return 0;",
            &[(CheckingMissingMutationAuthority, "guard.own.id")],
        ),
        ("with mut guard = lock { guard.own.id = 2; } return 0;", &[]),
        ("with guard = lock { guard.item.id = 2; } return 0;", &[]),
    ]);
}

#[test]
fn nothing_borrowed_from_a_guard_leaves_the_body() {
    assert_errors(&[
        ("return with guard = lock { yield guard.item.id; };", &[]),
        (
            "let left = with guard = lock { yield &guard.own; }; return left.id;",
            &[(CheckingEscapingStorageDependency, "&guard.own")],
        ),
        (
            "let left = with guard = lock { yield &guard.item.id; }; return left.*;",
            &[(CheckingConflictingBorrow, "with guard = lock { yield &guard.item.id; }")],
        ),
        (
            "let mut last = &other; with guard = lock { last = &guard.own; } return last.id;",
            &[(CheckingEscapingStorageDependency, "&guard.own")],
        ),
        (
            "let mut last = &other; with guard = lock { last = &guard.own; last = &other; } return last.id;",
            &[],
        ),
        (
            "for step in 0..3 { let mut last = &other; with guard = lock { last = &guard.own; } look(last); } return 0;",
            &[(CheckingEscapingStorageDependency, "&guard.own")],
        ),
    ]);
}

#[test]
fn a_guard_stays_in_place_until_its_exit() {
    assert_errors(&[
        ("with guard = read { look(guard.item); } return 0;", &[]),
        (
            "with guard = read { eat_guard(guard); } return 0;",
            &[(CheckingUseOfMovedStorage, "with guard = read { eat_guard(guard); }")],
        ),
        (
            "with guard = lock { eat_item(guard.own); } return 0;",
            &[(CheckingUseOfMovedStorage, "with guard = lock { eat_item(guard.own); }")],
        ),
        // The exit also runs when the call panics, and the item isn't back yet then.
        (
            "with mut guard = lock { eat_item(guard.own); guard.own = { id = 1 }; } return 0;",
            &[(
                CheckingUseOfMovedStorage,
                "with mut guard = lock { eat_item(guard.own); guard.own = { id = 1 }; }",
            )],
        ),
        (
            "let mut kept: ReadGuard? = none; with guard = read { kept = guard; } return 0;",
            &[(CheckingUseOfMovedStorage, "with guard = read { kept = guard; }")],
        ),
    ]);
}

#[test]
fn a_locked_value_is_only_used_through_its_guard() {
    assert_errors(&[
        (
            "with guard = lock { guard.item.id = 1; } lock.item.id = 2; return lock.item.id;",
            &[],
        ),
        (
            "with guard = lock { lock.item.id = 1; } return 0;",
            &[(CheckingConflictingBorrow, "lock.item.id")],
        ),
        (
            "with guard = lock { return lock.item.id; }",
            &[(CheckingConflictingBorrow, "lock.item.id")],
        ),
        (
            "with guard = lock { eat_lock(lock); } return 0;",
            &[(CheckingConflictingBorrow, "lock")],
        ),
        (
            "with guard = lock { lock = { item = { id = 1 } }; } return 0;",
            &[(CheckingConflictingBorrow, "lock")],
        ),
        (
            "with guard = boxed { boxed = box({ item = { id = 1 } }); } return 0;",
            &[(CheckingConflictingBorrow, "boxed")],
        ),
        (
            "with guard = lock { with second = lock { guard.item.id = 1; } } return 0;",
            &[(CheckingConflictingBorrow, "with second = lock { guard.item.id = 1; }")],
        ),
        (
            "with guard = read { with second = read { return guard.item.id + second.item.id + read.item.id; } }",
            &[],
        ),
    ]);
}
