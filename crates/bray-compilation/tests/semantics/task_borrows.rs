//! What a running task keeps borrowed.

use bray_diagnostics::DiagnosticKind::{self, CheckingConflictingBorrow, CheckingEscapingStorageDependency};

use super::support::fixtures::assert_source_errors;

fn assert_errors(cases: &[(&str, &[(DiagnosticKind, &str)])]) {
    for (body, expected) in cases {
        let source = format!(
            r"
            module app;

            struct Item {{ mut id: i32; }}

            struct Pair {{ mut left: Item; mut right: Item; }}

            async func pause() {{}}

            async func change(pos item: &mut Item)
            {{
                await pause();

                item.id += 1;
            }}

            async func read(pos item: &Item) -> i32
            {{
                await pause();

                return item.id;
            }}

            func eat(pos item: Item) {{}}

            func make() -> Item {{ return {{ id = 1 }}; }}

            {body}"
        );

        assert_source_errors(&source, expected, body);
    }
}

/// Runs statements that share `pair` with a task.
fn assert_shared(cases: &[(&str, &[(DiagnosticKind, &str)])]) {
    for (statements, expected) in cases {
        let body = format!(
            r"async func run()
            {{
                let mut pair: Pair = {{ left = make(), right = make() }};

                {statements}
            }}"
        );

        assert_errors(&[(&body, expected)]);
    }
}

#[test]
fn a_value_that_a_task_uses_is_not_touched_until_the_join() {
    assert_shared(&[
        (
            "let task = change(&mut pair.left).start(); let id = pair.left.id; _ = await task.join();",
            &[(CheckingConflictingBorrow, "pair.left.id")],
        ),
        (
            "let task = change(&mut pair.left).start(); _ = await task.join(); let id = pair.left.id;",
            &[],
        ),
        (
            "let task = change(&mut pair.left).start(); let id = pair.right.id; _ = await task.join();",
            &[],
        ),
        (
            "let task = read(&pair.left).start(); let id = pair.left.id; _ = await task.join();",
            &[],
        ),
        (
            "let task = read(&pair.left).start(); eat(pair.left); _ = await task.join();",
            &[(CheckingConflictingBorrow, "pair.left")],
        ),
        (
            "let task = read(&pair.left).start(); eat(pair.right); _ = await task.join();",
            &[],
        ),
    ]);
}

#[test]
fn two_tasks_never_share_a_value_that_one_of_them_changes() {
    assert_shared(&[
        (
            "let first = change(&mut pair.left).start(); let second = change(&mut pair.left).start();",
            &[(CheckingConflictingBorrow, "pair.left")],
        ),
        (
            "let first = change(&mut pair.left).start(); let second = read(&pair.left).start();",
            &[(CheckingConflictingBorrow, "pair.left")],
        ),
        (
            "let first = change(&mut pair.left).start(); let second = change(&mut pair.right).start();",
            &[],
        ),
        (
            "let first = read(&pair.left).start(); let second = read(&pair.left).start();",
            &[],
        ),
        (
            "let mut last: Task<unit>? = none; for step in 0..2 { last = change(&mut pair.left).start(); }",
            &[(CheckingConflictingBorrow, "pair.left")],
        ),
    ]);
}

#[test]
fn a_task_or_a_future_never_outlives_what_it_borrows() {
    assert_errors(&[
        (
            "async func run() -> Task<i32> { let item = make(); return read(&item).start(); }",
            &[(CheckingEscapingStorageDependency, "return read(&item).start()")],
        ),
        (
            "func run() -> Future<i32> { let item = make(); return read(&item); }",
            &[(CheckingEscapingStorageDependency, "return read(&item)")],
        ),
        (
            "async func run() { let mut last: Task<i32>? = none; { let item = make(); last = read(&item).start(); } }",
            &[(CheckingEscapingStorageDependency, "&item")],
        ),
        (
            "async func run(pos item: &Item) -> Task<i32> { return read(item).start(); }",
            &[],
        ),
        ("func run(pos item: &Item) -> Future<i32> { return read(item); }", &[]),
    ]);
}
