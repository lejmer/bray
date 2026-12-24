use bray_diagnostics::DiagnosticKind;
use bray_testing::{assert_goal_state_diagnostic_kind, assert_goal_state_diagnostic_outcome};

use crate::support::fixtures::source_errors;
use crate::test_support::compilation;

const SIZED: &str = r#"
    module app;

    const LIMIT: bool = true;

    trait Sized
    {
        const LIMIT: usize;

        predicate ok(size: usize);

        func size() -> usize;
    }

    trait SmallSized = Sized
    {
        func size() -> usize
            ensures(result < LIMIT);
    }

    trait ValidSized = Sized
    {
        func size() -> usize
            ensures(ok(result));
    }

    func need_small(pos size: usize)
        requires(size < 4)
    {
    }

    func small_size<S>(pos value: &S) -> usize
        with(S: SmallSized)
        ensures(result < S(Sized).LIMIT)
    {
        return value.size();
    }

    func valid_size<S>(pos value: &S) -> usize
        with(S: ValidSized)
        ensures(S(Sized).ok(result))
    {
        return value.size();
    }

    struct Bag
    {
    }
"#;

/// Returns the errors of a `Bag` whose `size` promises `contract`, where `calls` use it.
fn bag_errors(contract: &str, body: &str, calls: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&format!(
        r#"{SIZED}
        impl Bag(Sized)
        {{
            const LIMIT: usize = 4;

            predicate ok(size: usize) = size < 4;

            func size() -> usize
                {contract}
            {{
                return {body};
            }}
        }}

        func use_bag(pos bag: &Bag)
        {{
            {calls}
        }}
    "#
    ))
}

#[test]
fn a_restated_contract_can_name_the_constants_of_the_refined_trait() {
    for contract in [
        "ensures(result < 4)",
        "ensures(result == 3)",
        "ensures(result < LIMIT)",
    ] {
        assert_eq!(bag_errors(contract, "3", "need_small(small_size(&bag.*));"), [], "{contract}");
    }

    for contract in ["ensures(result < 5)", ""] {
        assert_eq!(
            bag_errors(contract, "4", "small_size(&bag.*);"),
            [(DiagnosticKind::CheckingNoApplicableCandidate, "small_size(&bag.*)".to_owned())],
            "{contract}"
        );
    }
}

#[test]
fn a_restated_contract_can_name_the_predicates_of_the_refined_trait() {
    for contract in ["ensures(result < 4)", "ensures(ok(result))"] {
        assert_eq!(bag_errors(contract, "3", "need_small(valid_size(&bag.*));"), [], "{contract}");
    }

    assert_eq!(
        bag_errors("ensures(result < 5)", "4", "valid_size(&bag.*);"),
        [(DiagnosticKind::CheckingNoApplicableCandidate, "valid_size(&bag.*)".to_owned())]
    );
}

#[test]
fn a_restated_member_can_name_the_parameters_of_the_refined_trait() {
    const SOURCE: &str = r#"
        module app;

        trait Source<X>
        {
            func next(pos step: X) -> X?;
        }

        trait EndlessSource<U> = Source<U>
        {
            func next(pos step: X) -> X;
        }

        trait NumberSource = Source<u32>
        {
            func next(pos step: X) -> X;
        }

        trait Buffer<const N: usize>
        {
            func used(pos bytes: [u8; N]) -> usize;
        }

        trait FourBuffer = Buffer<4>
        {
            func used(pos bytes: [u8; N]) -> usize
                ensures(result < N);
        }

        trait OpenBuffer<const M: usize> = Buffer<M>
        {
            func used(pos bytes: [u8; N]) -> usize
                ensures(result < N);
        }

        struct Both
        {
        }

        impl Both(Source<u32>)
        {
            func next(pos step: u32) -> u32
            {
                return step;
            }
        }

        impl Both(Buffer<4>)
        {
            func used(pos bytes: [u8; 4]) -> usize
                ensures(result < LIMIT)
            {
                return 3;
            }
        }

        func need_small(pos size: usize)
            requires(size < 4)
        {
        }

        func next<U, S>(pos source: &S, pos step: U) -> U
            with(S: EndlessSource<U>)
        {
            return source.next(step);
        }

        func four<S>(pos buffer: &S)
            with(S: FourBuffer)
        {
            need_small(buffer.used([1, 2, 3, 4]));
        }

        func open<S>(pos buffer: &S)
            with(S: OpenBuffer<4>)
        {
            need_small(buffer.used([1, 2, 3, 4]));
        }

        func viewed(pos buffer: &view OpenBuffer<4>, pos source: &view NumberSource) -> u32
        {
            need_small(buffer.used([1, 2, 3, 4]));

            return source.next(3);
        }

        func use_both(pos both: &Both) -> u32
        {
            four(&both.*);
            open(&both.*);

            return next<u32, Both>(&both.*, 3) + viewed(&both.*, &both.*);
        }
    "#;

    assert_eq!(source_errors(&SOURCE.replace("LIMIT", "4")), []);

    let errors = source_errors(&SOURCE.replace("LIMIT", "5"));

    assert_eq!(
        errors.iter().map(|(_, source)| source.as_str()).collect::<Vec<_>>(),
        ["four(&both.*)", "open(&both.*)", "&both.*"],
        "{errors:?}"
    );
}

