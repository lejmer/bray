//! `total` function values that could lead back to themselves through their own inputs or through a static.

use bray_diagnostics::{DiagnosticKind, DiagnosticLabelKind, DiagnosticNoteKind};

use crate::test_support::compilation;

fn reported(declarations: &str) -> Vec<DiagnosticKind> {
    let source = format!("module app;\n{declarations}");
    let application = compilation(&source);

    application
        .check_diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.kind())
        .collect()
}

fn assert_errors(kind: DiagnosticKind, cases: &[(&str, usize)]) {
    for (declarations, count) in cases {
        assert_eq!(reported(declarations), vec![kind; *count], "{declarations}");
    }
}

#[test]
fn a_type_with_a_total_function_that_takes_it_is_reported_with_a_way_out() {
    let application = compilation("module app; struct Step { run: func(pos step: &Step) executes(total); }");
    let diagnostics = application.check_diagnostics();

    bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingSelfTakingTotalFunction);

    let error = diagnostics.iter().next().expect("the type has one error");

    assert_eq!(error.labels()[0].kind(), DiagnosticLabelKind::SelfTakingTotalFunction);
    assert_eq!(error.notes()[0].kind(), DiagnosticNoteKind::DropTotalOrTakeAnotherType);
}

#[test]
fn a_total_function_that_takes_its_type_is_found_through_other_types() {
    assert_errors(
        DiagnosticKind::CheckingSelfTakingTotalFunction,
        &[
            ("struct Step { run: func(pos step: Step) executes(total); }", 1),
            ("struct Step { run: func(pos step: DataPointer<Step>) executes(total); }", 1),
            ("struct Step { run: func(pos steps: &[Step]) executes(total); }", 1),
            ("struct Step { run: const func(pos step: &Step); }", 1),
            ("struct Step { run: (func(pos step: &Step) executes(total))?; }", 1),
            ("struct Step { make: func() -> func(pos step: &Step) executes(total); }", 1),
            (
                "struct Step { run: func(pos step: &Step, count: u32) when(count > 0) { executes(total) }; }",
                1,
            ),
            (
                "union Choice { Leaf; Node(run: func(pos choice: &Choice) executes(total)); }",
                1,
            ),
            (
                "struct Run<T> { run: func(pos value: &T) executes(total); } struct Step { run: Run<Step>; }",
                1,
            ),
            // Each type of the cycle leads to the function and is an input of it.
            (
                r#"
                struct Outer { inner: Inner?; }
                struct Inner { run: func(pos outer: &mut Outer) executes(total); }
                "#,
                2,
            ),
            // The parts of the type never end, but its larger versions add nothing new.
            (
                r#"
                struct Step<T>
                {
                    next: (&Step<(T,)>)?;
                    run: func(pos step: &Step<T>) executes(total);
                }
                "#,
                2,
            ),
        ],
    );
}

#[test]
fn a_trait_view_has_a_function_for_each_method() {
    assert_errors(
        DiagnosticKind::CheckingSelfTakingTotalFunction,
        &[
            ("trait Step { func step(pos other: &view Step) executes(total); }", 1),
            (
                "trait Step { func step(pos other: &view Step, count: u32) when(count > 0) { executes(total) }; }",
                1,
            ),
            (
                r#"
                trait Visit { func visit(pos visited: &Visited) executes(total); }
                struct Visited { visitor: &view Visit; }
                "#,
                2,
            ),
            (
                r#"
                trait Take<T> { func take(pos value: &T) executes(total); }
                struct Taken { taker: &view Take<Taken>; }
                "#,
                1,
            ),
        ],
    );
}

#[test]
fn a_function_value_that_cannot_reach_itself_is_accepted() {
    for declarations in [
        "struct Step { run: func(pos step: &Step); }",
        "struct Step { run: func(pos step: &Step) executes(pure); }",
        "struct Step { make: func(pos size: u32) -> Step executes(total); }",
        "struct Run<T> { run: func(pos value: &T) executes(total); } struct Step { run: Run<u32>; }",
        r#"
        struct Inner { value: u32; }
        struct Outer { inner: Inner; run: func(pos inner: &Inner) executes(total); }
        "#,
        "trait Step { func step(pos other: &view Step); }",
        // A view can't call a method that names the implementing type.
        "trait Same { func size() -> usize executes(total); func unchanged(pos other: &Self) -> bool executes(total); }",
        "trait Copy { func copy() -> &view Copy executes(total); }",
    ] {
        assert_eq!(reported(declarations), [], "{declarations}");
    }
}

#[test]
fn a_static_leads_to_the_functions_that_its_initializer_names() {
    // A static can't hold a function yet, which the check of its value reports.
    let unproven = |declarations: &str| {
        reported(declarations)
            .into_iter()
            .filter(|kind| *kind == DiagnosticKind::CheckingExecutionGuaranteeNotProven)
            .count()
    };

    for (declarations, count) in [
        (
            "static HOOK: func() executes(total) = spin; func spin() executes(total) { HOOK(); }",
            1,
        ),
        (
            r#"
                struct Hooks { first: func() executes(total); count: u32; }

                static HOOKS: Hooks = Hooks { first = spin, count = 1 };

                func spin() executes(total) { let first: func() executes(total) = HOOKS.first; first(); }
                "#,
            1,
        ),
        // The initializer names the function through a call.
        (
            r#"
                static HOOK: func() executes(total) = pick();

                const func pick() -> func() executes(total) { return spin; }

                func spin() executes(total) { HOOK(); }
                "#,
            1,
        ),
        // One error for the whole cycle.
        (
            r#"
                static FIRST: func() executes(total) = second;
                static SECOND: func() executes(total) = first;

                func first() executes(total) { FIRST(); }
                func second() executes(total) { SECOND(); }
                "#,
            1,
        ),
    ] {
        assert_eq!(unproven(declarations), count, "{declarations}");
    }

    for declarations in [
        "static HOOK: func() executes(total) = quiet; func quiet() executes(total) {} func run() executes(total) { HOOK(); }",
        "static HOOK: func() = spin; func spin() { HOOK(); }",
        "static COUNT: u32 = 3; func count() -> u32 executes(total) { return COUNT; }",
    ] {
        assert_eq!(unproven(declarations), 0, "{declarations}");
    }
}
