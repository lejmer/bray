use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind};
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::{compilation, lowered_mir, source_function_body_key};

const SHAPES: &str = r#"
    module app;

    trait Shape
    {
        func area(pos scale: usize = 1) -> usize;
        func sides() -> usize?;
    }

    trait SmallShape = Shape
    {
        func sides() -> usize
            executes(pure, total)
            ensures(result < 3);
    }

    struct Line
    {
        length: usize;
    }

    impl Line(Shape)
    {
        func area(pos scale: usize = 1) -> usize
        {
            return self.length;
        }

        func sides() -> usize
            executes(pure, total)
            ensures(result == 1)
        {
            return 1;
        }
    }

    struct Blob
    {
        size: usize;
    }

    impl Blob(Shape)
    {
        func area(pos scale: usize = 1) -> usize
        {
            return self.size;
        }

        func sides() -> usize?
        {
            return none;
        }
    }
"#;

/// Checks functions that use the declarations of `SHAPES`.
fn assert_function(function: &str, expected: Option<DiagnosticKind>) {
    let compilation = compilation(&format!("{SHAPES}{function}"));
    let diagnostics = compilation.check_diagnostics();

    match expected {
        Some(kind) => assert_goal_state_diagnostic_kind(diagnostics, kind),
        None => assert!(!diagnostics.has_errors(), "{function}: {diagnostics:?}"),
    }
}

#[test]
fn a_call_through_a_view_follows_what_the_refinement_restates() {
    assert_function(
        r#"
            func count(pos shape: &view SmallShape) -> usize
                executes(pure, total)
                ensures(result < 3)
            {
                return shape.sides();
            }
        "#,
        None,
    );

    assert_function(
        "func count(pos shape: &view Shape) -> usize { return shape.sides(); }",
        Some(DiagnosticKind::CheckingIncompatibleExpressionType),
    );
}

#[test]
fn a_view_of_a_refinement_calls_the_members_that_it_does_not_restate() {
    assert_function(
        "func measure(pos shape: &view SmallShape) -> usize { return shape.area() + shape.area(2); }",
        None,
    );

    assert_function(
        "func measure(pos shape: &view SmallShape) -> usize ensures(result < 3) { return shape.area(); }",
        Some(DiagnosticKind::CheckingPostconditionNotProven),
    );
}

#[test]
fn only_a_value_that_meets_the_refinement_can_be_viewed() {
    let count = "func count(pos shape: &view SmallShape) -> usize { return shape.sides(); }";

    assert_function(
        &format!("{count} func caller(pos line: &Line) -> usize {{ return count(&line.*); }}"),
        None,
    );

    let source = format!("{SHAPES}{count} func caller(pos blob: &Blob) -> usize {{ return count(&blob.*); }}");
    let compilation = compilation(&source);

    assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingUnmetViewRefinement);

    let error = compilation
        .check_diagnostics()
        .by_kind(DiagnosticKind::CheckingUnmetViewRefinement)
        .next()
        .expect("`Blob` doesn't meet the refinement");

    assert!(
        error
            .notes()
            .iter()
            .any(|note| note.kind() == DiagnosticNoteKind::MeetTraitRefinement)
    );

    for (required, expected) in [
        ("SmallShape", None),
        ("Shape", Some(DiagnosticKind::CheckingUnmetViewRefinement)),
    ] {
        assert_function(
            &format!(
                "{count} func caller<S>(pos shape: &S) -> usize with(S: {required}) {{ return count(&shape.*); }}"
            ),
            expected,
        );
    }
}

#[test]
fn a_view_of_a_refinement_reads_the_result_that_the_trait_member_returns() {
    let source = format!("{SHAPES}func count(pos shape: &view SmallShape) -> usize {{ return shape.sides(); }}");
    let compilation = compilation(&source);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let lowered = compilation
        .lowered_unit(source_function_body_key(&compilation, "count"))
        .expect("fixture bodies must lower");

    // The function in the table returns a `usize?`.
    assert!(super::trait_refinements::calls_optional_result(
        &compilation,
        lowered_mir(&lowered)
    ));
}