#[test]
fn a_constant_can_call_a_function_that_requires_a_refinement() {
    let errors = source_errors(
        r#"
        module app;

        trait Shape
        {
            const func sides() -> usize;
            const func corners() -> usize?;
        }

        trait SmallShape = Shape
        {
            const func sides() -> usize
                ensures(result < 3);

            const func corners() -> usize;
        }

        struct Line
        {
        }

        impl Line(Shape)
        {
            const func sides() -> usize
                ensures(result < 3)
            {
                return 1;
            }

            const func corners() -> usize
            {
                return 2;
            }
        }

        const func count<S>(pos shape: &S) -> usize
            with(S: SmallShape)
        {
            return shape.sides() + shape.corners();
        }

        const COUNT: usize = count(&Line {});

        func three(pos bytes: [u8; COUNT]) -> [u8; 3]
        {
            return bytes;
        }
    "#,
    );

    assert_eq!(errors, []);
}

#[test]
fn a_refinement_refines_a_trait() {
    let source = r#"
        module app;

        trait Shape
        {
            func sides() -> usize?;
        }

        trait KnownShape = Shape
        {
            func sides() -> usize;
        }

        trait SmallShape = KnownShape
        {
            func sides() -> usize
                ensures(result < 3);
        }

        trait OwnShape = OwnShape
        {
        }

        func viewed(pos shape: &view SmallShape) -> usize
        {
            return shape.sides();
        }

        func called<S>(pos shape: &S) -> usize
            with(S: SmallShape)
        {
            return shape.sides();
        }
    "#;

    let errors = source_errors(source);

    let refinements = errors
        .iter()
        .filter(|(kind, _)| *kind == DiagnosticKind::CheckingRefinementOfRefinement)
        .map(|(_, source)| source.as_str())
        .collect::<Vec<_>>();

    assert_eq!(refinements, ["KnownShape", "OwnShape"], "{errors:?}");

    let declaration = &source[..source.find("func viewed").expect("the source has a view")];

    assert_goal_state_diagnostic_kind(
        compilation(&declaration.replace("trait OwnShape = OwnShape\n        {\n        }", "")).check_diagnostics(),
        DiagnosticKind::CheckingRefinementOfRefinement,
    );
}

#[test]
fn refinements_that_refine_each_other_are_reported() {
    let errors = source_errors(
        r#"
        module app;

        trait FirstShape = SecondShape
        {
            func sides();
        }

        trait SecondShape = FirstShape
        {
            func sides();
        }
    "#,
    );

    assert_eq!(
        errors,
        [
            (DiagnosticKind::CheckingRefinementOfRefinement, "SecondShape".to_owned()),
            (DiagnosticKind::CheckingRefinementOfRefinement, "FirstShape".to_owned()),
        ]
    );
}

#[test]
fn an_optional_result_can_promise_a_value_without_a_guard() {
    for (contract, body, is_met) in [
        ("ensures(result matches ?_)", "1", true),
        ("ensures(result matches ?_, true)", "1", true),
        ("ensures(result matches _)", "none", false),
        ("", "1", false),
    ] {
        let errors = source_errors(&format!(
            r#"
            module app;

            trait Shape
            {{
                func sides() -> usize?;
            }}

            trait KnownShape = Shape
            {{
                func sides() -> usize;
            }}

            struct Line
            {{
            }}

            impl Line(Shape)
            {{
                func sides() -> usize?
                    {contract}
                {{
                    return {body};
                }}
            }}

            func use_line(pos line: &Line) -> usize
            {{
                return sides(&line.*);
            }}

            func sides<S>(pos shape: &S) -> usize
                with(S: KnownShape)
            {{
                return shape.sides();
            }}
        "#
        ));

        let expected = (!is_met).then(|| (DiagnosticKind::CheckingNoApplicableCandidate, "sides(&line.*)".to_owned()));

        assert_eq!(errors, expected.into_iter().collect::<Vec<_>>(), "{contract}");
    }
}

