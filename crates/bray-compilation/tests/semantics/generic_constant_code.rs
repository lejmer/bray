//! Constant expressions with code that depends on a generic argument, so their values wait for the arguments.

use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

/// Adds the numbers below `N`, which gives 6 for 4.
const SUM: &str = "{ let mut total: usize = 0; for index in total..N { total += index; } yield total; }";

fn errors(declarations: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&format!("module app; {}", declarations.replace("SUM", SUM)))
}

#[test]
fn code_in_a_constant_runs_with_the_generic_arguments_around_it() {
    for body in [
        "const TOTAL: usize = SUM; return TOTAL;",
        "const TOTAL: usize =
         {
             const INNER: usize = { let mut total: usize = 0; for index in total..N { total += 1; } yield total; };
             let mut total: usize = 0;
             for index in total..INNER { total += index; }
             yield total;
         };
         return TOTAL;",
        "const ADD: const func(pos value: usize) -> usize =
         {
             let mut total: usize = 0;
             for index in total..N { total += 1; }
             yield const lambda(pos value: usize) -> usize { return value % 100 + N % 100; };
         };
         return ADD(2);",
        "const COUNT: usize = SUM;
         let values: [usize; COUNT] = [1; COUNT];
         let mut sum: usize = 0;
         for value in values { sum = sum % 100 + 1; }
         return sum;",
    ] {
        let found = errors(&format!(
            "const func build<const N: usize>() -> usize {{ {body} }}
            func main() -> i32
            {{
                let bytes: [u8; build<4>()] = [0; 6];
                return 0;
            }}"
        ));

        assert_eq!(found, [], "{body}");
    }
}

#[test]
fn code_in_a_constraint_runs_with_the_generic_arguments_around_it() {
    for (declarations, call) in [
        (
            "const func size<T, const N: usize>() -> usize with(T: Fits<[u8; SUM]>) { return N; }",
            "size<Text, 4>()",
        ),
        (
            "struct Holder<const N: usize>
            {
                static const func size<T>() -> usize with(T: Fits<[u8; SUM]>) { return N; }
            }",
            "Holder<4>.size<Text>()",
        ),
        (
            "trait Sized
            {
                static const func size<const N: usize>() -> usize with(Self: Fits<[u8; SUM]>) { return N; }
            }
            impl TextSized = Text(Sized) {}",
            "Text(Sized).size<4>()",
        ),
        (
            "trait Sized<const N: usize>
                with(Self: Fits<[u8; SUM]>)
            {
                static const func size() -> usize { return N; }
            }
            impl TextSized = Text(Sized<4>) {}",
            "Text(Sized<4>).size()",
        ),
    ] {
        let found = errors(&format!(
            "trait Fits<T> {{}}
            struct Text {{}}
            impl TextFits = Text(Fits<[u8; 6]>) {{}}
            {declarations}
            func main() -> i32
            {{
                let bytes: [u8; {call}] = [0; 4];
                return 0;
            }}"
        ));

        assert_eq!(found, [], "{declarations}");
    }
}

#[test]
fn code_in_a_predicate_relies_on_the_type_constraints_and_the_predicates_before_it() {
    let declarations = |clause: &str| {
        format!(
            "const func gives(pos run: const func() -> usize) -> bool {{ return true; }}
            const func takes<T>(pos run: const func(pos value: T)) -> bool {{ return true; }}
            func start<T, const N: usize>() with({clause}) {{}}"
        )
    };

    for (clause, expected) in [
        ("N > 0, gives(const lambda() -> usize { return 10 / N; })", 0),
        ("gives(const lambda() -> usize { return 10 / N; }), N > 0", 1),
        // Only the promise to be confined is missing here, because the value can end.
        ("disposable<T>(), takes<T>(const lambda(pos value: T) {})", 1),
        ("takes<T>(const lambda(pos value: T) {}), disposable<T>()", 1),
        ("T: Copyable, takes<T>(const lambda(pos value: T) {})", 0),
    ] {
        let found = errors(&declarations(clause)).into_iter().map(|(kind, _)| kind);

        assert_eq!(
            found.collect::<Vec<_>>(),
            vec![DiagnosticKind::CheckingExecutionGuaranteeNotProven; expected],
            "{clause}"
        );
    }
}

