use bray_bound_tree::BoundCallResult;
use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticKind;
use bray_ir::{MirAggregateKind, MirOperationKind, MirUnit};
use bray_symbols::TypeData;
use bray_testing::{assert_goal_state_diagnostic_kind, assert_goal_state_diagnostic_outcome};

use crate::support::fixtures::source_errors;
use crate::test_support::{
    compilation, lowered_mir, source_function_body_key, source_trait_callable_fulfillment_body_key,
};

const SHAPES: &str = r#"
    module app;

    trait Shape
    {
        func area() -> r64;
    }

    trait PureShape = Shape
    {
        func area() -> r64
            executes(pure, total);
    }

    struct Square
    {
        side: r64;
    }

    impl Square(Shape)
    {
        func area() -> r64
            executes(pure, total)
        {
            return self.side * self.side;
        }
    }

    struct Blob
    {
        size: r64;
    }

    impl Blob(Shape)
    {
        func area() -> r64
        {
            return self.size;
        }
    }

    func total_area<S>(pos shapes: &[S]) -> r64
        with(S: PureShape)
        executes(pure, total)
    {
        let mut sum: r64 = 0.0;
        let mut index: usize = 0;

        while index < shapes.length()
        {
            sum += shapes[index].area();
            index += 1;
        }

        return sum;
    }
"#;

#[test]
fn a_type_meets_a_refinement_when_its_declarations_promise_enough() {
    let source = format!(
        r#"{SHAPES}
        func squares(pos shapes: &[Square]) -> r64 {{ return total_area(shapes); }}
        func blobs(pos blobs: &[Blob]) -> r64 {{ return total_area(blobs); }}
    "#
    );

    let errors = source_errors(&source);

    assert!(
        errors.contains(&(DiagnosticKind::CheckingNoApplicableCandidate, "total_area(blobs)".to_owned()))
            && errors.iter().all(|(_, text)| text.starts_with("total_area")),
        "{errors:#?}"
    );
}

const MEASURES: &str = r#"
    module app;

    trait Measure
    {
        func size() -> u32?;
    }

    trait KnownMeasure = Measure
    {
        func size() -> u32;
    }

    struct Crate
    {
        count: u32;
    }

    impl Crate(Measure)
    {
        func size() -> u32
        {
            return self.count;
        }
    }

    struct Bag
    {
        count: u32;
    }

    impl Bag(Measure)
    {
        func size() -> u32?
        {
            return self.count;
        }
    }

    func direct(pos value: &Crate) -> u32
    {
        return value.size();
    }

    func known<M>(pos value: &M) -> u32
        with(M: KnownMeasure)
    {
        return value.size();
    }

    func optional<M>(pos value: &M) -> u32?
        with(M: Measure)
    {
        return value.size();
    }

    func crates(pos value: &Crate) -> u32
    {
        return known(value);
    }

    func maybe_crates(pos value: &Crate) -> u32?
    {
        return optional(value);
    }
"#;

#[test]
fn an_implementation_member_can_return_t_where_the_trait_member_returns_t_optional() {
    let errors = source_errors(MEASURES);

    assert!(errors.is_empty(), "{errors:#?}");

    let errors = source_errors(&format!(
        r#"{MEASURES}
        func bags(pos value: &Bag) -> u32 {{ return known(value); }}
    "#
    ));

    assert!(
        errors.contains(&(DiagnosticKind::CheckingNoApplicableCandidate, "known(value)".to_owned()))
            && errors.iter().all(|(_, text)| text.starts_with("known")),
        "{errors:#?}"
    );
}

/// Whether a body calls something that returns a `T?`.
pub(super) fn calls_optional_result(compilation: &Compilation, mir: &MirUnit) -> bool {
    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    mir.operations().iter().any(|operation| {
        matches!(
            operation.kind(),
            MirOperationKind::Call(call) if matches!(
                call.result(),
                BoundCallResult::Immediate(ty) if matches!(values.type_data(ty), TypeData::Nullable(_))
            )
        )
    })
}