#[test]
fn a_constant_can_use_the_default_that_a_refinement_restates() {
    let errors = source_errors(
        r#"
        module app;

        trait Shape
        {
            const LIMIT: usize;

            const func size() -> usize;
            const func scaled(pos by: usize = 1) -> usize;
        }

        trait LimitedShape = Shape
        {
            const func scaled(pos by: usize = LIMIT) -> usize;
        }

        struct Line
        {
        }

        impl Line(Shape)
        {
            const LIMIT: usize = 3;

            const func size() -> usize
            {
                return 1;
            }

            const func scaled(pos by: usize = 1) -> usize
            {
                return by;
            }
        }

        const func scale<S>(pos shape: &S) -> usize
            with(S: LimitedShape)
        {
            return shape.scaled();
        }

        const SCALE: usize = scale(&Line {});

        func three(pos bytes: [u8; SCALE]) -> [u8; 3]
        {
            return bytes;
        }
    "#,
    );

    assert_eq!(errors, []);
}

#[test]
fn a_declaration_without_an_optional_result_promises_a_value() {
    const NOT_MET: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingNoApplicableCandidate);

    for (restated, declared, expected) in [
        ("usize? ensures(result matches ?_)", "usize", None),
        ("usize? ensures(result matches ?1)", "usize", NOT_MET),
        ("usize? ensures(result matches ?1)", "usize ensures(result == 1)", None),
        ("usize ensures(result < 3)", "usize? ensures(result matches ?1)", None),
        ("usize ensures(result < 1)", "usize? ensures(result matches ?1)", NOT_MET),
    ] {
        let source = format!(
            r#"
            module app;

            trait Shape
            {{
                func sides() -> usize?;
            }}

            trait KnownShape = Shape
            {{
                func sides() -> {restated};
            }}

            struct Line
            {{
            }}

            impl Line(Shape)
            {{
                func sides() -> {declared}
                {{
                    return 1;
                }}
            }}

            func use_line(pos line: &Line)
            {{
                sides(&line.*);
            }}

            func sides<S>(pos shape: &S)
                with(S: KnownShape)
            {{
            }}
        "#
        );

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
    }
}

#[test]
fn an_implementation_without_an_optional_result_meets_the_contract_about_it() {
    const NOT_PROVEN: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingPostconditionNotProven);

    for (promise, value, expected) in [
        ("ensures(result matches ?_)", 2, None),
        ("ensures(result matches ?1)", 1, None),
        ("ensures(result matches ?1)", 2, NOT_PROVEN),
        ("when(known) { ensures(result matches ?_) }", 2, None),
        ("when(known) { ensures(result matches ?1) }", 2, NOT_PROVEN),
    ] {
        let source = format!(
            r#"
            module app;

            trait Shape
            {{
                func sides(pos known: bool) -> usize? {promise};
            }}

            struct Line
            {{
            }}

            impl Line(Shape)
            {{
                func sides(pos known: bool) -> usize
                {{
                    return {value};
                }}
            }}
        "#
        );

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
    }
}

const FRAMES: &str = r#"
    module app;

    trait Shape
    {
        func sides() -> usize?;
        func corners() -> usize;
    }

    trait KnownShape = Shape
    {
        func sides() -> usize;
    }

    trait SmallShape = Shape
    {
        func corners() -> usize
            ensures(result < 3);
    }

    struct Frame<S>
    {
        inner: S;
    }

    impl Frame<S>(Shape)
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

        func corners() -> usize
            when(S: SmallShape)
            {
                ensures(result < 3)
            }
        {
            return self.inner.corners();
        }
    }

    func known<S>(pos shape: &S)
        with(S: KnownShape)
    {
    }

    func small<S>(pos shape: &S)
        with(S: SmallShape)
    {
    }
"#;

#[test]
fn a_generic_caller_uses_its_constraints_to_meet_a_refinement() {
    const NOT_MET: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingNoApplicableCandidate);
    const NOT_VIEWED: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingUnmetViewRefinement);

    for (constraint, body, expected) in [
        ("KnownShape", "known(&frame.*);", None),
        ("KnownShape", "known(&frame.inner);", None),
        ("SmallShape", "small(&frame.*);", None),
        ("KnownShape", "small(&frame.*);", NOT_MET),
        ("Shape", "known(&frame.*);", NOT_MET),
        ("KnownShape", "let shape: &view KnownShape = &frame.*;", None),
        ("SmallShape", "let shape: &view KnownShape = &frame.*;", NOT_VIEWED),
    ] {
        let source = format!(
            "{FRAMES}
            func use_frame<S>(pos frame: &Frame<Frame<S>>)
                with(S: {constraint})
            {{
                {body}
            }}"
        );

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
    }
}

