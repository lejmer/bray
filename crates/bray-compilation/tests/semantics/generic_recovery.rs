use crate::test_support::compilation;
use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn generic_reference_arity_recovers_without_disabling_call_inference() {
    const REFERENCE_TYPE: &str = "func(pos value: bool, pos other: bool) -> bool";

    for (expression, ty, valid) in [
        ("identity<bool>", REFERENCE_TYPE, false),
        ("identity<bool, bool, bool>", REFERENCE_TYPE, false),
        ("identity<bool, bool>", REFERENCE_TYPE, true),
        ("identity<bool>(true, true)", "bool", true),
        ("VALUE<1>", "i32", false),
        ("VALUE<1, 2, 3>", "i32", false),
        ("VALUE<1, 2>", "i32", true),
    ] {
        let source = format!(
            r#"
                module app;

                static VALUE<const N: i32, const M: i32>: i32 = N;

                func identity<T, U>(pos value: T, pos other: U) -> T with(disposable<U>())
                {{
                    return value;
                }}

                func check()
                {{
                    let value: {ty} = {expression};
                }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::BindingGenericArgumentCountMismatch);
        }
    }
}

/// A program whose `check` binds `let value = {call};` with a one-parameter generic `identity`.
fn compilation_calling_identity(call: &str) -> Compilation {
    compilation(&format!(
        r#"
            module app;

            func identity<T>(pos value: T) -> T
            {{
                return value;
            }}

            func check()
            {{
                let value = {call};
            }}
        "#
    ))
}

#[test]
fn generic_calls_reject_excess_explicit_arguments() {
    let application = compilation_calling_identity("identity<bool, bool>(true)");

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), DiagnosticKind::CheckingIncompatibleCandidate);
}

#[test]
fn malformed_generic_call_type_arguments_preserve_the_binding_error() {
    let application = compilation_calling_identity("identity<1>(true)");

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::BindingGenericArgumentMustBeType,
    );
}

#[test]
fn malformed_generic_type_forms_report_the_application_base() {
    for ty in ["(bool)<bool>", "Result<bool, bool> <bool>", "(bool?)<bool>"] {
        let source = format!(
            r#"
                module app;

                func check(pos value: {ty})
                {{
                }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::BindingGenericApplicationRequiresName,
        );
    }
}

#[test]
fn malformed_generic_applications_preserve_source_diagnostics() {
    for ty in [
        "Result",
        "Result<bool>",
        "Result<bool, bool, bool>",
        "Boxed",
        "Boxed<bool, bool>",
        "action",
        "action<bool, bool>",
        "&view Marker",
        "&view Marker<bool, bool>",
        "Boxed<Result<bool>>",
        "T<bool>",
        "bool<bool>",
        "T(Marker).Item",
    ] {
        let source = format!(
            r#"
                module app;

                struct Boxed<T>
                {{
                    value: T;
                }}

                callable action<T> = func(pos value: T) -> T;

                trait Marker<T>
                {{
                }}

                func check<T>(pos value: {ty})
                {{
                }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.kind() == DiagnosticKind::BindingGenericArgumentCountMismatch),
            "{source}\n{diagnostics:?}"
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::BindingGenericArgumentCountMismatch,
        );
    }
}

#[test]
fn malformed_generic_syntax_preserves_parser_diagnostics() {
    for ty in ["Result<, bool>"] {
        let source = format!(
            r#"
                module app;

                func check(pos value: {ty})
                {{
                }}
            "#
        );

        let application = compilation(&source);

        assert!(application.source_diagnostics().is_empty(), "{source}");

        let syntax = application.syntax_tree_result().diagnostics();

        assert!(syntax.has_errors(), "{source}");

        let diagnostics = application.check_diagnostics();

        for diagnostic in syntax.iter() {
            assert!(
                diagnostics.iter().any(|published| published.kind() == diagnostic.kind()),
                "{source}\n{diagnostics:?}"
            );
        }
    }
}

#[test]
fn a_borrowed_generic_argument_needs_no_parentheses() {
    let source = r#"
            module app;

            struct Cell { value: u32; }
            func pass<T>(pos value: T) -> T { return value; }

            func caller(pos cell: &Cell, pos slot: Result<&&mut u32, bool>, pos number: u32) -> bool
            {
                let passed = pass<&Cell>(cell);
                let other: Result<&Cell, bool> = Ok(cell);
                let wrapped = pass<Result<&Cell, bool>>(Ok(cell));
                let shifted = number >> 2;

                return number < 3 && number > 1;
            }
        "#;

    let application = compilation(source);

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );
}

#[test]
fn malformed_generic_trait_applications_recover_across_consumers() {
    for body in [
        r#"
                struct Value
                {
                }

                impl Value(Marker)
                {
                    func example()
                    {
                    }
                }
            "#,
        r#"
                struct Value
                {
                }

                impl Value(Marker)
                {
                }
            "#,
        r#"
                func check<T>(pos value: T) with(T: Marker)
                {
                }
            "#,
        r#"
                func check(pos value: bool) with(bool: Marker<bool, bool>)
                {
                }
            "#,
    ] {
        let source = format!(
            r#"
                module app;

                trait Marker<T>
                {{
                }}

                {body}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::BindingGenericArgumentCountMismatch,
        );
    }
}

#[test]
fn a_type_cannot_be_a_constant_argument() {
    let application = compilation(
        r#"
            module app;

            struct Sized<const N: usize> { value: u32; }

            func check(pos value: &Sized<[u8; 4]>) {}
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::BindingGenericArgumentMustBeConstant,
    );
}

#[test]
fn malformed_generic_type_arguments_recover_without_syntax_contract_failures() {
    for ty in ["Result<1, bool>", "Result<true, bool>", "Result<bool, 1>"] {
        let source = format!(
            r#"
                module app;

                func check(pos value: {ty})
                {{
                }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::BindingGenericArgumentMustBeType);
    }
}

#[test]
fn unresolved_trait_constraints_preserve_source_diagnostics() {
    let application = compilation(
        r#"
            module app;
            func check<T>(pos value: T) with(T: MissingTrait) {}
        "#,
    );

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), DiagnosticKind::BindingUnresolvedName);
}

#[test]
fn qualified_reference_diagnostics_cover_the_whole_expression() {
    for (expression, ty, kind, expected) in [
        (
            "app.identity<bool>",
            "func(pos value: bool, pos other: bool) -> bool",
            DiagnosticKind::BindingGenericArgumentCountMismatch,
            "app.identity<bool>",
        ),
        (
            "app.identity<bool, bool>",
            "i32",
            DiagnosticKind::CheckingIncompatibleExpressionType,
            "app.identity<bool, bool>",
        ),
        (
            "app.identity<bool, bool>(true, false)",
            "i32",
            DiagnosticKind::CheckingIncompatibleExpressionType,
            "app.identity<bool, bool>(true, false)",
        ),
    ] {
        let source = format!(
            r#"
                module app;

                func identity<T, U>(pos value: T, pos other: U) -> T with(disposable<U>())
                {{
                    return value;
                }}

                func check()
                {{
                    let value: {ty} = {expression};
                }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.kind() == kind)
            .unwrap_or_else(|| panic!("{source}\n{diagnostics:?}"));

        let range = application
            .text_span(diagnostic.primary_span().expect("the diagnostic has a source span"))
            .range();

        let start = usize::try_from(range.start().bytes()).expect("test offsets fit in usize");
        let end = usize::try_from(range.end().bytes()).expect("test offsets fit in usize");

        assert_eq!(&source[start..end], expected, "{diagnostic:#?}");

        assert_goal_state_diagnostic_kind(diagnostics, kind);
    }
}
