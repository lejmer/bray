use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = "
    module app;

    trait Maker
    {
        static const func base(pos value: usize) -> usize;

        static const func next(pos value: usize) -> usize { return value % 100 + 1; }

        func size() -> usize;
    }

    struct Two
    {
        width: usize;

        static const func triple(pos value: usize) -> usize { return value % 100 * 3; }

        static func plain(pos value: usize) -> usize { return value; }

        static func flag(pos value: bool) -> bool { return value; }

        static func bounded(pos value: usize) -> usize executes(pure) { return value; }

        static func same_value<T>(pos value: &T) -> &T { return value; }

        static func limited<T>(pos value: &T) -> usize with(T: Maker) { return 1; }

        func add(pos value: usize) -> usize { return self.width + value; }

        overload any = { plain, flag, }
    }

    impl TwoMaker = Two(Maker)
    {
        static const func base(pos value: usize) -> usize { return value % 100 * 2; }

        func size() -> usize { return self.width; }
    }

    struct Boxed<T>
    {
        item: T;

        static func pass(pos value: &T) -> &T { return value; }

        static func turn<U>(pos value: &T, pos other: &U) -> &U { return other; }
    }

    impl BoxedMaker = Boxed<T>(Maker)
    {
        static const func base(pos value: usize) -> usize { return value % 100 * 5; }

        func size() -> usize { return 1; }
    }

    struct Holder { change: func(pos value: usize) -> usize; }

    overload any_plain = { plain_usize, plain_bool, }

    func plain_usize(pos value: usize) -> usize { return value; }

    func plain_bool(pos value: bool) -> bool { return value; }

    func apply(pos change: func(pos value: usize) -> usize) -> usize { return change(1); }

    func apply_flag(pos change: func(pos value: bool) -> bool) {}

    func take_number(pos value: i32) {}

    overload start = { apply, apply_flag, take_number, }

    func change_each<T>(pos value: T, pos change: func(pos value: T) -> T) -> T { return change(value); }

    func only<T>(pos change: func(pos value: T) -> T) {}

    func only_const<T>(pos change: const func(pos value: T) -> T) {}

    func apply_const(pos change: const func(pos value: usize) -> usize) -> usize { return change(1); }

    func take_flag(pos value: bool) {}

    overload start_const = { apply_const, take_flag, }

    func apply_generic<T>() -> usize with(T: Maker)
    {
        let first: const func(pos value: usize) -> usize = T.base;
        let second: const func(pos value: usize) -> usize = T(Maker).next;

        return first(1) + second(1);
    }
";

fn errors_in(body: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&format!(
        "{DECLARATIONS}
        func check(pos two: Two) {{ {body} }}"
    ))
}

#[test]
fn a_function_of_a_type_or_a_trait_is_a_value() {
    for body in [
        "let run: func(pos value: usize) -> usize = Two.plain;",
        "let run: func(pos value: usize) -> usize = Two.bounded;",
        "let run: func(pos value: usize) -> usize executes(pure) = Two.bounded;",
        "let run: (func(pos value: usize) -> usize)? = Two.plain;",
        "let run: func(pos value: &u8) -> &u8 = Two.same_value<u8>;",
        "let run: func(pos value: &i32) -> &i32 = Boxed<i32>.pass;",
        "let run: func(pos value: &u8, pos other: &i32) -> &i32 = Boxed<u8>.turn<i32>;",
        "let run: const func(pos value: usize) -> usize = Two.base;",
        "let run: const func(pos value: usize) -> usize = Two.next;",
        "let run: const func(pos value: usize) -> usize = Two(Maker).base;",
        "let run: const func(pos value: usize) -> usize = Boxed<u8>(Maker).next;",
        "let result = apply(Two.plain) + apply_const(Two(Maker).next) + apply_generic<Two>();",
        "let holder: Holder = { change = Two.plain }; let result = holder.change(1);",
        "let table: [const func(pos value: usize) -> usize; 2] = [Two.triple, Two.base];",
        "let pair: (func(pos value: usize) -> usize, usize) = (Two.plain, 1);",
    ] {
        assert_eq!(errors_in(body), [], "{body}");
    }
}

#[test]
fn a_member_function_that_does_not_fit_its_context_has_one_error() {
    for (body, kind, source) in [
        (
            "let run: func(pos value: bool) -> usize = Two.plain;",
            DiagnosticKind::CheckingIncompatibleExpressionType,
            "Two.plain",
        ),
        (
            "let run: func(pos value: usize) -> usize executes(pure) = Two.plain;",
            DiagnosticKind::CheckingIncompatibleExpressionType,
            "Two.plain",
        ),
        (
            "let run: func(pos value: usize) -> usize = Two.triple;",
            DiagnosticKind::CheckingIncompatibleExpressionType,
            "Two.triple",
        ),
        (
            "let run: usize = Two.plain;",
            DiagnosticKind::CheckingIncompatibleExpressionType,
            "Two.plain",
        ),
        (
            "let run: func(pos value: &u8) -> &u8 = Two.same_value;",
            DiagnosticKind::BindingGenericArgumentCountMismatch,
            "Two.same_value",
        ),
        (
            "let run: func(pos value: usize) -> usize = Two.plain<u8>;",
            DiagnosticKind::BindingGenericArgumentCountMismatch,
            "Two.plain<u8>",
        ),
        (
            "let run: func(pos value: &u8) -> usize = Two.limited<u8>;",
            DiagnosticKind::CheckingStaticConstraintUnsatisfied,
            "Two.limited<u8>",
        ),
        (
            "let run = Two.plain;",
            DiagnosticKind::CheckingCannotInferExpressionType,
            "Two.plain",
        ),
        (
            "let run = &Two.plain;",
            DiagnosticKind::CheckingCannotInferExpressionType,
            "Two.plain",
        ),
        (
            "let run: func(pos value: usize) -> usize = two.plain;",
            DiagnosticKind::CheckingNoApplicableCandidate,
            "two.plain",
        ),
        (
            "let run: func(pos value: usize) -> usize = Holder(Maker).next;",
            DiagnosticKind::CheckingMissingViewImplementation,
            "Holder(Maker).next",
        ),
        (
            "let result = Holder(Maker).next(1);",
            DiagnosticKind::CheckingMissingViewImplementation,
            "Holder(Maker).next",
        ),
        (
            "let width = two.width<u8>;",
            DiagnosticKind::BindingGenericArgumentCountMismatch,
            "two.width<u8>",
        ),
    ] {
        assert_eq!(errors_in(body), [(kind, source.to_owned())], "{body}");
    }
}