#[test]
fn a_restated_member_states_all_that_the_trait_member_promises() {
    const NOT_PROMISED: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingPostconditionNotProven);
    const INCOMPATIBLE: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingIncompatibleTraitFulfillment);

    for (member, restated, expected) in [
        ("ensures(result == 1)", "executes(total)", NOT_PROMISED),
        ("ensures(result == 1)", "executes(total) ensures(result == 1)", None),
        ("ensures(result < 3)", "ensures(result < 2)", None),
        ("ensures(assert(result == 1))", "", NOT_PROMISED),
        ("ensures(assert(result == 1))", "ensures(result == 1)", None),
        ("writes()", "", None),
        ("writes()", "writes(CHANGED)", INCOMPATIBLE),
        ("writes()", "executes(total) writes()", None),
        ("writes()", "executes(pure)", None),
    ] {
        // Who asks for the refinement can rely on the clause that it leaves out.
        let caller = if expected.is_none() && member.starts_with("writes") {
            member
        } else {
            ""
        };

        let source = format!(
            r#"
            module app;

            using core.atomic;

            static CHANGED: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);

            trait Shape
            {{
                func sides() -> usize {member};
            }}

            trait KnownShape = Shape
            {{
                func sides() -> usize {restated};
            }}

            func sides<S>(pos shape: &S) -> usize
                with(S: KnownShape)
                {caller}
            {{
                return shape.sides();
            }}
        "#
        );

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
    }
}

#[test]
fn an_optional_result_is_told_from_one_that_is_optional_twice() {
    const NOT_PROVEN: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingPostconditionNotProven);

    for (declared, value, expected) in [("usize?", "none", None), ("usize??", "none", NOT_PROVEN)] {
        for (generics, member, application, binding) in [
            ("", "usize??", "Shape", ""),
            ("<T>", "T?", "Shape<usize?>", ""),
            ("", "Sides?", "Shape", "type Sides = usize?;"),
        ] {
            let types = if binding.is_empty() {
                ""
            } else {
                "type Sides;"
            };

            let source = format!(
                r#"
                module app;

                trait Shape{generics}
                {{
                    {types}

                    func sides() -> {member}
                        ensures(result matches ?_);
                }}

                struct Line
                {{
                }}

                impl Line({application})
                {{
                    {binding}

                    func sides() -> {declared}
                    {{
                        return {value};
                    }}
                }}
            "#
            );

            assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
        }
    }
}

#[test]
fn an_async_member_passes_a_present_result_on_from_its_parts() {
    let errors = source_errors(
        r#"
        module app;

        trait Shape
        {
            async func sides() -> usize?;
        }

        trait KnownShape = Shape
        {
            async func sides() -> usize;
        }

        struct Frame<S>
        {
            inner: S;
        }

        impl Frame<S>(Shape)
            with(S: Shape)
        {
            async func sides() -> usize?
                when(S: KnownShape)
                {
                    ensures(result matches ?_)
                }
            {
                return await self.inner.sides();
            }
        }
    "#,
    );

    assert_eq!(errors, []);
}

#[test]
fn a_refinement_compares_the_statics_of_the_types_that_an_implementation_names() {
    const NOT_MET: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingNoApplicableCandidate);

    for (implemented, clause, required, expected) in [
        ("i32", "writes(TYPED<i32>)", "i32", None),
        ("i32", "writes()", "i32", None),
        ("i32", "writes(TYPED<i32>, COUNT)", "i32", NOT_MET),
        ("i32", "", "i32", NOT_MET),
        ("Line", "writes(TYPED<Self>)", "Line", None),
    ] {
        let source = format!(
            r#"
            module app;

            using core.atomic;

            static COUNT: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);
            static TYPED<T>: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);

            trait Counter<T>
            {{
                func count() writes(TYPED<T>, COUNT);
            }}

            trait NarrowCounter<T> = Counter<T>
            {{
                func count() writes(TYPED<T>);
            }}

            struct Line
            {{
            }}

            impl Line(Counter<{implemented}>)
            {{
                func count() {clause}
                {{
                }}
            }}

            func use_line(pos line: &Line)
            {{
                count<Line, {required}>(&line.*);
            }}

            func count<C, T>(pos counter: &C)
                with(C: NarrowCounter<T>)
            {{
            }}
        "#
        );

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
    }
}
