use crate::test_support::compilation;
use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind};
use bray_testing::assert_goal_state_diagnostic_kind;

fn source(clauses: &str, body: &str) -> String {
    format!(
        r#"module app;

        func both(pos left: &mut i32, pos right: &mut i32) {{ left.* = 1; right.* = 2; }}
        func halves(pos left: &mut [i32], pos right: &mut [i32]) {{}}
        func one_and_rest(pos one: &mut i32, pos rest: &mut [i32]) {{}}

        func subject(pos xs: &mut [i32], first: usize, second: usize)
            requires(first < xs.length(), second < xs.length(){clauses})
        {{
            {body}
        }}"#
    )
}

fn assert_accepted(cases: &[(&str, &str)]) {
    for (clauses, body) in cases {
        let application = compilation(&source(clauses, body));
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{body}: {diagnostics:#?}");
    }
}

/// Checks that each body has a conflicting borrow, and whether the error says how to show that elements differ.
fn assert_conflicts(cases: &[(&str, &str, bool)]) {
    for (clauses, body, has_hint) in cases {
        let application = compilation(&source(clauses, body));
        let diagnostics = application.check_diagnostics();

        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingConflictingBorrow);

        let hints = diagnostics
            .iter()
            .flat_map(|diagnostic| diagnostic.notes())
            .any(|note| note.kind() == DiagnosticNoteKind::ShowElementsDiffer);

        assert_eq!(hints, *has_hint, "{body}: {diagnostics:#?}");
    }
}

#[test]
fn elements_and_ranges_that_differ_can_be_borrowed_together() {
    assert_accepted(&[
        ("", "halves(&mut xs[..first], &mut xs[first..]);"),
        ("", "if first <= second { halves(&mut xs[..first], &mut xs[second..]); }"),
        ("", "if first < second { one_and_rest(&mut xs[first], &mut xs[second..]); }"),
        ("", "one_and_rest(&mut xs[first], &mut xs[..first]);"),
        (", first != second", "both(&mut xs[first], &mut xs[second]);"),
        ("", "if first < second { both(&mut xs[first], &mut xs[second]); }"),
        (
            "",
            "if first != second { let left = &mut xs[first]; xs[second] = 3; left.* = 4; }",
        ),
        (
            "",
            "let mut own: [i32; 4] = [1, 2, 3, 4]; halves(&mut own[..2], &mut own[2..]);",
        ),
        (
            "",
            "let mut own: [i32; 4] = [1, 2, 3, 4]; one_and_rest(&mut own[0], &mut own[1..]);",
        ),
        (
            "",
            "let mut place: usize = 0;
             while place < first { both(&mut xs[place], &mut xs[place + 1]); place = place + 1; }",
        ),
    ]);
}

#[test]
fn elements_and_ranges_that_may_be_the_same_conflict() {
    assert_conflicts(&[
        ("", "both(&mut xs[first], &mut xs[second]);", true),
        ("", "halves(&mut xs[..first], &mut xs[second..]);", true),
        ("", "one_and_rest(&mut xs[first], &mut xs[..second]);", true),
        (
            "",
            "if first <= second { one_and_rest(&mut xs[first], &mut xs[second..]); }",
            true,
        ),
        (", first == second", "both(&mut xs[first], &mut xs[second]);", false),
        ("", "both(&mut xs[first], &mut xs[first]);", false),
        ("", "halves(&mut xs[..], &mut xs[first..]);", false),
        (
            "",
            "let mut own: [i32; 4] = [1, 2, 3, 4]; halves(&mut own[..3], &mut own[2..]);",
            false,
        ),
    ]);
}

#[test]
fn an_index_that_changed_since_the_borrow_says_nothing_about_it() {
    assert_conflicts(&[
        // The element that is kept from one turn is the one that the next turn borrows.
        (
            "",
            "let mut other: i32 = 0; let mut kept = &mut other; let mut place: usize = 0;
             while place < first
             {
                 let next = &mut xs[place]; both(kept, next); kept = &mut xs[place + 1]; place = place + 1;
             }",
            true,
        ),
        (
            "",
            "let mut other: i32 = 0; let mut kept = &mut other; let mut place: usize = 0;
             while place + 1 < first
             {
                 let next = &mut xs[place..first][0]; both(kept, next);
                 kept = &mut xs[place..first][1]; place = place + 1;
             }",
            true,
        ),
    ]);
}
