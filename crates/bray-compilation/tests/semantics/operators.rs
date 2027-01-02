use crate::support::fixtures::source_errors;
use crate::test_support::{compilation, source_callable_body_key};
use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind};
use bray_messages::DiagnosticRenderer;
use bray_testing::{assert_goal_state_diagnostic_kind, assert_goal_state_diagnostic_outcome};

#[test]
fn unavailable_custom_operators_report_diagnostics_before_lowering() {
    let compilation = compilation(
        r#"module app;

struct Value {}

func compare(pos left: Value, pos right: Value) -> bool
{
    return left != right;
}
"#,
    );

    let key = source_callable_body_key(&compilation);

    let lowered = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("invalid custom operator must remain checkable: {error:?}"));

    assert!(lowered.value().is_none());

    assert_goal_state_diagnostic_kind(lowered.diagnostics(), DiagnosticKind::CheckingTypeLacksTrait);
}

#[test]
fn structures_without_primary_constructors_are_not_callable() {
    let compilation = compilation(
        r#"module app;

struct Value
{
    number: i32;
}

func create() -> Value
{
    return Value(1);
}
"#,
    );

    let key = source_callable_body_key(&compilation);

    let selections = compilation
        .semantic_selections(key.clone())
        .unwrap_or_else(|error| panic!("invalid structure call must be selectable: {error:?}"));

    assert_goal_state_diagnostic_kind(selections.diagnostics(), DiagnosticKind::CheckingNoUnnamedConstructor);

    let lowered = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("invalid structure call must remain checkable: {error:?}"));

    assert!(lowered.value().is_none());

    assert_goal_state_diagnostic_kind(lowered.diagnostics(), DiagnosticKind::CheckingNoUnnamedConstructor);
}

#[test]
fn built_in_operators_remain_available_without_trait_candidates() {
    let compilation = compilation(
        r#"module app;

func compare(pos left: i32, pos right: i32) -> bool
{
    return left != right;
}
"#,
    );

    let lowered = compilation
        .lowered_unit(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("built-in operator must lower: {error:?}"));

    assert!(lowered.value().is_some());

    assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());
}

#[test]
fn custom_operator_output_does_not_constrain_its_operand_to_a_scalar() {
    let compilation = compilation(
        r#"
        module app;

        @parts(Copyable)
        struct Value
        {
            number: i32;
        }

        impl ValueNegate = Value(Negate)
        {
            type Output = i32;

            func negate() -> i32
            {
                return self.number;
            }
        }

        func selected(pos value: Value) -> i32
        {
            return -value;
        }
    "#,
    );

    let key = crate::test_support::source_function_body_key(&compilation, "selected");

    let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

    assert!(!lowered.diagnostics().has_errors(), "{:#?}", lowered.diagnostics());

    let mir = crate::test_support::lowered_mir(&lowered);

    assert_eq!(mir.validate(), Ok(()));

    assert!(
        mir.operations()
            .iter()
            .any(|operation| matches!(operation.kind(), bray_ir::MirOperationKind::Call(_)))
    );
}

#[test]
fn a_literal_takes_its_type_from_the_result_of_a_generic_call() {
    for (expression, expected) in [
        ("counted(&[1, 2]) == 2", None),
        ("2 == counted(&[1, 2])", None),
        ("counted(&[counted(&[1, 2]), 2]) == 2", None),
        ("counted(&[{ yield 1; }]) + 1 == 2", None),
        (
            "counted(&[1, 2]) == signed()",
            Some(DiagnosticKind::CheckingIncompatibleExpressionType),
        ),
    ] {
        let source = format!(
            "module app;

            func counted<T>(pos value: &T) -> usize {{ return 2; }}

            func signed() -> i32 {{ return 2; }}

            func compare() -> bool {{ return {expression}; }}"
        );

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
    }
}

