//! Conditions that the callables and trait members of another package state.

use bray_diagnostics::DiagnosticKind;
use bray_ir::MirUnitKey;

use super::fixtures::{compilation, export, implementation_dependency};
use crate::test_support::compilation_with_dependencies;

/// Returns how many conditions the program that uses the module `api` of another package checks when it runs.
fn checked_conditions(library: &str, program: &str) -> usize {
    let provider = compilation(library);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let consumer = compilation_with_dependencies(program, [implementation_dependency(export(&provider))]);

    assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());

    consumer
        .codegen_instance_count_for_test(|key| matches!(key, MirUnitKey::Predicate(_)))
        .expect("the conditions must have code")
}

#[test]
fn a_condition_of_another_package_can_name_a_generic_constant() {
    let conditions = checked_conditions(
        r#"
            module api;

            func limited<const LIMIT: i32>(pos n: i32) -> i32
                requires(assert(n < LIMIT))
            {
                return n;
            }
        "#,
        r#"
            module app;

            using example.package.api;

            func main() -> i32
            {
                return through(3);
            }

            func through(pos n: i32) -> i32
            {
                return example.package.api.limited<5>(n);
            }
        "#,
    );

    assert_eq!(conditions, 1);
}

#[test]
fn conditions_of_another_package_can_call_the_members_of_its_traits() {
    let conditions = checked_conditions(
        r#"
            module api;

            trait Shelf
            {
                const LIMIT: i32;

                const func size() -> i32
                    executes(total, pure);

                func take(pos n: i32) -> i32
                    requires(assert(n < self.size()), assert(n < LIMIT));

                func next(pos n: i32) -> i32
                    requires(assert(n < self.size()))
                    ensures(assert(result < LIMIT))
                {
                    return n;
                }
            }

            trait Counted
            {
                const func size() -> i32
                    executes(total, pure);

                func put(pos n: i32) -> i32;
            }

            trait CheckedCounted = Counted
            {
                func put(pos n: i32) -> i32
                    requires(assert(n < self.size()));
            }
        "#,
        r#"
            module app;

            using example.package.api;

            struct Board
            {
                length: i32;
            }

            impl Board(example.package.api.Shelf)
            {
                const LIMIT: i32 = 1;

                const func size() -> i32
                    executes(total, pure)
                {
                    return self.length;
                }

                func take(pos n: i32) -> i32
                {
                    return n;
                }
            }

            impl Board(example.package.api.Counted)
            {
                const func size() -> i32
                    executes(total, pure)
                {
                    return self.length;
                }

                func put(pos n: i32) -> i32
                {
                    return n;
                }
            }

            func through_constraint<S>(pos shelf: &S) -> i32
                with(S: example.package.api.Shelf)
            {
                return shelf.next(shelf.take(1));
            }

            func through_view(pos counted: &view example.package.api.CheckedCounted, pos n: i32) -> i32
            {
                return counted.put(n);
            }

            func main() -> i32
            {
                let board = Board
                {
                    length = 4
                };

                return through_view(&board, through_constraint(&board));
            }
        "#,
    );

    // Two conditions each of `take` and of `next`, and one of `put`.
    assert_eq!(conditions, 5);
}

#[test]
fn a_restated_member_of_another_package_requires_what_the_trait_member_does() {
    let library = |requirement: &str| {
        format!(
            r#"
            module api;

            trait Source
            {{
                func at(pos n: i32) -> i32
                    requires({requirement});
            }}

            trait Positive = Source
            {{
                func at(pos n: i32) -> i32
                    ensures(result > 0);
            }}
        "#
        )
    };

    let program = r#"
        module app;

        using example.package.api;

        struct Value {}

        impl Value(example.package.api.Source)
        {
            func at(pos n: i32) -> i32
                ensures(result > 0)
            {
                return n;
            }
        }

        func through<S>(pos source: &S, pos n: i32) -> i32
            with(S: example.package.api.Positive)
        {
            return source.at(n);
        }

        func main() -> i32
        {
            let value: Value = {};

            return through(&value, 1);
        }
    "#;

    assert_eq!(checked_conditions(&library("assert(n > 0)"), program), 1);

    let provider = compilation(&library("n > 0"));
    let consumer = compilation_with_dependencies(program, [implementation_dependency(export(&provider))]);

    assert_eq!(
        crate::test_support::diagnostic_kinds(consumer.check_diagnostics()),
        [DiagnosticKind::CheckingRequirementNotProven]
    );
}

/// Checks that a program with errors has no code, and that building it reports them.
#[track_caller]
fn assert_build_reports(source: &str, expected: &[DiagnosticKind]) {
    let error = compilation_with_dependencies(source, [])
        .codegen_instance_count_for_test(|_| true)
        .expect_err("the program must not have code");

    let diagnostics = error.diagnostics().expect("the error belongs to the program");

    assert_eq!(crate::test_support::diagnostic_kinds(diagnostics), expected, "{source}");
}

#[test]
fn a_program_that_calls_a_value_with_an_error_in_its_condition_reports_the_error() {
    assert_build_reports(
        r#"
            module app;

            func size() -> i32
            {
                return 3;
            }

            func apply(pos function: func(n: i32) -> i32 requires(assert(n < size()))) -> i32
            {
                return function(n = 0);
            }

            func unchanged(n: i32) -> i32
            {
                return n;
            }

            func main() -> i32
            {
                return apply(unchanged);
            }
        "#,
        &[DiagnosticKind::CheckingInvalidConstantExpression],
    );
}

#[test]
fn a_program_that_calls_a_member_that_an_implementation_lacks_reports_the_error() {
    assert_build_reports(
        r#"
            module app;

            trait Source
            {
                func size() -> i32;
            }

            struct Value {}

            impl Value(Source) {}

            func size<S>(pos source: &S) -> i32
                with(S: Source)
            {
                return source.size();
            }

            func main() -> i32
            {
                let value: Value = {};

                return size(&value);
            }
        "#,
        &[DiagnosticKind::CheckingMissingTraitFulfillment],
    );
}
