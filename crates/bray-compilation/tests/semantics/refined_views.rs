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
        &format!("{count} func caller(pos line: &Line) -> usize {{ return count(line); }}"),
        None,
    );

    let source = format!("{SHAPES}{count} func caller(pos blob: &Blob) -> usize {{ return count(blob); }}");
    let compilation = compilation(&source);

    let error = compilation
        .check_diagnostics()
        .by_kind(DiagnosticKind::CheckingUnavailableOperation)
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
        ("Shape", Some(DiagnosticKind::CheckingUnavailableOperation)),
    ] {
        assert_function(
            &format!("{count} func caller<S>(pos shape: &S) -> usize with(S: {required}) {{ return count(shape); }}"),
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
    assert!(super::trait_refinements::calls_optional_result(&compilation, lowered_mir(&lowered)));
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

    assert_eq!(notes("func count(pos shape: &view Shape) -> usize { return shape.sides(); }"), hint);

    // Nothing can be required of a type that is already known.
    assert_eq!(notes("func count(pos shape: &Blob) -> usize { return shape.sides(); }"), []);
    assert_eq!(notes("func count(pos sides: usize?) -> usize { return sides; }"), []);
}