#[test]
fn code_in_a_predicate_decides_a_call() {
    const CODE: &str = "holds(const lambda() -> bool { return READ > 5; })";

    for (read, declarations, call) in [
        (
            "N",
            "func size<const N: i32>() -> i32 with(CODE) { return N; }",
            "_ = size<LIMIT>();",
        ),
        (
            "T.SIZE",
            "func size<T>() -> i32 with(T: Sized, CODE) { return T.SIZE; }",
            "_ = size<Text>();",
        ),
        (
            "T.SIZE",
            "struct Holder<T> with(T: Sized, CODE) { value: i32; }",
            "let holder: Holder<Text> = { value = 1 };",
        ),
        (
            "Self.WIDTH",
            "trait Wide { const WIDTH: i32; func width() -> i32 with(CODE) { return Self.WIDTH; } }
            impl Text(Wide) { const WIDTH: i32 = LIMIT; }",
            "let text: Text = {}; _ = text.width();",
        ),
    ] {
        let code = CODE.replace("READ", read);

        let errors = |limit: &str| {
            errors(&format!(
                "trait Sized {{ const SIZE: i32; }}
                struct Text {{}}
                impl Text(Sized) {{ const SIZE: i32 = {limit}; }}
                const func holds(pos test: const func() -> bool) -> bool {{ return test(); }}
                {}
                func run() {{ {} }}",
                declarations.replace("CODE", &code).replace("LIMIT", limit),
                call.replace("LIMIT", limit)
            ))
        };

        assert_eq!(errors("6"), [], "{declarations}");

        assert!(!errors("5").is_empty(), "{declarations}");
    }
}

#[test]
fn code_in_a_predicate_can_use_a_type_member() {
    let found = errors(
        "trait Holder { type Item; }
        struct Text {}
        impl Text(Holder) { type Item = i32; }
        const func takes<T>(pos test: const func(pos value: T) -> bool) -> bool { return true; }
        func run<T>() with(
            T: Holder,
            T(Holder).Item: Copyable,
            takes<T(Holder).Item>(const lambda(pos value: T(Holder).Item) -> bool { return true; })
        ) {}
        func main() { run<Text>(); }",
    );

    assert_eq!(found, []);
}

#[test]
fn code_in_a_type_constraint_can_read_the_parameters() {
    let errors = |limit: i32| {
        errors(&format!(
            "trait Large<const LARGE: bool> {{}}
            struct Text {{}}
            impl Text(Large<true>) {{}}
            const func holds(pos test: const func() -> bool) -> bool {{ return test(); }}
            func size<T, const N: i32>() with(T: Large<holds(const lambda() -> bool {{ return N > 5; }})>) {{}}
            func run() {{ size<Text, {limit}>(); }}"
        ))
    };

    assert_eq!(errors(6), []);

    assert!(!errors(5).is_empty());
}

#[test]
fn code_in_a_type_constraint_can_rely_on_an_earlier_constraint() {
    let errors = |constraints: &str| {
        errors(&format!(
            "trait Sized {{ const SIZE: i32; }}
            trait Large<const LARGE: bool> {{ const LENGTH: i32; }}
            struct Text {{}}
            impl Text(Sized) {{ const SIZE: i32 = 6; }}
            impl Text(Large<true>) {{ const LENGTH: i32 = 6; }}
            const func holds(pos test: const func() -> bool) -> bool {{ return test(); }}
            func size<T>() with({constraints}) {{}}
            func run() {{ size<Text>(); }}"
        ))
        .into_iter()
        .map(|(kind, _)| kind)
        .collect::<Vec<_>>()
    };

    assert_eq!(
        errors("T: Sized, T: Large<holds(const lambda() -> bool { return T.SIZE > 5; })>"),
        []
    );

    assert_ne!(
        errors("T: Sized, T: Large<holds(const lambda() -> bool { return T.SIZE > 6; })>"),
        []
    );

    let cycle = errors("T: Large<holds(const lambda() -> bool { return T.LENGTH > 5; })>");

    assert!(cycle.contains(&DiagnosticKind::CheckingCyclicConstantDefinition), "{cycle:?}");
}

#[test]
fn an_error_in_code_of_a_type_is_reported_without_a_use() {
    for declaration in [
        "func run<const N: usize>(pos bytes: &[u8; { let get = const lambda() -> usize { return unknown; }; yield get(); }]) {}",
        "struct Bytes<const N: usize> { bytes: [u8; { let get = const lambda() -> usize { return unknown; }; yield get(); }]; }",
        "trait Large<const LARGE: bool> {}
        const func holds(pos test: const func() -> bool) -> bool { return test(); }
        func run<T>() with(T: Large<holds(const lambda() -> bool { return unknown; })>) {}",
    ] {
        let found = errors(declaration).into_iter().map(|(kind, _)| kind);

        assert_eq!(
            found.collect::<Vec<_>>(),
            [DiagnosticKind::BindingUnresolvedName],
            "{declaration}"
        );
    }
}