#[test]
fn a_member_that_returns_t_for_t_optional_shares_the_trait_member_result_at_runtime() {
    let compilation = compilation(MEASURES);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );

    // Whether the MIR of `key` calls a callable that returns a `u32?`, and builds the present state of one.
    let shape = |key| {
        let lowered = compilation.lowered_unit(key).expect("fixture bodies must lower");
        let mir = lowered_mir(&lowered);

        let calls_optional = calls_optional_result(&compilation, mir);

        let builds_present = mir.operations().iter().any(|operation| {
            matches!(
                operation.kind(),
                MirOperationKind::Aggregate(aggregate) if aggregate.kind() == MirAggregateKind::NullablePresent
            )
        });

        (calls_optional, builds_present)
    };

    assert_eq!(
        shape(source_trait_callable_fulfillment_body_key(&compilation, "size")),
        (false, true)
    );

    assert_eq!(shape(source_function_body_key(&compilation, "direct")), (true, false));
    assert_eq!(shape(source_function_body_key(&compilation, "known")), (true, false));
}

#[test]
fn a_static_guard_can_promise_a_present_result_of_a_body() {
    let errors = source_errors(&format!(
        r#"{MEASURES}
        struct Pair<A>
        {{
            first: A;
        }}

        impl Pair<A>(Measure)
            with(A: Measure)
        {{
            func size() -> u32?
                when(A: KnownMeasure)
                {{
                    ensures(result matches ?_)
                }}
            {{
                return self.first.size();
            }}
        }}

        func calls(pos pair: &Pair<Crate>, pos other: &Pair<Bag>)
        {{
            _ = known(pair);
            _ = known(other);
        }}

        func present(pos pair: &Pair<Crate>) -> u32?
            ensures(result matches ?_)
        {{
            return pair.size();
        }}

        func maybe_present(pos pair: &Pair<Bag>) -> u32?
            ensures(result matches ?_)
        {{
            return pair.size();
        }}
    "#
    ))
    .into_iter()
    .filter(|(kind, _)| {
        matches!(
            kind,
            DiagnosticKind::CheckingNoApplicableCandidate | DiagnosticKind::CheckingPostconditionNotProven
        )
    })
    .collect::<Vec<_>>();

    assert_eq!(
        errors,
        [
            (DiagnosticKind::CheckingNoApplicableCandidate, "known(other)".to_owned()),
            (DiagnosticKind::CheckingPostconditionNotProven, "result matches ?_".to_owned()),
        ]
    );
}

#[test]
fn a_clause_in_a_static_group_is_checked_with_the_guard() {
    let errors = |guard: &str| {
        source_errors(&format!(
            r#"{MEASURES}
            trait Marker {{}}

            struct Pair<A>
            {{
                first: A;
            }}

            impl Pair<A>(Measure)
                with(A: Measure)
            {{
                func size() -> u32?
                    when(A: {guard})
                    {{
                        ensures(self.first.size() + 1 > 0)
                    }}
                {{
                    return self.first.size();
                }}
            }}
        "#
        ))
        .into_iter()
        .filter(|(kind, _)| *kind == DiagnosticKind::CheckingNoApplicableCandidate)
        .collect::<Vec<_>>()
    };

    assert_eq!(errors("KnownMeasure"), []);

    assert_eq!(
        errors("Marker"),
        [(
            DiagnosticKind::CheckingNoApplicableCandidate,
            "self.first.size() + 1".to_owned()
        )]
    );
}

#[test]
fn a_clause_in_a_static_group_that_calls_a_body_is_reported() {
    let errors = source_errors(&format!(
        r#"{MEASURES}
        trait Marker {{}}

        struct Pair<A>
        {{
            first: A;
        }}

        impl Pair<A>(Measure)
            with(A: Measure)
        {{
            func size() -> u32?
                when(A: Marker)
                {{
                    ensures(self.first.size() matches ?_)
                }}
            {{
                return self.first.size();
            }}
        }}
    "#
    ))
    .into_iter()
    .filter(|(kind, _)| *kind == DiagnosticKind::CheckingInvalidConstantExpression)
    .collect::<Vec<_>>();

    assert_eq!(
        errors,
        [(
            DiagnosticKind::CheckingInvalidConstantExpression,
            "self.first.size()".to_owned()
        )]
    );
}

#[test]
fn a_body_that_breaks_a_guarded_ensures_promise_is_reported() {
    let errors = source_errors(&format!(
        r#"{MEASURES}
        trait Marker {{}}

        struct Pair<A>
        {{
            first: A;
        }}

        impl Pair<A>(Measure)
            with(A: Measure)
        {{
            func size() -> u32?
                when(A: Marker)
                {{
                    ensures(result matches ?_)
                }}
            {{
                return self.first.size();
            }}
        }}
    "#
    ));

    assert_eq!(
        errors,
        [(DiagnosticKind::CheckingPostconditionNotProven, "result matches ?_".to_owned())]
    );
}

