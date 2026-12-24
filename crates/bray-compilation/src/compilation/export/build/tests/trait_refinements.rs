use bray_diagnostics::DiagnosticKind;
use bray_testing::{assert_goal_state_diagnostic_kind, assert_goal_state_diagnostic_outcome};

use super::fixtures::{compilation, execution_consumer, export, implementation_dependency};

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

#[test]
fn a_refinement_can_name_the_constants_and_predicates_of_another_package() {
    let provider = compilation(
        r#"
            module api;

            trait Sized<const N: usize>
            {
                const LIMIT: usize;

                predicate ok(size: usize);

                func size() -> usize;
                func room(pos bytes: [u8; N]) -> usize;
            }

            trait Source<X, B>
            {
                func next(pos step: X, pos other: B) -> X?;
            }

            trait SmallSized<const M: usize> = Sized<M>
            {
                func size() -> usize
                    ensures(result < LIMIT, ok(result));

                func room(pos bytes: [u8; N]) -> usize
                    ensures(result < N);
            }
        "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (contract, is_met) in [("result < 4", true), ("result < 5", false)] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
                    module app;

                    using example.package.api;

                    trait OwnSized = example.package.api.Sized<4>
                    {{
                        func size() -> usize
                            ensures(result < LIMIT, ok(result));

                        func room(pos bytes: [u8; N]) -> usize
                            ensures(result < N);
                    }}

                    trait Numbers = example.package.api.Source<u32, bool>
                    {{
                        func next(pos step: X, pos other: B) -> X;
                    }}

                    struct Bag
                    {{
                    }}

                    impl Bag(example.package.api.Source<u32, bool>)
                    {{
                        func next(pos step: u32, pos other: bool) -> u32
                        {{
                            return step;
                        }}
                    }}

                    func next<S>(pos value: &S) -> u32
                        with(S: Numbers)
                    {{
                        return value.next(3, true);
                    }}

                    func use_next(pos bag: &Bag) -> u32
                    {{
                        return next(&bag.*);
                    }}

                    impl Bag(example.package.api.Sized<4>)
                    {{
                        const LIMIT: usize = 4;

                        predicate ok(size: usize) = size < 4;

                        func size() -> usize
                            ensures({contract})
                        {{
                            return 3;
                        }}

                        func room(pos bytes: [u8; 4]) -> usize
                            ensures({contract})
                        {{
                            return 2;
                        }}
                    }}

                    func own<S>(pos value: &S) -> usize
                        with(S: OwnSized)
                    {{
                        return value.size() + value.room([1, 2, 3, 4]);
                    }}

                    func imported<S>(pos value: &S) -> usize
                        with(S: example.package.api.SmallSized<4>)
                    {{
                        return value.size() + value.room([1, 2, 3, 4]);
                    }}

                    func use_bag(pos bag: &Bag) -> usize
                    {{
                        return own(&bag.*) + imported(&bag.*);
                    }}
                "#
            ),
        );

        let diagnostics = consumer.check_diagnostics();

        if is_met {
            assert!(!diagnostics.has_errors(), "{diagnostics:?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingNoApplicableCandidate);
        }
    }
}

#[test]
fn an_implementation_of_another_package_can_promise_a_present_result() {
    let provider = compilation(
        r#"
            module api;

            trait Shape
            {
                func sides() -> usize?;
            }

            trait KnownShape = Shape
            {
                func sides() -> usize;
            }

            struct Line
            {
            }

            impl LineShape = Line(Shape)
            {
                func sides() -> usize?
                    ensures(result matches ?_)
                {
                    return 1;
                }
            }

            struct Blob
            {
            }

            impl BlobShape = Blob(Shape)
            {
                func sides() -> usize?
                {
                    return none;
                }
            }

            struct Frame<S>
            {
                inner: S;
            }

            impl FrameShape = Frame<S>(Shape)
                with(S: Shape)
            {
                func sides() -> usize?
                    when(S: KnownShape)
                    {
                        ensures(result matches ?_)
                    }
                {
                    return self.inner.sides();
                }
            }
        "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (shape, is_met) in [
        ("Line", true),
        ("Blob", false),
        ("Frame<Line>", true),
        ("Frame<Frame<Line>>", true),
        ("Frame<Blob>", false),
    ] {
        let source = format!(
            r#"
                module app;

                using example.package.api;
                using example.package.api.LineShape;
                using example.package.api.BlobShape;
                using example.package.api.FrameShape;

                func known<S>(pos shape: &S) -> usize
                    with(S: API.KnownShape)
                {{
                    return shape.sides();
                }}

                func use_shape(pos shape: &{}) -> usize
                {{
                    return known(&shape.*);
                }}
            "#,
            shape
                .replace("Line", "API.Line")
                .replace("Blob", "API.Blob")
                .replace("Frame", "API.Frame")
        )
        .replace("API", "example.package.api");

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        if is_met {
            assert!(!diagnostics.has_errors(), "{shape}: {diagnostics:?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingNoApplicableCandidate);
        }
    }
}

#[test]
fn a_wrong_restated_member_of_another_package_is_reported() {
    for (member, expected) in [
        (
            "func area(pos scale: usize) -> bool;",
            DiagnosticKind::CheckingIncompatibleTraitFulfillment,
        ),
        (
            "func area(pos scale: usize = 1) -> usize;",
            DiagnosticKind::CheckingIncompatibleTraitFulfillment,
        ),
        ("func name() -> usize;", DiagnosticKind::CheckingExtraTraitFulfillment),
    ] {
        assert_consumer(&format!("trait WrongShape = API.Shape {{ {member} }}"), Some(expected));
    }

    assert_consumer(
        "trait SmallerShape = API.SmallShape { func sides() -> usize; }",
        Some(DiagnosticKind::CheckingRefinementOfRefinement),
    );
}

#[test]
fn a_restated_postcondition_of_another_package_has_to_be_met() {
    let provider = compilation(
        r#"
            module api;

            trait Shape
            {
                func sides() -> usize
                    executes(total)
                    ensures(result > 0);
            }

            trait SmallShape = Shape
            {
                func sides() -> usize
                    executes(total)
                    ensures(result > 0, result < 3);
            }

            struct Line
            {
            }

            impl LineShape = Line(Shape)
            {
                func sides() -> usize
                    executes(total)
                    ensures(result == 1)
                {
                    return 1;
                }
            }

            struct Square
            {
            }

            impl SquareShape = Square(Shape)
            {
                func sides() -> usize
                    executes(total)
                    ensures(result == 4)
                {
                    return 4;
                }
            }
        "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (shape, is_met) in [
        ("example.package.api.Line", true),
        ("example.package.api.Square", false),
        ("OwnLine", true),
        ("OwnSquare", false),
    ] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
                    module app;

                    using example.package.api;
                    using example.package.api.LineShape;
                    using example.package.api.SquareShape;

                    struct OwnLine
                    {{
                    }}

                    impl OwnLine(example.package.api.Shape)
                    {{
                        func sides() -> usize
                            executes(total)
                            ensures(result > 0, result < 3)
                        {{
                            return 1;
                        }}
                    }}

                    struct OwnSquare
                    {{
                    }}

                    impl OwnSquare(example.package.api.Shape)
                    {{
                        func sides() -> usize
                            executes(total)
                            ensures(result > 0)
                        {{
                            return 4;
                        }}
                    }}

                    func small<S>(pos shape: &S) -> usize
                        with(S: example.package.api.SmallShape)
                    {{
                        return shape.sides();
                    }}

                    func use_shape(pos shape: &{shape}) -> usize
                    {{
                        return small(&shape.*);
                    }}
                "#
            ),
        );

        let diagnostics = consumer.check_diagnostics();

        if is_met {
            assert!(!diagnostics.has_errors(), "{shape}: {diagnostics:?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingNoApplicableCandidate);
        }
    }
}

