use bray_diagnostics::DiagnosticKind;

use crate::SelectedTarget;
use crate::test_support::{production_standard_library_compilation, source_function_body_key};

/// A resource type of the standard library whose `handle` field names the resource.
struct Owner {
    module: &'static str,
    name: &'static str,
}

const FILE: Owner = Owner { module: "std.fs", name: "File" };

const DIRECTORY: Owner = Owner { module: "std.fs", name: "Directory" };

const CHILD_INPUT: Owner = Owner { module: "std.process", name: "ChildInput" };

const CHILD_OUTPUT: Owner = Owner { module: "std.process", name: "ChildOutput" };

const LIBRARY: Owner = Owner { module: "std.dynamic", name: "DynamicLibrary" };

/// Returns the kinds of the errors in a trusted function of the standard library with these parameters and this body.
fn errors(module: &str, parameters: &str, body: &str) -> Vec<DiagnosticKind> {
    let source = format!(
        "trusted internal module {module}.fixture;

        using {module};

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

/// Returns the errors in a caller that owns `first` and `second` and closes both after this body.
fn owner_errors(owner: &Owner, body: &str) -> Vec<DiagnosticKind> {
    let Owner { module, name } = owner;

    errors(
        module,
        &format!("pos mut first: {module}.{name}, pos mut second: {module}.{name}"),
        &format!("{body} _ = first.close(); _ = second.close();"),
    )
}

fn assert_moves_with_its_ownership(owner: &Owner) {
    let Owner { module, name } = owner;
    let body = format!("let mut moved: {module}.{name} = first; first = second; second = moved;");

    assert_eq!(owner_errors(owner, &body), []);
}

fn assert_rejects_other_handles(owner: &Owner) {
    let Owner { module, name } = owner;

    for body in [
        format!("let mut forged: {module}.{name} = {{ handle = 5 }}; _ = forged.close();"),
        format!("let mut forged: {module}.{name} = {{ handle = first.handle }}; _ = forged.close();"),
        "first.handle = 5;".to_owned(),
        "first.handle = second.handle;".to_owned(),
    ] {
        assert_eq!(
            owner_errors(owner, &body),
            [DiagnosticKind::CheckingTrustedObligationNotProven],
            "{body}"
        );
    }
}

fn assert_requires_an_owner(module: &str, body: &str) {
    assert_eq!(
        errors(module, "", body),
        [DiagnosticKind::CheckingTrustedObligationNotProven],
        "{body}"
    );
}

#[test]
fn a_whole_file_moves_with_its_ownership() {
    assert_moves_with_its_ownership(&FILE);
}

#[test]
fn a_file_cannot_be_built_around_another_handle() {
    assert_rejects_other_handles(&FILE);
}

#[test]
fn a_file_handle_without_an_owner_cannot_be_closed_or_written() {
    assert_requires_an_owner("std.fs", "_ = trusted internal std.fs.platform_file_close(5);");
    assert_requires_an_owner("std.fs", "_ = trusted std.fs.write_all_file_handle(5, &b\"text\"[..]);");
}

#[test]
fn a_whole_directory_moves_with_its_ownership() {
    assert_moves_with_its_ownership(&DIRECTORY);
}

#[test]
fn a_directory_cannot_be_built_around_another_handle() {
    assert_rejects_other_handles(&DIRECTORY);
}

#[test]
fn a_directory_handle_without_an_owner_cannot_be_closed_or_read() {
    assert_requires_an_owner("std.fs", "_ = trusted internal std.fs.platform_directory_close(5);");
    assert_requires_an_owner("std.fs", "_ = trusted internal std.fs.directory_next(5);");
}

#[test]
fn a_whole_child_pipe_moves_with_its_ownership() {
    assert_moves_with_its_ownership(&CHILD_INPUT);
    assert_moves_with_its_ownership(&CHILD_OUTPUT);
}

#[test]
fn a_child_pipe_cannot_be_built_around_another_handle() {
    assert_rejects_other_handles(&CHILD_INPUT);
    assert_rejects_other_handles(&CHILD_OUTPUT);
}

#[test]
fn a_child_process_cannot_be_built_around_another_child() {
    for body in [
        "let forged: std.process.SpawnedChild = { handle = 5 };",
        "let forged: std.process.SpawnedChild = { handle = child.handle };",
        "child.handle = 5;",
    ] {
        assert_eq!(
            errors("std.process", "pos mut child: std.process.SpawnedChild", body),
            [DiagnosticKind::CheckingTrustedObligationNotProven],
            "{body}"
        );
    }
}

#[test]
fn a_process_handle_without_an_owner_cannot_be_used() {
    assert_requires_an_owner(
        "std.process",
        "_ = trusted internal std.process.platform_process_pipe_close(5);",
    );

    assert_requires_an_owner("std.process", "_ = trusted internal std.process.platform_child_dispose(5);");
}

#[test]
fn a_whole_dynamic_library_moves_with_its_ownership() {
    assert_moves_with_its_ownership(&LIBRARY);
}

#[test]
fn a_dynamic_library_cannot_be_built_around_another_handle() {
    assert_rejects_other_handles(&LIBRARY);
}

#[test]
fn a_library_handle_without_an_owner_cannot_be_released() {
    assert_requires_an_owner(
        "std.dynamic",
        "_ = trusted internal std.dynamic.platform_dynamic_library_close(5);",
    );
}

#[test]
fn a_time_zone_cannot_be_built_around_another_reference() {
    for body in [
        "let forged: std.time.TimeZoneReference = { handle = 5 };",
        "let forged: std.time.TimeZoneReference = { handle = zone.reference.handle };",
    ] {
        assert_eq!(
            errors("std.time", "pos zone: std.time.TimeZone", body),
            [DiagnosticKind::CheckingTrustedObligationNotProven],
            "{body}"
        );
    }
}
