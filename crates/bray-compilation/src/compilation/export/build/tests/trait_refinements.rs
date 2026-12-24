use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use super::fixtures::{compilation, execution_consumer};

const API: &str = r#"
    module api;

    trait Shape
    {
        func area(pos scale: usize) -> usize;
        func sides() -> usize?;
    }

    trait SmallShape = Shape
    {
        func area(pos scale: usize) -> usize
            executes(pure, total)
            ensures(result < 3);

        func sides() -> usize;
    }

    trait Source<T>
    {
        func next() -> T?;
    }

    trait EndlessSource<T>
        with(T: Copyable)
        = Source<T>
    {
        func next() -> T;
    }

    func area_of<S>(pos shape: &S) -> usize
        with(S: SmallShape)
        ensures(result < 3)
    {
        return shape.area(1);
    }
"#;

const SHAPES: &str = r#"
    module app;

    using example.package.api;

    struct Square
    {
        side: usize;
    }

    impl Square(API.Shape)
    {
        func area(pos scale: usize) -> usize
            executes(pure, total)
            ensures(result == 2)
        {
            return 2;
        }

        func sides() -> usize
        {
            return 4;
        }
    }

    struct Blob
    {
        size: usize;
    }

    impl Blob(API.Shape)
    {
        func area(pos scale: usize) -> usize
        {
            return 7_000_000;
        }

        func sides() -> usize?
        {
            return none;
        }
    }
"#;

/// Checks declarations that use the refinement of another package.
fn assert_consumer(source: &str, expected: Option<DiagnosticKind>) {
    let provider = compilation(API);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let source = format!("{SHAPES}{source}").replace("API", "example.package.api");
    let consumer = execution_consumer(&provider, &source);

    match expected {
        Some(kind) => assert_goal_state_diagnostic_kind(consumer.check_diagnostics(), kind),
        None => assert!(
            !consumer.check_diagnostics().has_errors(),
            "{source}: {:?}",
            consumer.check_diagnostics()
        ),
    }
}

#[test]
fn a_type_meets_the_refinement_of_another_package() {
    for (shape, expected) in [
        ("Square", None),
        ("Blob", Some(DiagnosticKind::CheckingNoApplicableCandidate)),
    ] {
        assert_consumer(
            &format!("func measure(pos shape: &{shape}) -> usize {{ return API.area_of(shape); }}"),
            expected,
        );
    }
}

#[test]
fn a_call_follows_what_the_refinement_of_another_package_restates() {
    for (required, expected) in [
        ("SmallShape", None),
        ("Shape", Some(DiagnosticKind::CheckingPostconditionNotProven)),
    ] {
        assert_consumer(
            &format!(
                r#"
                    func measure<S>(pos shape: &S) -> usize
                        with(S: API.{required})
                        ensures(result < 3)
                    {{
                        return shape.area(1);
                    }}
                "#
            ),
            expected,
        );
    }

    assert_consumer(
        "func count<S>(pos shape: &S) -> usize with(S: API.SmallShape) { return shape.sides(); }",
        None,
    );
}

#[test]
fn a_view_shows_the_refinement_of_another_package() {
    for (shape, expected) in [
        ("Square", None),
        ("Blob", Some(DiagnosticKind::CheckingUnmetViewRefinement)),
    ] {
        assert_consumer(
            &format!(
                r#"
                    func measure(pos shape: &view API.SmallShape) -> usize
                        ensures(result < 3)
                    {{
                        return shape.area(shape.sides());
                    }}

                    func caller(pos shape: &{shape}) -> usize
                    {{
                        return measure(&shape.*);
                    }}
                "#
            ),
            expected,
        );
    }
}

#[test]
fn nothing_implements_the_refinement_of_another_package() {
    assert_consumer(
        r#"
            struct Dot {}

            impl Dot(API.SmallShape)
            {
                func area(pos scale: usize) -> usize
                    executes(pure, total)
                    ensures(result < 3)
                {
                    return 0;
                }
            }
        "#,
        Some(DiagnosticKind::CheckingRefinementImplemented),
    );
}

#[test]
fn a_generic_refinement_of_another_package_keeps_its_arguments() {
    let clock = r#"
        struct Clock {}

        impl Clock(API.Source<usize>) { func next() -> usize { return 1; } }

        func read<S>(pos source: &S) -> usize with(S: API.EndlessSource<usize>) { return source.next(); }

        func view_next(pos source: &view API.EndlessSource<usize>) -> usize { return source.next(); }
    "#;

    assert_consumer(
        &format!("{clock} func caller(pos clock: &Clock) -> usize {{ return read(clock) + view_next(&clock.*); }}"),
        None,
    );

    assert_consumer(
        &format!(
            "{clock} func caller<S>(pos source: &S) -> i32 with(S: API.EndlessSource<i32>) {{ return read(source); }}"
        ),
        Some(DiagnosticKind::CheckingNoApplicableCandidate),
    );
}