#[test]
fn a_refinement_of_one_application_exports_its_constant_arguments() {
    let provider = compilation(
        r#"
            module api;

            trait Grid<const WIDTH: usize>
            {
                func column(pos offset: usize = 0) -> usize;
            }

            trait PairGrid = Grid<2>
            {
                func column(pos offset: usize = WIDTH) -> usize
                    ensures(result < WIDTH);
            }
        "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (bound, error) in [
        (2, None),
        (1, Some(DiagnosticKind::CheckingPostconditionNotProven)),
    ] {
        let source = format!(
            r#"
                module app;

                using example.package.api;

                func column<G>(pos grid: &G) -> usize
                    with(G: example.package.api.PairGrid)
                    ensures(result < {bound})
                {{
                    return grid.column();
                }}
            "#
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_goal_state_diagnostic_outcome(consumer.check_diagnostics(), error, &source);
    }
}

#[test]
fn a_guard_that_repeats_a_requirement_of_another_package_still_has_to_be_met() {
    const NOT_PROVEN: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingPostconditionNotProven);

    for (requirement, promise) in [
        ("n > 0", "result == 1"),
        ("n > 0, n < 9", "result == 1"),
        ("assert(n > 0)", "result == 1"),
        ("n > 0", "assert(result == 1)"),
    ] {
        let provider = compilation(&format!(
            r#"
            module api;

            trait Shape
            {{
                func sides(pos n: i32) -> i32
                    requires({requirement})
                    when(n > 0)
                    {{
                        ensures({promise})
                    }};
            }}
        "#
        ));

        assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

        for (own, value, expected) in [
            ("", 2, NOT_PROVEN),
            ("when(n > 0) { ensures(result == 1) }", 1, None),
        ] {
            let source = format!(
                r#"
                module app;

                using example.package.api;

                struct Line
                {{
                }}

                impl Line(example.package.api.Shape)
                {{
                    func sides(pos n: i32) -> i32
                        {own}
                    {{
                        return {value};
                    }}
                }}
            "#
            );

            let consumer = execution_consumer(&provider, &source);

            assert_goal_state_diagnostic_outcome(
                consumer.check_diagnostics(),
                expected,
                format!("{requirement} {promise} {own}"),
            );
        }
    }
}

#[test]
fn an_implementation_of_another_package_keeps_the_asserted_conditions_of_its_trait() {
    let provider = compilation(
        r#"
            module api;

            trait Limited<const LIMIT: i32>
            {
                func same(pos n: i32) -> i32
                    requires(assert(n != 0))
                    ensures(assert(n < LIMIT));
            }

            struct Part<const SIZE: i32>
            {
            }

            impl PartLimited = Part<SIZE>(Limited<SIZE>)
            {
                func same(pos n: i32) -> i32
                {
                    return n;
                }
            }

            func part() -> Part<9>
            {
                return Part<9> {};
            }
        "#,
    );

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
            module app;

            using example.package.api;
            using example.package.api.PartLimited;

            func main() -> i32
            {
                return through_part(3);
            }

            func through_part(pos n: i32) -> i32
            {
                let part = example.package.api.part();

                return part.same(n);
            }
        "#,
        [implementation_dependency(export(&provider))],
    );

    assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());

    let predicates = consumer
        .codegen_instance_count_for_test(|key| matches!(key, bray_ir::MirUnitKey::Predicate(_)))
        .expect("the conditions of the trait must have code");

    assert_eq!(predicates, 2);
}