#[test]
fn a_static_guard_can_promise_how_a_body_executes() {
    let errors = source_errors(&format!(
        r#"{SHAPES}
        struct Scaled<S>
        {{
            inner: S;
        }}

        impl Scaled<S>(Shape)
            with(S: Shape)
        {{
            func area() -> r64
                when(S: PureShape)
                {{
                    executes(pure, total)
                }}
            {{
                return self.inner.area();
            }}
        }}

        func pure_shape<S>() with(S: PureShape) {{}}

        func calls()
        {{
            pure_shape<Scaled<Square>>();
            pure_shape<Scaled<Blob>>();
        }}

        func square_area(pos shape: &Scaled<Square>) -> r64
            executes(pure, total)
        {{
            return shape.area();
        }}

        func blob_area(pos shape: &Scaled<Blob>) -> r64
            executes(pure, total)
        {{
            return shape.area();
        }}
    "#
    ))
    .into_iter()
    .filter(|(kind, _)| {
        matches!(
            kind,
            DiagnosticKind::CheckingNoApplicableCandidate | DiagnosticKind::CheckingExecutionGuaranteeNotProven
        )
    })
    .collect::<Vec<_>>();

    assert_eq!(
        errors,
        [
            (
                DiagnosticKind::CheckingNoApplicableCandidate,
                "pure_shape<Scaled<Blob>>()".to_owned()
            ),
            (DiagnosticKind::CheckingExecutionGuaranteeNotProven, "pure".to_owned()),
            (DiagnosticKind::CheckingExecutionGuaranteeNotProven, "total".to_owned()),
        ]
    );
}

#[test]
fn a_caller_relies_on_a_guarded_execution_promise_whose_guards_hold() {
    let errors = source_errors(&format!(
        r#"{SHAPES}
        struct Scaled<S>
        {{
            inner: S;
        }}

        impl Scaled<S>
            with(S: Shape)
        {{
            func scaled(factor: r64) -> r64
                when(S: PureShape)
                {{
                    when(factor > 0.0)
                    {{
                        executes(pure, total)
                    }}
                }}
            {{
                return self.inner.area() * factor;
            }}
        }}

        func doubled(pos shape: &Scaled<Square>) -> r64
            executes(pure, total)
        {{
            return shape.scaled(factor = 2.0);
        }}

        func flipped(pos shape: &Scaled<Square>) -> r64
            executes(pure, total)
        {{
            return shape.scaled(factor = -2.0);
        }}

        func blob(pos shape: &Scaled<Blob>) -> r64
            executes(pure, total)
        {{
            return shape.scaled(factor = 2.0);
        }}
    "#
    ));

    assert_eq!(
        errors,
        [
            (DiagnosticKind::CheckingExecutionGuaranteeNotProven, "pure".to_owned()),
            (DiagnosticKind::CheckingExecutionGuaranteeNotProven, "total".to_owned()),
            (DiagnosticKind::CheckingExecutionGuaranteeNotProven, "pure".to_owned()),
            (DiagnosticKind::CheckingExecutionGuaranteeNotProven, "total".to_owned()),
        ]
    );
}

#[test]
fn a_body_that_breaks_a_guarded_execution_promise_is_reported() {
    let errors = source_errors(&format!(
        r#"{SHAPES}
        trait Marker {{}}

        struct Scaled<S>
        {{
            inner: S;
        }}

        impl Scaled<S>(Shape)
            with(S: Shape)
        {{
            func area() -> r64
                when(S: Marker)
                {{
                    executes(pure, total)
                }}
            {{
                return self.inner.area();
            }}
        }}
    "#
    ));

    assert_eq!(
        errors,
        [
            (DiagnosticKind::CheckingExecutionGuaranteeNotProven, "pure".to_owned()),
            (DiagnosticKind::CheckingExecutionGuaranteeNotProven, "total".to_owned()),
        ]
    );
}

#[test]
fn nothing_implements_a_trait_refinement() {
    let source = format!(
        r#"{SHAPES}
        struct Circle
        {{
            radius: r64;
        }}

        impl Circle(PureShape)
        {{
            func area() -> r64
                executes(pure, total)
            {{
                return self.radius;
            }}
        }}
    "#
    );

    assert_eq!(
        source_errors(&source),
        [(DiagnosticKind::CheckingRefinementImplemented, "PureShape".to_owned())]
    );

    assert_goal_state_diagnostic_kind(
        compilation(&source).check_diagnostics(),
        DiagnosticKind::CheckingRefinementImplemented,
    );
}