#[test]
fn code_in_a_constant_of_a_trait_runs_with_the_implementation() {
    let found = errors(
        "trait Size
        {
            const SIZE: usize;

            static const func doubled() -> usize
            {
                const TOTAL: usize = { let mut total: usize = 0; for index in total..SIZE { total += 2; } yield total; };

                return TOTAL;
            }
        }
        struct Low {}
        impl LowSize = Low(Size) { const SIZE: usize = 3; }
        func main() -> i32 { let bytes: [u8; Low.doubled()] = [0; 6]; return 0; }",
    );

    assert_eq!(found, []);
}

#[test]
fn code_in_a_type_runs_with_the_generic_arguments_of_the_declaration() {
    const DECLARATIONS: &str = "
        struct Buffer<const N: usize> { items: [u8; SUM]; }
        func fill<const N: usize>(pos items: &[u8; SUM]) {}";

    assert_eq!(
        errors(&format!(
            "{DECLARATIONS}
            func main() -> i32
            {{
                let buffer: Buffer<4> = {{ items = [0; 6] }};
                fill<4>(&buffer.items);
                return 0;
            }}"
        )),
        []
    );

    assert_eq!(
        errors(&format!(
            "{DECLARATIONS} func main() -> i32 {{ let buffer: Buffer<4> = {{ items = [0; 7] }}; return 0; }}"
        )),
        [(DiagnosticKind::CheckingIncompatibleExpressionType, "[0; 7]".to_owned())]
    );
}

#[test]
fn a_length_that_waits_for_generic_arguments_differs_from_a_number() {
    for length in ["SUM", "Holder<N>.TOTAL", "T.SIZE"] {
        let found = errors(&format!(
            "trait Size {{ const SIZE: usize; }}
            struct Holder<const N: usize> {{ const TOTAL: usize = N * N; }}
            func build<T, const N: usize>() with(T: Size) {{ let values: [usize; {length}] = [1; 6]; }}"
        ));

        assert_eq!(
            found,
            [(DiagnosticKind::CheckingIncompatibleExpressionType, "[1; 6]".to_owned())],
            "{length}"
        );
    }
}

#[test]
fn code_that_waits_for_generic_arguments_is_checked_where_it_is_written() {
    const BEFORE: &str = "
        func effect() -> usize { return 1; }
        const func high(pos value: usize) -> usize requires(value > 5) { return value; }";

    for (code, kind) in [
        (
            "{ let mut total: usize = N; total += missing; yield total; }",
            DiagnosticKind::BindingUnresolvedName,
        ),
        (
            "{ let mut total: usize = N; while total > 0 { total = N; } yield total; }",
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        ),
        (
            "{ let mut total: usize = N; total += effect(); yield total; }",
            DiagnosticKind::CheckingInvalidConstantExpression,
        ),
        (
            "{ let mut total: usize = N; total = high(total); yield total; }",
            DiagnosticKind::CheckingRequirementNotProven,
        ),
    ] {
        for declaration in [
            format!("func build<const N: usize>() -> usize {{ const TOTAL: usize = {code}; return TOTAL; }}"),
            format!("struct Holder<const N: usize> {{ const TOTAL: usize = {code}; }}"),
            format!("struct Buffer<const N: usize> {{ items: [u8; {code}]; }}"),
        ] {
            let found = errors(&format!("{BEFORE} {declaration}"));

            assert_eq!(
                found.iter().map(|(found, _)| *found).collect::<Vec<_>>(),
                [kind],
                "{declaration}: {found:?}"
            );
        }
    }
}

#[test]
fn code_that_fails_for_some_generic_arguments_gives_one_error() {
    let found = errors(
        "const func build<const N: usize>() -> usize
        {
            const TOTAL: usize = { let mut total: usize = 5; total += N; yield total / (N - 4); };

            return TOTAL;
        }
        func main() -> i32
        {
            let good: [u8; build<5>()] = [0; 10];
            let bad: [u8; build<4>()] = [0; 6];
            return 0;
        }",
    );

    assert_eq!(
        found.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
        [DiagnosticKind::CheckingConstantDivisionByZero]
    );
}