/// Declares a type with an implementation of `+` for each type of the right operand.
fn addable(operands: &[&str]) -> String {
    let implementations = operands
        .iter()
        .map(|operand| {
            format!(
                "impl Add_{operand} = Meters(Add<{operand}>)
                {{
                    type Output = Meters;
                    func add(pos rhs: &{operand}) -> Output {{ return self; }}
                }}"
            )
        })
        .collect::<String>();

    let names = operands.iter().map(|operand| format!("Add_{operand}")).collect::<Vec<_>>();

    let family = if names.len() > 1 {
        format!("overload Meters(Add) = {{ {} }}", names.join(", "))
    } else {
        String::new()
    };

    format!("module app; @parts(Copyable) struct Meters {{ mut value: i32; }} {implementations} {family}")
}

#[test]
fn a_literal_right_operand_gets_the_operand_type_of_the_only_implementation() {
    for (operands, literal) in [
        (&["u8"] as &[_], "3"),
        (&["i64"], "-1"),
        (&["usize"], "1 + 2"),
        (&["r32"], "1.5"),
        (&["i32"], "3"),
        (&["u8", "r32"], "3"),
        (&["u8", "r32"], "1.5"),
        (&["u8", "Meters"], "3"),
    ] {
        let source = format!(
            "{} func sum(pos length: Meters) -> Meters
            {{
                let mut total = length + {literal};

                total += {literal};

                return total;
            }}",
            addable(operands)
        );

        assert_eq!(source_errors(&source), [], "{source}");
    }
}

#[test]
fn a_literal_right_operand_that_fits_several_implementations_is_ambiguous() {
    let declarations = addable(&["i32", "u8"]);

    for (sum, is_ambiguous) in [("length + 3", true), ("length + count", false)] {
        let source = format!("{declarations} func sum(pos length: Meters, pos count: u8) {{ _ = {sum}; }}");
        let expected = is_ambiguous.then(|| (DiagnosticKind::CheckingAmbiguousCandidate, sum.to_owned()));

        assert_eq!(source_errors(&source), Vec::from_iter(expected), "{source}");
    }
}

#[test]
fn a_literal_right_operand_that_no_implementation_takes_is_an_error() {
    for (operand, literal, kind, text) in [
        ("u8", "1.5", DiagnosticKind::CheckingTypeLacksTrait, "length + 1.5"),
        ("r64", "3", DiagnosticKind::CheckingTypeLacksTrait, "length + 3"),
        ("bool", "1", DiagnosticKind::CheckingTypeLacksTrait, "length + 1"),
        // The literal has the type of the operand, which can't hold its value.
        ("u8", "300", DiagnosticKind::CheckingConstantLiteralNotRepresentable, "300"),
    ] {
        let source = format!(
            "{} func sum(pos length: Meters) {{ _ = length + {literal}; }}",
            addable(&[operand])
        );

        assert_eq!(source_errors(&source), [(kind, text.to_owned())], "{source}");
    }
}

#[test]
fn a_literal_right_operand_gets_the_operand_type_of_a_constraint() {
    let source = "module app;
        func same<T>(pos value: &T) -> bool with(T: Equatable<u8>) { return value.* == 3; }
        func either<T>(pos value: &T) -> bool with(T: Equatable<u8>) with(T: Equatable<u16>) { return value.* == 3; }";

    assert_eq!(
        source_errors(source),
        [(DiagnosticKind::CheckingAmbiguousCandidate, "value.* == 3".to_owned())]
    );
}

#[test]
fn a_literal_right_operand_keeps_its_own_type_for_a_generic_implementation() {
    let source = "module app;
        struct Meters { value: i32; }
        impl Meters(Add<Rhs>) { type Output = Rhs?; func add(pos rhs: &Rhs) -> Output { return none; } }
        func sum(pos length: Meters) -> i32? { return length + 3; }";

    assert_eq!(source_errors(source), []);
}

#[test]
fn a_built_in_operator_gives_a_literal_the_type_of_its_other_operand() {
    let source = "module app;
        func sum(pos count: u8, pos maybe: u8?) -> u8
        {
            if maybe == 3 { return count << 2; }
            return count + 3;
        }";

    assert_eq!(source_errors(source), []);
}

#[test]
fn a_compound_assignment_with_an_implementation_accepts_a_checked_right_operand() {
    let source = format!(
        "{} func sum(pos length: Meters, pos counts: &[u8]) -> Meters
        {{
            let mut total = length;

            total += counts[0] + counts[1];

            return total;
        }}",
        addable(&["u8"])
    );

    assert_eq!(source_errors(&source), [], "{source}");
}

