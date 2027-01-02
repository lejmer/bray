use super::fixtures::compilation;
use bray_ir::{MirBinaryOperator, MirOperationKind, MirPanicCause, MirUnitKey};

/// Returns how many requirement checks of a program reach code generation.
fn runtime_checks(source: &str) -> usize {
    let compilation = compilation(source);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    compilation
        .codegen_instance_count_for_test(|key| matches!(key, bray_ir::MirUnitKey::Predicate(_)))
        .expect("the program must reach code generation")
}

#[test]
fn an_integer_operation_is_checked_at_run_time_unless_its_requirement_is_proven() {
    let unproven = r#"
        module app;

        func share(pos amount: u64, pos people: u64) -> u64
        {
            return amount / people;
        }

        func main()
        {
            share(6, 2);
        }
    "#;

    let proven = r#"
        module app;

        func share(pos amount: u64, pos people: u64) -> u64
            requires(people > 0)
        {
            return amount / people;
        }

        func main()
        {
            share(6, 2);
        }
    "#;

    assert_eq!(runtime_checks(unproven), 1);
    assert_eq!(runtime_checks(proven), 0);
}

#[test]
fn each_integer_operator_checks_only_what_can_fail() {
    // An unsigned sum is never negative, so only its upper limit is checked. A signed quotient also checks the minimum
    // divided by -1. A shift checks its amount, and a bitwise operation always has a result.
    let program = r#"
        module app;

        func sum(pos left: u8, pos right: u8) -> u8
        {
            return left + right;
        }

        func quotient(pos left: i32, pos right: i32) -> i32
        {
            return left / right;
        }

        func shifted(pos value: u32, pos amount: u32) -> u32
        {
            return value << amount;
        }

        func masked(pos value: u32, pos mask: u32) -> u32
        {
            return value & mask;
        }

        func main()
        {
            sum(1, 2);
            quotient(6, 2);
            shifted(1, 2);
            masked(3, 1);
        }
    "#;

    assert_eq!(runtime_checks(program), 4);
}

#[test]
fn a_compound_assignment_and_a_negation_are_checked() {
    let program = r#"
        module app;

        func grow(pos value: i64, pos extra: i64) -> i64
        {
            let mut total = value;
            total += extra;

            return -total;
        }

        func main()
        {
            grow(1, 2);
        }
    "#;

    // The sum checks both limits, and the negation checks the minimum.
    assert_eq!(runtime_checks(program), 3);
}

#[test]
fn a_checked_result_is_exact_after_its_check() {
    let program = r#"
        module app;

        func next(pos value: u8) -> u8
            ensures(result > value)
        {
            return value + 1;
        }

        func main()
        {
            next(1);
        }
    "#;

    assert_eq!(runtime_checks(program), 1);
}

#[test]
fn a_total_body_proves_its_integer_operations() {
    let unproven = compilation(
        r#"
        module app;

        func sum(pos left: u8, pos right: u8) -> u8
            executes(total)
        {
            return left + right;
        }
    "#,
    );

    let errors = unproven
        .check_diagnostics()
        .iter()
        .map(|diagnostic| {
            let notes = diagnostic.notes().iter().map(|note| note.kind()).collect::<Vec<_>>();

            (diagnostic.kind(), notes)
        })
        .collect::<Vec<_>>();

    assert_eq!(
        errors,
        [(
            bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            vec![bray_diagnostics::DiagnosticNoteKind::RequireIntegerOperation]
        )]
    );

    // No declaration in the source states what the operator requires, so the error can't quote it.
    let quotes_requirement = unproven
        .check_diagnostics()
        .iter()
        .flat_map(|diagnostic| diagnostic.labels())
        .flat_map(|label| label.args())
        .any(|argument| argument.name().as_str() == "contract_obligation");

    assert!(!quotes_requirement);

    let proven = r#"
        module app;

        func sum(pos left: u8, pos right: u8) -> u8
            requires(left <= 100, right <= 100)
            executes(total)
        {
            return left + right;
        }

        func main()
        {
            sum(1, 2);
        }
    "#;

    assert_eq!(runtime_checks(proven), 0);
}

#[test]
fn an_operand_survives_the_checks_of_a_later_operand() {
    // The checks of `second - 56_320` end the block in which the left side of the outer sum was calculated.
    let program = r#"
        module app;

        func combine(pos first: u32, pos second: u32) -> u32
        {
            if first >= 55_296 && first <= 56_319
            {
                return 65_536 + (first - 55_296 << 10) + (second - 56_320);
            }

            return first;
        }

        func main()
        {
            combine(55_300, 56_400);
        }
    "#;

    // Reaching code generation means that the lowered body is valid.
    runtime_checks(program);
}

