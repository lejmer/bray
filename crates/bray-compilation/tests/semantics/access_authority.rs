use crate::test_support::compilation;
use bray_diagnostics::{DiagnosticKind, SeverityKind};

/// Returns the errors of a program with the functions in `source`.
fn errors(source: &str) -> Vec<DiagnosticKind> {
    let compilation = compilation(&format!(
        r#"module app;

struct Counter
{{
    mut value: usize;
    fixed: usize;
}}

struct Holder
{{
    mut counter: &mut Counter;
}}

struct Reader
{{
    counter: &Counter;
}}

struct Outer
{{
    mut inner: Counter;
}}

static LOCKED: Counter =
{{
    value = 0,
    fixed = 0
}};

func change(pos counter: &mut Counter)
{{
}}

{source}
"#
    ));

    compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| diagnostic.kind())
        .collect()
}

#[test]
fn one_shared_borrow_on_a_path_makes_the_whole_path_shared() {
    for (source, expected) in [
        ("func run(pos holder: &mut Holder)\n{\n    holder.counter.value = 1;\n}", None),
        (
            "func run(pos holder: &Holder)\n{\n    holder.counter.value = 1;\n}",
            Some(DiagnosticKind::CheckingMissingMutationAuthority),
        ),
        (
            "func run(pos holder: &Holder)\n{\n    change(holder.counter);\n}",
            Some(DiagnosticKind::CheckingMissingMutationAuthority),
        ),
        (
            "func run(pos reader: &mut Reader)\n{\n    reader.counter.value = 1;\n}",
            Some(DiagnosticKind::CheckingMissingMutationAuthority),
        ),
    ] {
        assert_eq!(errors(source), expected.into_iter().collect::<Vec<_>>(), "{source}");
    }
}

#[test]
fn only_owned_storage_gives_its_value_away() {
    for (source, expected) in [
        ("func run(pos counter: Counter)\n{\n    let taken = counter;\n}", None),
        (
            "func run(pos counter: &Counter) -> &Counter\n{\n    let taken = counter;\n\n    return taken;\n}",
            None,
        ),
        (
            "func run(pos outer: &mut Outer)\n{\n    let taken = outer.inner;\n}",
            Some(DiagnosticKind::CheckingMissingStorageOwnership),
        ),
        (
            "func run()\n{\n    let taken = LOCKED;\n}",
            Some(DiagnosticKind::CheckingMissingStorageOwnership),
        ),
    ] {
        assert_eq!(errors(source), expected.into_iter().collect::<Vec<_>>(), "{source}");
    }
}

#[test]
fn code_that_never_runs_needs_the_same_authority() {
    let source = "func run(pos counter: &Counter)\n{\n    return;\n\n    counter.value = 1;\n}";

    assert!(
        errors(source).contains(&DiagnosticKind::CheckingMissingMutationAuthority),
        "{:?}",
        errors(source)
    );
}