#[test]
fn code_that_relies_on_a_present_result_is_told_to_require_a_refinement() {
    let notes = |function: &str| {
        let compilation = compilation(&format!("{SHAPES}{function}"));

        let error = compilation
            .check_diagnostics()
            .by_kind(DiagnosticKind::CheckingIncompatibleExpressionType)
            .next()
            .unwrap_or_else(|| panic!("`{function}` treats a `usize?` as a `usize`"));

        error.notes().iter().map(|note| note.kind()).collect::<Vec<_>>()
    };

    let hint = [DiagnosticNoteKind::RequirePresentTraitResult];

    assert_eq!(
        notes("func count<S>(pos shape: &S) -> usize with(S: Shape) { return shape.sides(); }"),
        hint
    );

    assert_eq!(
        notes("func count(pos shape: &view Shape) -> usize { return shape.sides(); }"),
        hint
    );

    // Nothing can be required of a type that is already known.
    assert_eq!(notes("func count(pos shape: &Blob) -> usize { return shape.sides(); }"), []);
    assert_eq!(notes("func count(pos sides: usize?) -> usize { return sides; }"), []);
}

#[test]
fn a_generic_caller_that_requires_only_the_refined_trait_does_not_meet_the_refinement() {
    let count = "func count<S>(pos shape: &S) -> usize with(S: SmallShape) { return shape.sides(); }";

    let source =
        format!("{SHAPES}{count} func caller<S>(pos shape: &S) -> usize with(S: Shape) {{ return count(shape); }}");

    let compilation = compilation(&source);
    let diagnostics = compilation.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingNoApplicableCandidate);

    let notes = diagnostics
        .errors()
        .flat_map(|error| error.notes().iter().map(|note| note.kind()))
        .collect::<Vec<_>>();

    assert_eq!(notes, [DiagnosticNoteKind::MeetTraitRefinement]);

    assert_function(
        &format!("{count} func caller(pos shape: &view Shape) -> usize {{ return count(shape); }}"),
        Some(DiagnosticKind::CheckingNoApplicableCandidate),
    );
}

#[test]
fn every_form_of_view_shows_the_refinement() {
    let sides = "func sides(pos shape: &view SmallShape) -> usize { return shape.sides(); }";

    for form in ["&mut view", "box view"] {
        let count = format!("func count(pos shape: {form} SmallShape) -> usize {{ return shape.sides(); }}");

        assert_function(&format!("{count} {sides}"), None);
    }

    for (shape, expected) in [
        ("Line { length = 1 }", None),
        ("Blob { size = 1 }", Some(DiagnosticKind::CheckingUnmetViewRefinement)),
    ] {
        assert_function(
            &format!(
                "{sides} func caller() -> usize {{ let shape: box view SmallShape = box({shape}); return shape.sides(); }}"
            ),
            expected,
        );

        assert_function(
            &format!(
                r#"
                    func count(pos shape: &mut view SmallShape) -> usize {{ return shape.sides(); }}

                    func caller() -> usize
                    {{
                        let mut shape = {shape};

                        return count(&mut shape);
                    }}
                "#
            ),
            expected,
        );
    }
}

#[test]
fn a_built_in_refinement_can_be_viewed() {
    let compared =
        "func compared(pos left: &view TotalOrder<TYPE>, pos right: &TYPE) -> Ordering { return left.compare(right); }";

    for (ty, expected) in [
        ("i32", None),
        ("r64", Some(DiagnosticKind::CheckingUnmetViewRefinement)),
    ] {
        assert_function(
            &format!("{compared} func caller(pos left: &TYPE, pos right: &TYPE) -> Ordering {{ return compared(&left.*, right); }}")
                .replace("TYPE", ty),
            expected,
        );
    }
}

#[test]
fn an_asynchronous_member_of_a_view_returns_the_present_result() {
    let feed = r#"
        trait Feed with(transferable<Self>()) { async func next() -> usize?; }

        trait EndlessFeed = Feed { async func next() -> usize ensures(result < 3); }

        struct Tap {}

        impl Tap(Feed)
        {
            async func next() -> usize ensures(result < 3) { return 1; }
        }
    "#;

    assert_function(
        &format!(
            r#"
                {feed}

                async func read(pos feed: &view EndlessFeed) -> usize ensures(result < 3) {{ return await feed.next(); }}

                async func caller(pos tap: &Tap) -> usize {{ return await read(&tap.*); }}
            "#
        ),
        None,
    );

    let source =
        format!("{SHAPES}{feed} async func read(pos feed: &view Feed) -> usize {{ return await feed.next(); }}");

    let compilation = compilation(&source);

    let notes = compilation
        .check_diagnostics()
        .by_kind(DiagnosticKind::CheckingIncompatibleExpressionType)
        .flat_map(|error| error.notes().iter().map(|note| note.kind()))
        .collect::<Vec<_>>();

    assert_eq!(notes, [DiagnosticNoteKind::RequirePresentTraitResult]);
}