#[test]
fn a_restated_member_must_match_a_member_of_the_refined_trait() {
    let errors = source_errors(
        r#"
        module app;

        trait Shape
        {
            func area() -> r64;
        }

        trait WideShape = Shape
        {
            func area() -> u64;
        }

        trait NamedShape = Shape
        {
            func name() -> u64;
        }
    "#,
    );

    assert_eq!(
        errors,
        [
            (
                DiagnosticKind::CheckingIncompatibleTraitFulfillment,
                "func area() -> u64;".to_owned()
            ),
            (DiagnosticKind::CheckingExtraTraitFulfillment, "func name() -> u64;".to_owned()),
        ]
    );
}

#[test]
fn a_restated_member_can_name_the_types_of_the_refined_trait() {
    let errors = source_errors(
        r#"
        module app;

        trait TotalIterator = Iterator
        {
            mut func next() -> Element? executes(total);
        }

        trait TotalIterable = Iterable
        {
            consume func iterate() -> Cursor executes(total);
        }

        trait MixedIterable = Iterable
        {
            consume func iterate() -> Element;
        }
    "#,
    );

    assert_eq!(
        errors,
        [(
            DiagnosticKind::CheckingIncompatibleTraitFulfillment,
            "consume func iterate() -> Element;".to_owned()
        )]
    );
}

#[test]
fn an_iterator_is_independent_when_its_elements_borrow_nothing_from_it() {
    let errors = source_errors(
        r#"
        module app;

        struct Counter
        {
            mut left: u32;
        }

        impl Counter(Iterator)
        {
            type Element = u32;

            mut func next() -> u32? borrows()
            {
                if self.left == 0
                {
                    return none;
                }

                self.left = self.left - 1;

                return self.left;
            }
        }

        struct Window
        {
            mut left: u32;
        }

        impl Window(Iterator)
        {
            type Element = u32;

            mut func next() -> u32?
            {
                return none;
            }
        }

        func independent<I>() with(I: IndependentIterator) {}

        func calls()
        {
            independent<Counter>();
            independent<Window>();
        }
    "#,
    )
    .into_iter()
    .filter(|(kind, _)| *kind == DiagnosticKind::CheckingNoApplicableCandidate)
    .collect::<Vec<_>>();

    assert_eq!(
        errors,
        [(
            DiagnosticKind::CheckingNoApplicableCandidate,
            "independent<Window>()".to_owned()
        )]
    );
}

#[test]
fn a_type_meets_a_refinement_only_with_the_clauses_that_a_restated_member_states() {
    for (restated, stated, valid) in [
        ("writes(self)", "writes(self)", true),
        ("writes(self)", "writes()", true),
        ("writes(self)", "writes(self, other)", false),
        ("writes(self)", "", false),
        ("borrows(other)", "borrows(other)", true),
        ("borrows(other)", "borrows(self)", false),
        ("borrows(other)", "", false),
    ] {
        let errors = source_errors(&format!(
            r#"
            module app;

            struct Item {{ mut id: i32; }}
            struct Stage {{ mut item: Item; }}

            trait Step {{ mut func step(pos other: &mut Item) -> &Item; }}
            trait NarrowStep = Step {{ mut func step(pos other: &mut Item) -> &Item {restated}; }}

            impl Stage(Step)
            {{
                mut func step(pos other: &mut Item) -> &Item {stated} {{ panic("not called"); }}
            }}

            func narrow<S>() with(S: NarrowStep) {{}}
            func calls() {{ narrow<Stage>(); }}
        "#
        ));

        let expected: &[_] = if valid {
            &[]
        } else {
            &[(DiagnosticKind::CheckingNoApplicableCandidate, "narrow<Stage>()".to_owned())]
        };

        assert_eq!(errors, expected, "{restated}, {stated}");
    }
}

const ADAPTER: &str = r#"
    module app;

    struct Counter
    {
        mut left: u32;
    }

    impl Counter(Iterator)
    {
        type Element = u32;

        mut func next() -> u32? borrows()
        {
            return none;
        }
    }

    struct Window
    {
        mut left: u32;
    }

    impl Window(Iterator)
    {
        type Element = u32;

        mut func next() -> u32?
        {
            return none;
        }
    }

    struct Wrap<I, E>
    {
        mut source: I;
    }

    func independent<I>() with(I: IndependentIterator) {}
"#;

