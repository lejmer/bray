//! What a generic body needs from its arguments, checked for a call from another package.

use bray_diagnostics::DiagnosticKind;

use super::fixtures::{compilation, execution_consumer};
use crate::test_support::diagnostic_kinds;

const PROVIDER: &str = r#"
    module tools;

    func keep<T>(pos value: T?) with(disposable<T>()) {}

    public func local<T>(pos value: &T) with(disposable<T>()) { let copy: T? = none; }

    public func through_private<T>(pos value: &T) with(disposable<T>()) { hidden(value); }

    func hidden<T>(pos value: &T) with(disposable<T>()) { keep<T>(none); }

    public func in_lambda<T>(pos value: &T) with(disposable<T>()) { let call = lambda(pos inner: T?) {}; }

    public func counted<const N: usize>() -> usize
    {
        const REST: usize = 8 / N;

        return REST;
    }

    public func borrowed<T>(pos value: &T) { let shared = value; let nested: (&T)? = none; }
"#;

/// Returns the errors of a program that uses the functions of the other package.
fn errors(body: &str) -> Vec<DiagnosticKind> {
    let provider = compilation(PROVIDER);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let consumer = execution_consumer(
        &provider,
        &format!("module app; using example.package.tools; func run(pos bytes: &[u8], pos number: &u8) {{ {body} }}"),
    );

    diagnostic_kinds(consumer.check_diagnostics())
}

#[test]
fn a_call_that_the_body_in_another_package_cannot_run_is_an_error() {
    for (body, expected) in [
        ("example.package.tools.local(bytes);", DiagnosticKind::CheckingInvalidStoredType),
        (
            "example.package.tools.through_private(bytes);",
            DiagnosticKind::CheckingInvalidStoredType,
        ),
        (
            "example.package.tools.in_lambda(bytes);",
            DiagnosticKind::CheckingInvalidStoredType,
        ),
        (
            "_ = example.package.tools.counted<0>();",
            DiagnosticKind::CheckingConstantDivisionByZero,
        ),
    ] {
        assert_eq!(errors(body), [expected], "{body}");
    }
}

#[test]
fn a_call_that_the_body_in_another_package_can_run_is_accepted() {
    for body in [
        "example.package.tools.local(number);",
        "example.package.tools.through_private(number);",
        "example.package.tools.in_lambda(number);",
        "_ = example.package.tools.counted<2>();",
        "example.package.tools.borrowed(bytes);",
    ] {
        assert_eq!(errors(body), [], "{body}");
    }
}