#[test]
fn a_method_or_an_overload_is_no_value() {
    for (body, source) in [
        ("let run = two.add;", "two.add"),
        ("let run: func(pos value: usize) -> usize = two.add;", "two.add"),
        ("let run: func(pos value: usize) -> usize = Two.add;", "Two.add"),
        ("let run: func() -> usize = Two(Maker).size;", "Two(Maker).size"),
        ("let seen: &view Maker = &two; let run = seen.size;", "seen.size"),
        ("let run: func(pos value: usize) -> usize = Two.any;", "Two.any"),
        ("let run: func(pos value: usize) -> usize = any_plain;", "any_plain"),
    ] {
        assert_eq!(
            errors_in(body),
            [(DiagnosticKind::CheckingCallRequired, source.to_owned())],
            "{body}"
        );
    }

    let compilation = compilation(&format!("{DECLARATIONS} func check(pos two: Two) {{ let run = two.add; }}"));

    assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingCallRequired);
}

#[test]
fn each_path_without_an_implementation_has_its_own_error() {
    assert_eq!(
        errors_in("let first = Holder(Maker).next(1); let second = Holder(Maker).base(1);"),
        [
            (
                DiagnosticKind::CheckingMissingViewImplementation,
                "Holder(Maker).next".to_owned()
            ),
            (
                DiagnosticKind::CheckingMissingViewImplementation,
                "Holder(Maker).base".to_owned()
            ),
        ]
    );
}

#[test]
fn a_constant_calls_the_member_function_that_it_stands_for() {
    let errors = |value: &str| {
        source_errors(&format!(
            "{DECLARATIONS}
            struct Sized<T> with(T: Maker)
            {{
                items: [u8;
                {{
                    const STEP: const func(pos value: usize) -> usize = T.next;

                    yield STEP(5);
                }}];
            }}

            const func through<T>(pos value: usize) -> usize with(T: Maker)
            {{
                const FIRST: const func(pos value: usize) -> usize = T.base;
                const SECOND: const func(pos value: usize) -> usize = T(Maker).next;

                return SECOND(FIRST(value));
            }}

            const TRIPLE: const func(pos value: usize) -> usize = Two.triple;
            const BASE: const func(pos value: usize) -> usize = Two(Maker).base;
            const NEXT: const func(pos value: usize) -> usize = Boxed<u8>.next;

            const func six() -> usize {{ return {value}; }}

            func build() -> [u8; six()] {{ let bytes: [u8; 6] = [0; 6]; return bytes; }}

            func sized() -> Sized<Two> {{ return {{ items = [0; 6] }}; }}"
        ))
    };

    for value in [
        "TRIPLE(2)",
        "BASE(3)",
        "NEXT(5)",
        "through<Boxed<u8>>(1)",
        "through<Two>(1) % 100 + 3",
    ] {
        assert_eq!(errors(value), [], "{value}");
    }

    assert_eq!(errors("NEXT(6)").len(), 1);
}

#[test]
fn a_member_function_is_an_argument_of_an_overloaded_or_generic_call() {
    for body in [
        "let result = start(Two.plain);",
        "start(Two.flag);",
        "let result = start_const(Two.triple);",
        "let result = start_const(Two.base);",
        "let result = start_const(Two(Maker).next);",
        "let result = start_const(Boxed<u8>(Maker).next);",
        "let result = start(if two.width == 0 { yield Two.plain; } else { yield plain_usize; });",
        "let result = start({ yield Two.plain; });",
        "only(Two.plain);",
        "only(Two.flag);",
        "only_const(Two(Maker).next);",
        "let result: usize = change_each(two.width, Two.plain);",
        "let result: bool = change_each(true, Two.flag);",
        "only(match two.width { case 0 { yield Two.plain; } case _ { yield plain_usize; } });",
    ] {
        assert_eq!(errors_in(body), [], "{body}");
    }

    for (body, kind, source) in [
        ("start(Two.missing);", DiagnosticKind::BindingUnresolvedName, "Two.missing"),
        ("start(missing);", DiagnosticKind::BindingUnresolvedName, "missing"),
        ("start(missing());", DiagnosticKind::BindingUnresolvedName, "missing"),
        ("start(two.missing);", DiagnosticKind::BindingUnresolvedName, "two.missing"),
        ("only(Two.missing);", DiagnosticKind::BindingUnresolvedName, "Two.missing"),
        (
            "start(Two.same_value<u8>);",
            DiagnosticKind::CheckingIncompatibleCandidate,
            "start(Two.same_value<u8>)",
        ),
        (
            "start(Two.plain<u8>);",
            DiagnosticKind::BindingGenericArgumentCountMismatch,
            "Two.plain<u8>",
        ),
    ] {
        assert_eq!(errors_in(body), [(kind, source.to_owned())], "{body}");
    }
}