#[test]
fn a_member_that_calls_itself_through_a_view_of_a_refinement_does_not_end() {
    assert_function(
        r#"
            struct Loop {}

            impl Loop(Shape)
            {
                func area(pos scale: usize = 1) -> usize { return 1; }

                func sides() -> usize
                    executes(pure, total)
                    ensures(result < 3)
                {
                    let shape: &view SmallShape = &self;

                    return shape.sides();
                }
            }
        "#,
        Some(DiagnosticKind::CheckingExecutionGuaranteeNotProven),
    );
}

#[test]
fn a_view_uses_the_default_that_the_refinement_restates() {
    let compilation = compilation(
        r#"
            module app;

            trait Shape
            {
                func area(pos scale: usize = 1) -> usize;
            }

            trait WideShape = Shape
            {
                func area(pos scale: usize = 2) -> usize;
            }

            struct Line
            {
            }

            impl Line(Shape)
            {
                func area(pos scale: usize = 1) -> usize
                {
                    return scale;
                }
            }

            func area(pos shape: &view WideShape) -> usize
            {
                return shape.area();
            }

            func use_area(pos line: &Line) -> usize
            {
                return area(&line.*);
            }
        "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn a_view_of_a_refinement_with_a_wrong_member_reports_the_member() {
    for (member, expected) in [
        (
            "func area(pos scale: usize = 1) -> usize;",
            DiagnosticKind::CheckingIncompatibleTraitFulfillment,
        ),
        (
            "func area(pos scale: usize, pos extra: usize = 1) -> usize;",
            DiagnosticKind::CheckingIncompatibleTraitFulfillment,
        ),
        (
            "func area(pos scale: usize) -> usize; func name() -> usize;",
            DiagnosticKind::CheckingExtraTraitFulfillment,
        ),
    ] {
        for call in ["shape.area(1)", "shape.area()", "shape.name()"] {
            let source = format!(
                r#"
                    module app;

                    trait Shape
                    {{
                        func area(pos scale: usize) -> usize;
                    }}

                    trait WrongShape = Shape
                    {{
                        {member}
                    }}

                    struct Line
                    {{
                    }}

                    impl Line(Shape)
                    {{
                        func area(pos scale: usize) -> usize
                        {{
                            return scale;
                        }}
                    }}

                    func viewed(pos shape: &view WrongShape) -> usize
                    {{
                        return {call};
                    }}

                    func called<S>(pos shape: &S) -> usize
                        with(S: WrongShape)
                    {{
                        return {call};
                    }}

                    func use_both(pos line: &Line) -> usize
                    {{
                        return viewed(&line.*) + called(&line.*);
                    }}
                "#
            );

            let compilation = compilation(&source);
            let diagnostics = compilation.check_diagnostics();

            assert!(
                diagnostics.iter().any(|diagnostic| diagnostic.kind() == expected),
                "{member} {call}: {diagnostics:?}"
            );
        }
    }
}

#[test]
fn a_restated_contract_about_self_takes_the_member_out_of_the_view() {
    let source = |call: &str| {
        format!(
            r#"
                module app;

                trait Sized
                {{
                    const LIMIT: usize;

                    func size() -> usize;
                    func other() -> usize;
                }}

                trait SmallSized = Sized
                {{
                    func size() -> usize
                        ensures(result < LIMIT);
                }}

                struct Bag
                {{
                }}

                impl Bag(Sized)
                {{
                    const LIMIT: usize = 4;

                    func size() -> usize
                        ensures(result < 4)
                    {{
                        return 3;
                    }}

                    func other() -> usize
                    {{
                        return 9;
                    }}
                }}

                func viewed(pos value: &view SmallSized) -> usize
                {{
                    return value.{call}();
                }}

                func use_bag(pos bag: &Bag) -> usize
                {{
                    return viewed(&bag.*);
                }}
            "#
        )
    };

    let allowed = compilation(&source("other"));

    assert!(!allowed.check_diagnostics().has_errors(), "{:?}", allowed.check_diagnostics());

    assert_goal_state_diagnostic_kind(
        compilation(&source("size")).check_diagnostics(),
        DiagnosticKind::CheckingNoApplicableCandidate,
    );
}
