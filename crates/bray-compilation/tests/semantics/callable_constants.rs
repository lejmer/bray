use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

const DECLARATIONS: &str = "
    module app;

    const func add(pos value: usize) -> usize { return value % 100 + 1; }

    const func double(pos value: usize) -> usize { return value % 100 * 2; }

    const func unchanged<T>(pos value: T) -> T with(T: Copyable) { return value; }

    const func apply(pos change: const func(pos value: usize) -> usize, pos value: usize) -> usize
    {
        return change(value);
    }

    const func pick(pos large: bool) -> const func(pos value: usize) -> usize
    {
        if large { return double; }

        return add;
    }

    const func shift(pos target: &mut usize, pos change: const func(pos value: usize) -> usize)
    {
        target.* = change(target.*);
    }

    const func twice<T>(pos value: T, pos change: const func(pos value: T) -> T) -> T
        with(T: Copyable)
    {
        let run = const lambda(pos value: T, pos change: const func(pos value: T) -> T) -> T
        {
            return change(change(value));
        };

        return run(value, change);
    }

    const func changed(pos value: usize, pos change: const func(pos value: usize) -> usize = add) -> usize
    {
        return change(value);
    }

    struct Steps
    {
        first: const func(pos value: usize) -> usize;
        second: const func(pos value: usize) -> usize;
    }

    trait Stepper { const STEP: const func(pos value: usize) -> usize; }

    struct Adder {}

    impl AdderStepper = Adder(Stepper) { const STEP: const func(pos value: usize) -> usize = add; }

    struct Tripler {}

    impl TriplerStepper = Tripler(Stepper)
    {
        const STEP: const func(pos value: usize) -> usize = const lambda(pos value: usize) -> usize { return value % 100 * 3; };
    }

    const func step_with<T>(pos value: usize) -> usize with(T: Stepper) { return T.STEP(value); }

    const STEP: const func(pos value: usize) -> usize = add;

    const LAMBDA: const func(pos value: usize) -> usize = const lambda(pos value: usize) -> usize { return value % 100 + 1; };

    const STEPS: Steps = { first = STEP, second = const lambda(pos value: usize) -> usize { return value % 100 * 3; } };

    const TABLE: [const func(pos value: usize) -> usize; 2] = [add, double];
";

/// Returns the errors of a program that needs `const func six()` with this body to return 6.
fn errors_when_six_is_needed(body: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&format!(
        "{DECLARATIONS}
        const func six() -> usize {{ {body} }}

        func build() -> [u8; six()] {{ let bytes: [u8; 6] = [0; 6]; return bytes; }}"
    ))
}

#[test]
fn calling_a_callable_in_a_constant_runs_what_it_stands_for() {
    for body in [
        "return apply(add, 5);",
        "return apply(unchanged<usize>, 6);",
        "let chosen = pick(true); return chosen(3);",
        "return pick(false)(5);",
        "let steps: Steps = { first = add, second = double }; return steps.second(steps.first(2));",
        "let choice: (const func(pos value: usize) -> usize)? = double;
         match choice { case ?change { return change(3); } case none { return 0; } }",
        "let mut value: usize = 3; shift(&mut value, double); return value;",
        "let grow = const lambda(pos target: &mut usize) { target.* = target.* % 100 + 5; };
         let mut value: usize = 1; let other = grow; other(&mut value); return value;",
        "return twice<usize>(4, add);",
        "return changed(5);",
        "return STEP(5);",
        "return LAMBDA(5);",
        "return STEPS.second(STEPS.first(1));",
        "let mut value: usize = 2; for step in TABLE { let run = step.*; value = run(value); } return value;",
        "return step_with<Tripler>(step_with<Adder>(1));",
    ] {
        assert_eq!(errors_when_six_is_needed(body), [], "{body}");
    }
}