#[test]
fn a_compound_assignment_accepts_the_right_operands_of_its_operator() {
    let declarations = addable(&["u8"]);

    for body in [
        "b += given();",
        "b = b + given();",
        "b += { yield given(); };",
        "count += given();",
        "rest %= 3.0;",
        "rest = rest % 3.0;",
        // The operator borrows the target after its right operand has run.
        "b += { b = other; yield given(); };",
        "b += { bump(&mut b); yield given(); };",
    ] {
        let source = format!(
            "{declarations}
            impl RealRemainder = r64(Remainder<r32>)
            {{
                type Output = r64;
                func remainder(pos rhs: &r32) -> Output {{ return self; }}
            }}
            func given() -> u8 {{ return 3; }}
            func bump(pos length: &mut Meters) {{ length.value = 1; }}
            func change(pos start: Meters, pos other: Meters) -> (Meters, u8, r64)
            {{
                let mut b = start;
                let mut count: u8 = 1;
                let mut rest: r64 = 1.0;

                count = 2;
                rest = 2.0;
                b = other;
                {body}

                return (b, count, rest);
            }}"
        );

        assert_eq!(source_errors(&source), [], "{body}");
    }
}

#[test]
fn a_constant_function_can_use_a_compound_assignment_with_an_implementation() {
    let source = "module app;
        @parts(Copyable) struct Meters { value: usize; }
        impl Meters(Add<u8>)
        {
            type Output = Meters;
            const func add(pos rhs: &u8) -> Output { return { value = self.value % 1000 + (rhs.* as usize) }; }
        }
        struct Pair { mut first: Meters; second: Meters; }
        const func sum() -> usize
        {
            let mut total: Meters = { value = 1 };
            let mut pair = Pair { first = { value = 10 }, second = { value = 20 } };
            total += 2;
            pair.first += 3;
            return (total + 1).value + pair.first.value;
        }
        const SUM: usize = sum();
        func filled(pos values: [u8; 17]) -> [u8; SUM] { return values; }";

    assert_eq!(source_errors(source), []);
}

#[test]
fn an_operator_names_the_trait_that_a_type_lacks() {
    let source = |expression: &str| {
        format!(
            "module app;
            struct Plain {{ value: i32; }}
            struct Holder<T> {{ value: T; }}
            impl HolderEquatable = Holder<T>(Equatable<Holder<T>>) with(T: Equatable<T>)
            {{
                func equals(pos rhs: &Holder<T>) -> bool {{ return self.value == rhs.value; }}
            }}
            func check<T>(
                pos plain: &Plain, pos holder: &Holder<Plain>, pos open: &T, pos count: i32, pos maybe: i32?,
                pos text: string, pos outcome: Result<i32, string>, pos flag: bool, pos pair: (i32, Plain),
            )
            {{
                _ = {expression};
            }}"
        )
    };

    let implement = Some(DiagnosticNoteKind::ImplementLackedTrait);
    let take = Some(DiagnosticNoteKind::TakeTraitFromParts);

    for (expression, message, note) in [
        ("plain == plain", "app.Plain doesn't implement Equatable<app.Plain>", take),
        ("plain != plain", "app.Plain doesn't implement Equatable<app.Plain>", take),
        ("plain < plain", "app.Plain doesn't implement Comparable<app.Plain>", take),
        // The part of a type that lacks the trait is what the program has to change.
        ("holder == holder", "app.Plain doesn't implement Equatable<app.Plain>", take),
        ("pair == pair", "app.Plain doesn't implement Equatable<app.Plain>", take),
        // The parts of a type only compare it with itself.
        ("plain.* == count", "app.Plain doesn't implement Equatable<i32>", implement),
        ("plain.* == 1", "app.Plain doesn't implement Equatable<i32>", implement),
        ("plain.* + plain.*", "app.Plain doesn't implement Add<app.Plain>", implement),
        ("-plain.*", "app.Plain doesn't implement Negate", implement),
        (
            "open == open",
            "T doesn't implement Equatable<T>",
            Some(DiagnosticNoteKind::ConstrainTypeParameter),
        ),
        (
            "maybe + 1",
            "i32? doesn't implement Add<i32>",
            Some(DiagnosticNoteKind::UsePresentValue),
        ),
        (
            "outcome + 1",
            "Result<i32, string> doesn't implement Add<i32>",
            Some(DiagnosticNoteKind::HandleResult),
        ),
        (
            "text + text",
            "string doesn't implement Add<string>",
            Some(DiagnosticNoteKind::JoinTextsWithTemplate),
        ),
        ("flag + flag", "bool doesn't implement Add<bool>", None),
    ] {
        let compilation = compilation(&source(expression));

        let [diagnostic] = compilation.check_diagnostics().iter().collect::<Vec<_>>()[..] else {
            panic!("{expression}: {:#?}", compilation.check_diagnostics());
        };

        assert_eq!(diagnostic.kind(), DiagnosticKind::CheckingTypeLacksTrait, "{expression}");

        assert_eq!(
            DiagnosticRenderer::english().render(diagnostic).message(),
            format!("{message}, which is needed here")
        );

        assert_eq!(diagnostic.notes().first().map(|note| note.kind()), note, "{expression}");
    }
}

