//! `yield`, `break` and `continue` need a region around them that takes them.

use bray_diagnostics::{DiagnosticBag, DiagnosticKind};
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

/// Returns the diagnostics of a function with a body.
fn diagnostics_of(body: &str) -> DiagnosticBag {
    compilation(&format!("module app; func example() {{ {body} }}"))
        .check_diagnostics()
        .clone()
}

#[test]
fn a_yield_needs_a_region_that_takes_its_value() {
    for body in [
        "yield true;",
        "yield;",
        "let mut n: i32 = 0; while n < 3 { n += 1; yield n; }",
        "loop { yield 1; }",
        "for value in 0..3 { yield value; }",
        "let act = lambda () { yield 1; }; act();",
    ] {
        let diagnostics = diagnostics_of(body);

        assert_eq!(diagnostics.iter().count(), 1, "{body}: {diagnostics:?}");
        assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::BindingYieldWithoutRegion);
    }
}

#[test]
fn a_break_or_continue_needs_a_loop_in_the_same_body() {
    for body in [
        "break;",
        "break 1;",
        "continue;",
        "if true { break; }",
        "loop { let act = lambda () { break; }; act(); break; }",
    ] {
        let diagnostics = diagnostics_of(body);

        assert_eq!(diagnostics.iter().count(), 1, "{body}: {diagnostics:?}");
        assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::BindingLoopControlOutsideLoop);
    }
}

#[test]
fn a_transfer_reaches_a_region_around_a_loop_or_a_block() {
    for body in [
        "let value: i32 = { loop { yield 1; } }; assert(value == 1);",
        "let value: i32 = { yield 1; }; assert(value == 1);",
        "loop { if true { break; } else { continue; } }",
        "let act = lambda () { loop { break; } }; act();",
    ] {
        let diagnostics = diagnostics_of(body);

        assert!(diagnostics.is_empty(), "{body}: {diagnostics:?}");
    }
}