#[test]
fn a_constant_cannot_reach_itself_through_a_callable() {
    for declarations in [
        "const func again() -> usize { return AGAIN(); } const AGAIN: const func() -> usize = again;",
        "const AGAIN: const func() -> usize = const lambda() -> usize { return AGAIN(); };",
        "const func again() -> usize { return AGAIN(); }
         const AGAIN: const func() -> usize = const lambda() -> usize { return again(); };",
        "const func AGAIN() -> usize { return AGAIN(); }",
        "const func AGAIN() -> usize { return VALUE; } const VALUE: usize = AGAIN();",
        "trait Stepper { const STEP: const func() -> usize; }
         struct Adder {}
         impl AdderStepper = Adder(Stepper) { const STEP: const func() -> usize = go<Adder>; }
         const func go<T>() -> usize with(T: Stepper) { return T.STEP(); }
         const func AGAIN() -> usize { return go<Adder>(); }",
    ] {
        // The error is at the declaration, so a use adds none.
        for used in [
            "",
            "func build() -> [u8; AGAIN()] { let bytes: [u8; 6] = [0; 6]; return bytes; }",
        ] {
            let errors = source_errors(&format!("module app; {declarations} {used}"));

            assert_eq!(errors.len(), 1, "{declarations} {used}: {errors:?}");
        }
    }
}

#[test]
fn a_callable_in_a_constant_keeps_the_generic_arguments_around_it() {
    for body in [
        "const RUN: const func() -> usize = count<N>; return RUN();",
        "const RUN: const func() -> usize = const lambda() -> usize { return N; }; return RUN();",
        "const RUN: (const func() -> usize, usize) = (const lambda() -> usize { return N; }, 1);
         let run = RUN.0; return run();",
    ] {
        let errors = source_errors(&format!(
            "module app;
            const func count<const N: usize>() -> usize {{ return N; }}
            const func build<const N: usize>() -> usize {{ {body} }}
            func main() -> i32
            {{
                let low: [u8; build<2>()] = [0; 2];
                let high: [u8; build<5>()] = [0; 5];
                return 0;
            }}"
        ));

        assert_eq!(errors, [], "{body}");
    }
}

#[test]
fn a_callable_in_a_constant_of_a_trait_runs_with_the_implementation() {
    let errors = source_errors(
        "module app;
        trait Size
        {
            const SIZE: usize;

            static const func doubled() -> usize
            {
                const RUN: const func() -> usize = const lambda() -> usize { return SIZE % 100 * 2; };

                return RUN();
            }
        }
        struct Low {}
        struct High {}
        impl LowSize = Low(Size) { const SIZE: usize = 3; }
        impl HighSize = High(Size) { const SIZE: usize = 5; }
        func main() -> i32
        {
            let low: [u8; Low.doubled()] = [0; 6];
            let high: [u8; High.doubled()] = [0; 10];
            return 0;
        }",
    );

    assert_eq!(errors, []);
}

#[test]
fn a_callable_in_a_constant_keeps_its_requirements() {
    let errors = source_errors(
        "module app;
        const LESSEN: const func(pos value: usize) -> usize requires(value > 0) =
            const lambda(pos value: usize) -> usize requires(value > 0) { return value - 1; };
        const GOOD: usize = LESSEN(5);
        const BAD: usize = LESSEN(0);",
    );

    assert_eq!(errors, [(DiagnosticKind::CheckingRequirementNotProven, "LESSEN(0)".to_owned())]);
}

#[test]
fn a_static_and_a_constant_can_hold_a_function_that_only_runs_at_run_time() {
    let errors = source_errors(
        "module app;
        func one() -> i32 { return 1; }
        func two() -> i32 { return 2; }
        static ACTIONS: [func() -> i32; 2] = [one, two];
        const ACTION: func() -> i32 = two;
        const RESULT: i32 = ACTION();
        func main() -> i32 { let run = ACTIONS[1]; return run() + ACTION(); }",
    );

    assert_eq!(
        errors,
        [(DiagnosticKind::CheckingInvalidConstantExpression, "ACTION()".to_owned())]
    );
}