#[test]
fn a_try_before_an_operation_says_which_parentheses_it_needs() {
    let compilation_of = |expression: &str| {
        compilation(&format!(
            "module app;
            struct Plain {{ value: i32; }}
            func next() -> Result<i32, bool> {{ return Ok(1); }}
            func check(pos plain: Plain) -> Result<i32, bool>
            {{
                _ = {expression};

                return Ok(1);
            }}"
        ))
    };

    for (expression, kind, note) in [
        (
            "try next() == 0",
            DiagnosticKind::CheckingTypeLacksTrait,
            DiagnosticNoteKind::ParenthesizeTriedValue,
        ),
        (
            "try next() + 1",
            DiagnosticKind::CheckingTypeLacksTrait,
            DiagnosticNoteKind::ParenthesizeTriedValue,
        ),
        (
            "try next() + try next()",
            DiagnosticKind::CheckingTypeLacksTrait,
            DiagnosticNoteKind::ParenthesizeTriedValue,
        ),
        (
            "try next() * 2 > 3",
            DiagnosticKind::CheckingTypeLacksTrait,
            DiagnosticNoteKind::ParenthesizeTriedValue,
        ),
        (
            "try next() as i64",
            DiagnosticKind::CheckingNoConversion,
            DiagnosticNoteKind::ParenthesizeTriedValue,
        ),
        // Without a `try` around it, the operation needs one.
        (
            "next() == 0",
            DiagnosticKind::CheckingTypeLacksTrait,
            DiagnosticNoteKind::HandleResult,
        ),
        (
            "try (next() == 0)",
            DiagnosticKind::CheckingTypeLacksTrait,
            DiagnosticNoteKind::ParenthesizeTriedValue,
        ),
    ] {
        let compilation = compilation_of(expression);

        let [diagnostic] = compilation.check_diagnostics().iter().collect::<Vec<_>>()[..] else {
            panic!("{expression}: {:#?}", compilation.check_diagnostics());
        };

        assert_eq!(diagnostic.kind(), kind, "{expression}");

        assert_eq!(
            diagnostic.notes().iter().map(|note| note.kind()).collect::<Vec<_>>(),
            [note],
            "{expression}"
        );
    }

    for expression in [
        "(try next()) == 0",
        "(try next()) + (try next())",
        "1 + try next()",
        "(try next()) as i64",
    ] {
        let compilation = compilation_of(expression);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{expression}: {:#?}",
            compilation.check_diagnostics()
        );
    }
}

#[test]
fn an_operand_with_an_error_of_its_own_gives_no_second_error() {
    let errors = source_errors(
        "module app;
        struct Plain { value: i32; }
        func check(pos plain: &Plain) { _ = plain.* == missing; _ = plain.other == plain.value; }",
    );

    assert!(
        errors.iter().all(|(kind, _)| *kind != DiagnosticKind::CheckingTypeLacksTrait),
        "{errors:?}"
    );
}