#[test]
fn a_static_guard_can_limit_what_a_body_borrows() {
    let errors = source_errors(&format!(
        r#"{ADAPTER}
        impl Wrap<I, E>(Iterator)
            with(I: Iterator, I(Iterator).Element == E)
        {{
            type Element = E;

            mut func next() -> E?
                when(I: IndependentIterator)
                {{
                    borrows()
                }}
            {{
                let item: E? = self.source(Iterator).next();

                return item;
            }}
        }}

        func calls()
        {{
            independent<Wrap<Counter, u32>>();
            independent<Wrap<Window, u32>>();
        }}
    "#
    ))
    .into_iter()
    .filter(|(kind, _)| *kind == DiagnosticKind::CheckingNoApplicableCandidate)
    .collect::<Vec<_>>();

    assert_eq!(
        errors,
        [(
            DiagnosticKind::CheckingNoApplicableCandidate,
            "independent<Wrap<Window, u32>>()".to_owned()
        )]
    );
}

#[test]
fn a_body_that_breaks_a_guarded_borrows_promise_is_reported() {
    let errors = source_errors(&format!(
        r#"{ADAPTER}
        trait Marker {{}}

        impl Wrap<I, E>(Iterator)
            with(I: Iterator, I(Iterator).Element == E)
        {{
            type Element = E;

            mut func next() -> E?
                when(I: Marker)
                {{
                    borrows()
                }}
            {{
                let item: E? = self.source(Iterator).next();

                return item;
            }}
        }}
    "#
    ));

    assert_eq!(
        errors,
        [(DiagnosticKind::CheckingUndeclaredResultBorrow, "return item".to_owned())]
    );
}

#[test]
fn proofs_follow_a_member_that_returns_the_value_of_an_optional_trait_result() {
    let declarations = "
        module app;

        trait Sized { const func size() -> usize? executes(pure, total); }
        trait AlwaysSized = Sized { const func size() -> usize executes(pure, total); }

        struct Bag { mut count: usize; }

        impl BagSized = Bag(Sized)
        {
            const func size() -> usize ensures(result == self.count) executes(pure, total) { return self.count; }
        }

        func has_size<T>(pos value: &T) -> bool with(T: Sized) ensures(result == (value.size() matches ?_))
        {
            return value.size() matches ?_;
        }

        func known_size_of<T>(pos value: &T) -> usize with(T: AlwaysSized) ensures(result == value.size())
        {
            return value.size();
        }
    ";

    for (function, valid) in [
        // The declaration names the member, and the body has a value whose field it reads.
        (
            "func make(pos n: usize) -> Bag ensures(result.size() == n) { return Bag { count = n }; }",
            true,
        ),
        (
            "func make(pos n: usize) -> Bag ensures(result.size() == n) { return Bag { count = 1 }; }",
            false,
        ),
        // The body calls the member.
        (
            "func read(pos bag: &Bag) -> usize ensures(result == bag.count) { return bag.size(); }",
            true,
        ),
        (
            "func read(pos bag: &Bag) -> usize ensures(result == bag.count + 1) { return bag.size(); }",
            false,
        ),
        // Generic code calls the trait's member.
        (
            "func read(pos bag: &Bag) -> bool ensures(result) { return has_size(bag); }",
            true,
        ),
        (
            "func read(pos bag: &Bag) -> bool ensures(!result) { return has_size(bag); }",
            false,
        ),
        (
            "func read(pos bag: &Bag) -> usize ensures(result == bag.count) { return known_size_of(bag); }",
            true,
        ),
        (
            "func read(pos bag: &Bag) -> usize ensures(result == 1) { return known_size_of(bag); }",
            false,
        ),
    ] {
        let source = format!("{declarations}{function}");

        assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingPostconditionNotProven),
            &source,
        );
    }
}

#[test]
fn proofs_follow_an_async_member_that_returns_the_value_of_an_optional_trait_result() {
    let declarations = "
        module app;

        trait Sized { async func size() -> usize?; }

        struct Bag { mut count: usize; }

        impl BagSized = Bag(Sized)
        {
            async func size() -> usize ensures(result == PROMISE) { return self.count; }
        }
    ";

    for (promise, function, valid) in [
        ("self.count", "", true),
        ("self.count + 1", "", false),
        (
            "self.count",
            "async func read(pos bag: &Bag) -> usize ensures(result == bag.count) { return await bag.size(); }",
            true,
        ),
        (
            "self.count",
            "async func read(pos bag: &Bag) -> usize ensures(result == bag.count + 1) { return await bag.size(); }",
            false,
        ),
    ] {
        let source = format!("{}{function}", declarations.replace("PROMISE", promise));

        assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingPostconditionNotProven),
            &source,
        );
    }
}