/// Returns whether code generation finds that the check of an operation of `ty` on two constants always fails.
///
/// Code generation evaluates the check of constant operands. A check that passes leaves the operation, and a check that
/// fails leaves only its panic.
fn check_fails(ty: &str, left: &str, operator: &str, right: &str) -> bool {
    let source = format!(
        "module app;
        func compute() -> {ty}
        {{
            let left: {ty} = {left};
            let right: {ty} = {right};
            return left {operator} right;
        }}
        func main() {{ compute(); }}"
    );

    let compilation = compilation(&source);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let graph = compilation
        .codegen_graph_for_test()
        .expect("the program must reach code generation");

    let operations = || {
        graph
            .instances()
            .iter()
            .filter(|instance| !matches!(instance.key().template(), MirUnitKey::Predicate(_)))
            .flat_map(|instance| instance.mir().operations())
    };

    let operated = operations().any(|operation| {
        matches!(
            operation.kind(),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::Add | MirBinaryOperator::Multiply | MirBinaryOperator::Exponentiate,
                ..
            }
        )
    });

    let panics = operations().any(|operation| {
        matches!(
            operation.kind(),
            MirOperationKind::PanicReport { cause: MirPanicCause::Assertion(_), .. }
        )
    });

    assert_ne!(operated, panics, "{source}");

    panics
}

#[test]
fn a_check_compares_the_exact_result_of_the_widest_types() {
    // A check that wrapped like the operation would find that the maximum plus one is zero and fits.
    let u128_maximum = "340282366920938463463374607431768211455";

    assert!(check_fails("u128", u128_maximum, "+", "1"));
    assert!(!check_fails("u128", "340282366920938463463374607431768211454", "+", "1"));

    // 2^63 * 2^64 is one more than the maximum, and its negation is the minimum.
    assert!(check_fails("i128", "9223372036854775808", "*", "18446744073709551616"));
    assert!(!check_fails("i128", "-9223372036854775808", "*", "18446744073709551616"));
}

#[test]
fn a_power_must_fit_its_type() {
    for (ty, over, at) in [
        ("u8", ("2", "8"), ("2", "7")),
        ("i8", ("2", "7"), ("-2", "7")),
        ("u64", ("2", "64"), ("2", "63")),
        ("i64", ("2", "63"), ("-2", "63")),
    ] {
        assert!(check_fails(ty, over.0, "**", over.1), "{ty}: {over:?}");
        assert!(!check_fails(ty, at.0, "**", at.1), "{ty}: {at:?}");
    }
}

#[test]
fn an_integer_operation_through_its_trait_checks_its_requirement() {
    // A call through `Add.add` doesn't check the requirement of `+`, so the built-in implementation checks it.
    let generic = |ty: &str, operation: &str| {
        format!(
            r#"
            module app;

            func sum<T>(pos left: T, pos right: T) -> T
                with(T: Copyable, T: Add<T>, T(Add<T>).Output == T, T: Negate, T(Negate).Output == T)
            {{
                return {operation};
            }}

            func main()
            {{
                let left: {ty} = 6;
                let right: {ty} = 2;

                sum<{ty}>(left, right);
            }}
            "#
        )
    };

    assert!(runtime_checks(&generic("i32", "left + right")) > 0);
    assert!(runtime_checks(&generic("i32", "-left")) > 0);
}

#[test]
fn unsigned_types_have_no_negation_and_reals_no_remainder() {
    let is_rejected = |source: &str| {
        compilation(source)
            .check_diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.kind() == bray_diagnostics::DiagnosticKind::CheckingTypeLacksTrait)
    };

    for source in [
        "module app; func negate(pos value: u32) -> u32 { return -value; }",
        "module app; func rest(pos left: r64, pos right: r64) -> r64 { return left % right; }",
    ] {
        assert!(is_rejected(source), "{source}");
    }

    assert!(is_rejected(
        r#"
        module app;

        func negate<T>(pos value: T) -> T with(T: Copyable, T: Negate, T(Negate).Output == T)
        {
            return -value;
        }

        func main()
        {
            let value: u32 = 1;

            negate<u32>(value);
        }
        "#
    ));
}

#[test]
fn an_operator_on_an_integer_and_another_type_selects_a_source_implementation() {
    let scale = |family: &str| {
        format!(
            r#"
            module app;

            struct Duration
            {{
                seconds: u64;
            }}

            impl DurationScale = u64(Multiply<Duration>)
            {{
                type Output = Duration;

                func multiply(pos rhs: &Duration) -> Duration
                {{
                    return {{ seconds = rhs.seconds }};
                }}
            }}
            {family}

            func twice(pos duration: Duration) -> Duration
            {{
                let factor: u64 = 2;

                return factor * duration;
            }}

            func main()
            {{
                twice({{ seconds = 3 }});
            }}
            "#
        )
    };

    // `u64(Multiply<u64>)` is built in, so another application of `Multiply` for `u64` joins its family.
    let ungrouped = compilation(&scale(""));

    assert!(
        ungrouped.check_diagnostics().iter().any(|diagnostic| diagnostic.kind()
            == bray_diagnostics::DiagnosticKind::CheckingUngroupedImplementationOverloads)
    );

    assert_eq!(runtime_checks(&scale("overload u64(Multiply) = { DurationScale }")), 0);
}
