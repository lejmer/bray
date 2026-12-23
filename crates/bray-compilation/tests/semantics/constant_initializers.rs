use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    module app;

    const SMALL: u8 = 3;

    struct Counter { mut value: usize; }

    impl Counter
    {
        const mut func add(pos amount: usize) { self.value += amount; }
    }

    const func double(pos value: usize) -> usize { return value * 2; }

    func runtime() -> usize { return 6; }
"#;

/// Checks that the constant `VALUE`, whose initializer is this expression, is 6.
fn assert_is_six(initializer: &str) {
    let source = format!(
        "{DECLARATIONS}
        const VALUE: usize = {initializer};

        func build() -> [u8; VALUE]
        {{
            let bytes: [u8; 6] = [0; 6];

            return bytes;
        }}"
    );

    assert_eq!(source_errors(&source), [], "{initializer}");
}

fn assert_errors(declarations: &str, expected: &[(DiagnosticKind, &str)]) {
    let expected = expected
        .iter()
        .map(|(kind, text)| (*kind, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(
        source_errors(&format!("{DECLARATIONS}{declarations}")),
        expected,
        "{declarations}"
    );
}

#[test]
fn an_initializer_runs_code_like_a_constant_function() {
    for initializer in [
        "match SMALL { case 3 { yield 6; } case _ { yield 2; } }",
        "{ let mut left: usize = 5; let mut total: usize = 1; while left > 0 { left -= 1; total += 1; } yield total; }",
        "{ let mut total: usize = 0; for index in total..4 { total += index; } yield total; }",
        "{ let mut counter: Counter = { value = 1 }; counter.add(5); yield counter.value; }",
        "{ let three: usize = 3; let filled: [usize; 3] = [each index in 0..3 { yield three * 2; }]; yield filled[2]; }",
        "{ let half: usize = 3; yield if half == 3 { yield double(half); } else { yield 0; }; }",
        "{ let maybe: usize? = 6; yield if let ?value = maybe { yield value; } else { yield 0; }; }",
        "{ let last: usize = 9; yield for index in 0..last { if index == 6 { break index; } } else { break 0; }; }",
    ] {
        assert_is_six(initializer);
    }
}

#[test]
fn a_generic_constant_runs_code_for_its_arguments() {
    assert_errors(
        "
        struct Sum<const N: usize>
        {
            const TOTAL: usize = { let mut total: usize = 0; for index in total..N { total += index; } yield total; };
        }

        func build() -> [u8; Sum<4>.TOTAL]
        {
            let bytes: [u8; 6] = [0; 6];

            return bytes;
        }",
        &[],
    );
}

#[test]
fn a_constant_in_a_block_runs_code() {
    assert_errors(
        "
        func build<T>(pos value: &T) -> [u8; 6]
        {
            const TOTAL: usize = { let mut total: usize = 0; for index in total..4 { total += index; } yield total; };
            const SAME: usize = match TOTAL { case 6 { yield TOTAL; } case _ { yield 0; } };

            let bytes: [u8; SAME] = [0; SAME];

            return bytes;
        }",
        &[],
    );
}

#[test]
fn a_constant_in_a_type_runs_code() {
    assert_errors(
        "
        struct Buffer { bytes: [u8; { let mut size: usize = 5; size += 1; yield size; }]; }

        func build(pos buffer: &Buffer) -> [u8; 6] { return buffer.bytes; }",
        &[],
    );
}

#[test]
fn a_constant_in_a_block_or_a_type_that_fails_gets_one_error() {
    for (declaration, kind, text) in [
        (
            "func build() -> usize { const SIZE: usize = { let zero: usize = 0; yield 1 / zero; }; return SIZE + SIZE; }",
            DiagnosticKind::CheckingConstantDivisionByZero,
            "1 / zero",
        ),
        (
            "struct Buffer { bytes: [u8; { let zero: usize = 0; yield 1 / zero; }]; }",
            DiagnosticKind::CheckingConstantDivisionByZero,
            "1 / zero",
        ),
        (
            "func build() -> usize { const SIZE: usize = { let mut size: usize = 1; while size > 0 { size += 1; } yield size; }; return SIZE; }",
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            "const SIZE: usize = { let mut size: usize = 1; while size > 0 { size += 1; } yield size; };",
        ),
    ] {
        assert_errors(declaration, &[(kind, text)]);
    }
}

#[test]
fn the_count_of_a_repeated_array_runs_code() {
    assert_errors(
        "
        func build() -> [u8; 6]
        {
            const SMALLER: usize = 5;

            return [0; { let mut count: usize = SMALLER; count += 1; yield count; }];
        }",
        &[],
    );

    assert_errors(
        "func build() -> [u8; 6] { return [0; { let zero: usize = 0; yield 1 / zero; }]; }",
        &[(DiagnosticKind::CheckingConstantDivisionByZero, "1 / zero")],
    );
}

#[test]
fn a_constant_has_the_type_that_it_declares() {
    assert_errors(
        "func inside() -> [u8; 2]
        {
            const PART: u32? = 7;
            const LIMIT: usize = if PART == 7 { yield 2; } else { yield 1; };

            let bytes: [u8; LIMIT] = [1, 2];

            return bytes;
        }",
        &[],
    );

    for (declarations, value) in [
        ("const PART: u32? = 7;", "PART == 7"),
        ("const PART: u32? = 7; const LIMIT: u32 = 7;", "PART == LIMIT"),
        ("const PART: u32? = 7; const LIMIT: u32? = PART;", "PART == LIMIT"),
        ("const PART: u32? = { let small: u32 = 3; yield small + 4; };", "PART == 7"),
        ("struct Part { value: u32? = 7; } const PART: Part = { };", "PART.value == 7"),
    ] {
        assert_errors(
            &format!("{declarations} const VALUE: [u8; if {value} {{ yield 1; }} else {{ yield 0; }}] = [3];"),
            &[],
        );
    }
}

#[test]
fn a_constant_does_not_borrow_a_static() {
    assert_errors(
        "static STORED: u8 = 1; const VALUE: u8 = { let stored = &STORED; yield 3; };",
        &[(DiagnosticKind::CheckingInvalidConstantExpression, "&STORED")],
    );
}

#[test]
fn an_initializer_has_to_end() {
    assert_errors(
        "const VALUE: usize = { let mut left: usize = 5; while left > 0 { left += 1; } yield left; };",
        &[(
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            "{ let mut left: usize = 5; while left > 0 { left += 1; } yield left; }",
        )],
    );

    assert_errors(
        "static STORED: usize = { loop {} };",
        &[(DiagnosticKind::CheckingExecutionGuaranteeNotProven, "{ loop {} }")],
    );
}

#[test]
fn an_initializer_calls_only_constant_functions() {
    assert_errors(
        "const VALUE: usize = { let mut left: usize = runtime(); while left > 0 { left -= 1; } yield left; };",
        &[(DiagnosticKind::CheckingInvalidConstantExpression, "runtime()")],
    );
}

#[test]
fn an_initializer_that_panics_has_no_value() {
    assert_goal_state_diagnostic_kind(
        compilation("module app; const VALUE: usize = { let size: usize = 3; assert(size == 4); yield size; };")
            .check_diagnostics(),
        DiagnosticKind::CheckingConstantEvaluationPanics,
    );

    for (initializer, expected) in [
        ("{ let size: usize = 3; assert(size == 4); yield size; }", "assert(size == 4)"),
        (
            "{ let size: usize = 3; if size == 3 { panic(\"no\"); } yield size; }",
            "panic(\"no\")",
        ),
    ] {
        assert_errors(
            &format!("const VALUE: usize = {initializer};"),
            &[(DiagnosticKind::CheckingConstantEvaluationPanics, expected)],
        );
    }

    assert_is_six("{ let size: usize = 6; if size == 3 { panic(\"no\"); } yield size; }");
}

#[test]
fn every_value_in_an_initializer_fits_its_type() {
    assert_errors(
        "const VALUE: usize = { let small: usize = 3 - 5; yield small + 6; };",
        &[(DiagnosticKind::CheckingConstantValueNotRepresentable, "3 - 5")],
    );

    assert_is_six("{ let small: usize = 3 - 5 + 4; yield small + 4; }");
}

#[test]
fn a_constant_that_fails_gets_one_error() {
    assert_errors(
        "
        const VALUE: usize = { let zero: usize = 0; yield 1 / zero; };
        const OTHER: usize = { let mut value: usize = VALUE; value += 1; yield value; };

        func first() -> usize { return VALUE + OTHER; }
        func second() -> [u8; VALUE] { return [0; VALUE]; }",
        &[(DiagnosticKind::CheckingConstantDivisionByZero, "1 / zero")],
    );
}

#[test]
fn a_constant_cannot_depend_on_itself_through_a_function() {
    assert_goal_state_diagnostic_kind(
        compilation(
            "module app;
             const func read() -> usize { return VALUE; }
             const VALUE: usize = { let mut value: usize = read(); value += 1; yield value; };",
        )
        .check_diagnostics(),
        DiagnosticKind::CheckingCyclicConstantDefinition,
    );
}

#[test]
fn a_constant_with_code_works_wherever_a_constant_is_needed() {
    assert_errors(
        "
        const LIMIT: usize = { let mut value: usize = 1; while value < 5 { value += 1; } yield value; };

        struct Bounded<const N: usize> requires(N <= LIMIT) { values: [u8; N]; }

        const func pick(pos value: usize) -> usize
        {
            return match value { case LIMIT { yield 1; } case _ { yield 2; } };
        }

        const func sized(value: usize = match SMALL { case 3 { yield 4; } case _ { yield 0; } }) -> usize
        {
            return value;
        }

        func fits(pos bounded: &Bounded<5>) -> ([u8; pick(5)], [u8; pick(4)], [u8; sized()])
        {
            return ([1], [1, 2], [1, 2, 3, 4]);
        }",
        &[],
    );
}

#[test]
fn checking_reports_a_static_whose_value_cannot_be_computed() {
    let declarations = "const func slow() -> i32
        {
            let mut value: i32 = 0;
            let end: i32 = 1000000000;

            for index in 0..end { value = index; }

            return value;
        }

        static VALUE: i32 = slow();";

    let kinds = source_errors(&format!("{DECLARATIONS}{declarations}"))
        .into_iter()
        .map(|(kind, _)| kind)
        .collect::<Vec<_>>();

    assert_eq!(kinds, [DiagnosticKind::CheckingConstantEvaluationStepLimitExceeded]);
}
