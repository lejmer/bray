use bray_compilation::Compilation;
use bray_diagnostics::{DiagnosticArgName, DiagnosticKind};
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

/// A program in which `check` runs `statement` with an `i32`, a `u8`, a `u32` and an array of four bytes.
fn calling(statement: &str) -> Compilation {
    compilation(&format!(
        r#"
            module app;

            struct Holder {{ number: i32; }}
            struct Other {{}}

            trait Named {{ func name() -> i32; }}
            impl Holder(Named) {{ func name() -> i32 {{ return self.number; }} }}

            impl Holder
            {{
                func echo<T>(pos value: T) -> T {{ return value; }}
            }}

            func echo<T>(pos value: T) -> T {{ return value; }}
            func first<T>(pos a: T, pos b: T) -> T with(disposable<T>()) {{ return a; }}
            func chosen<R, T>(pos value: T) -> R? with(disposable<T>()) {{ return none; }}
            func empty<T>() -> T? {{ return none; }}
            func filled<T>(pos a: T, pos b: T? = none) -> T with(disposable<T>()) {{ return a; }}
            func present<T>(pos value: T?) -> T? {{ return value; }}
            func count<T, const N: usize>(pos items: &[T; N]) -> usize {{ return N; }}
            func beside<T>(pos value: T, pos other: &view Named) -> T {{ return value; }}

            func one<T>(pos value: T) -> T {{ return value; }}
            func two<T>(pos value: T, pos other: T) -> T with(disposable<T>()) {{ return value; }}
            overload some = {{ one, two }}

            func check(pos number: i32, pos small: u8, pos wide: u32, pos bytes: &[u8; 4], pos holder: &Holder) -> i32
            {{
                {statement}

                return number;
            }}
        "#
    ))
}

#[test]
fn ordinary_arguments_decide_generic_arguments() {
    for statement in [
        "let value: i32 = echo(number);",
        "let value: i32 = echo(1);",
        "let value: u8 = first(small, 1);",
        "let value: u8 = first(1, small);",
        "let value: u8? = chosen<u8>(number);",
        "let value: u8 = filled(small);",
        "let value: u8 = filled(1, small);",
        "let value: u8? = present(small);",
        "let value: usize = count(bytes);",
        "let value: i32 = holder.echo(number);",
        "let value: u8 = some(small);",
        "let value: u8 = some(1, small);",
        "let local = Holder { number = 1 }; let value: i32 = beside(number, &local);",
        "let value: i32 = echo(return 1);",
    ] {
        let application = calling(statement);

        assert!(
            !application.check_diagnostics().has_errors(),
            "{statement}\n{:?}",
            application.check_diagnostics()
        );
    }
}

#[test]
fn undecided_generic_arguments_are_named() {
    for (statement, parameter) in [
        ("let value: i32? = empty();", "T"),
        ("let value: u8? = chosen(number);", "R"),
    ] {
        let application = calling(statement);
        let diagnostics = application.check_diagnostics();

        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingUndecidedGenericArgument);

        let diagnostic = diagnostics
            .errors()
            .next()
            .unwrap_or_else(|| panic!("{statement} must be rejected"));

        assert!(
            diagnostic
                .args()
                .iter()
                .any(|argument| argument.name() == DiagnosticArgName::ReferencedName
                    && format!("{:?}", argument.value()).contains(parameter)),
            "{statement}\n{diagnostic:?}"
        );
    }
}

#[test]
fn arguments_that_disagree_have_the_wrong_type() {
    for statement in [
        "let value = first(number, wide);",
        "let value: u8 = echo(1);",
        "let value = count(number);",
        "let value = holder.echo<u8>(number);",
    ] {
        let application = calling(statement);
        let diagnostics = application.check_diagnostics();

        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingIncompatibleExpressionType);
        assert_eq!(diagnostics.errors().count(), 1, "{statement}\n{diagnostics:?}");
    }
}
