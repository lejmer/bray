//! What a generator borrows after it has produced its elements.

use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

/// Checks a function body against the kind of its errors, or as valid without one.
fn assert_body(body: &str, error: Option<DiagnosticKind>) {
    let application = compilation(&format!(
        "module app; struct Item {{ mut id: i32; }} func check() -> i32 {{ let mut sum: i32 = 0; {body} return sum; }}"
    ));

    let diagnostics = application.check_diagnostics();

    match error {
        Some(kind) => assert_goal_state_diagnostic_kind(diagnostics, kind),
        None => assert!(!diagnostics.has_errors(), "{body}: {diagnostics:#?}"),
    }
}

/// A generator produces all of its elements before anything can iterate over it.
#[test]
fn a_generator_borrows_only_what_its_elements_borrow() {
    for (body, last_use, valid) in [
        ("each r in refs { yield r; }", "for r in kept { sum = sum + r.id; }", false),
        ("each r in refs { yield r.id; }", "for id in kept { sum = sum + id; }", true),
        ("each n in 0..2 { yield a.id; }", "for id in kept { sum = sum + id; }", true),
        ("each n in 0..2 { yield &a; }", "for r in kept { sum = sum + r.id; }", false),
    ] {
        assert_body(
            &format!(
                r#"
                let mut a: Item = {{ id = 1 }};
                let refs: [&Item; 1] = [&a];
                let kept = {{ {body} }};

                a.id = 5;

                {last_use}
                "#
            ),
            (!valid).then_some(DiagnosticKind::CheckingConflictingBorrow),
        );
    }
}

/// The storage of one element ends before the generator goes on to the next one.
#[test]
fn a_generator_yields_no_borrow_of_storage_that_belongs_to_one_element() {
    for body in [
        "each n in 0..2 { yield &n; }",
        "each n in 0..2 { let copy = n; yield &copy; }",
        "each n in 0..2 { let copy = n; each m in 0..2 { yield &copy; } }",
    ] {
        assert_body(
            &format!("let kept = {{ {body} }}; for r in kept {{ sum = sum + r.*; }}"),
            Some(DiagnosticKind::CheckingEscapingStorageDependency),
        );

        assert_body(
            &format!("let kept = {{ {} }}; for r in kept {{ sum = sum + r; }}", body.replace('&', "")),
            None,
        );
    }

    assert_body(
        "let kept: [&i32; 2] = [each n in 0..2 { let copy: i32 = 1; yield &copy; }]; sum = kept[0].*;",
        Some(DiagnosticKind::CheckingEscapingStorageDependency),
    );
}
