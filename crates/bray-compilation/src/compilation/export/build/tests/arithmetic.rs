use super::fixtures::compilation;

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
            vec![bray_diagnostics::DiagnosticNoteKind::GuardIntegerOperation]
        )]
    );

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
