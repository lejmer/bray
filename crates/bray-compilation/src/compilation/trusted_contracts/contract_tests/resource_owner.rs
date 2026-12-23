use bray_diagnostics::DiagnosticKind;

use crate::SelectedTarget;
use crate::test_support::{production_standard_library_compilation, source_function_body_key};

const FILES: &str = "pos mut first: std.fs.File, pos mut second: std.fs.File";

/// Returns the kinds of the errors in a trusted function of the standard library with these parameters and this body.
fn errors(parameters: &str, body: &str) -> Vec<DiagnosticKind> {
    let source = format!(
        "trusted internal module std.fs.fixture;

        using std.fs;
        using std.io;

        trusted func caller({parameters})
        {{
            {body}
        }}"
    );

    let compilation = production_standard_library_compilation(SelectedTarget::baseline(), &source);

    let lowered = compilation
        .lowered_unit(source_function_body_key(&compilation, "caller"))
        .expect("the caller lowers");

    lowered.diagnostics().iter().map(|diagnostic| diagnostic.kind()).collect()
}

#[test]
fn a_whole_file_moves_with_its_ownership() {
    let body = "let mut moved = first; _ = moved.close(); _ = second.close();";

    assert_eq!(errors(FILES, body), []);
}

#[test]
fn a_file_cannot_be_built_around_another_handle() {
    for body in [
        "let mut forged: std.fs.File = { handle = 5 }; _ = forged.close();",
        "let mut forged: std.fs.File = { handle = first.handle }; _ = forged.close();",
        "first.handle = 5;",
        "first.handle = second.handle;",
    ] {
        let body = format!("{body} _ = first.close(); _ = second.close();");

        assert_eq!(
            errors(FILES, &body),
            [DiagnosticKind::CheckingTrustedObligationNotProven],
            "{body}"
        );
    }
}

#[test]
fn a_handle_without_an_owner_cannot_be_closed_or_written() {
    for body in [
        "_ = trusted internal std.fs.platform_file_close(5);",
        "_ = trusted std.fs.write_all_file_handle(5, &b\"text\"[..]);",
    ] {
        assert_eq!(errors("", body), [DiagnosticKind::CheckingTrustedObligationNotProven], "{body}");
    }
}
