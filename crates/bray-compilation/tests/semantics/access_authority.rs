use crate::test_support::compilation;
use bray_diagnostics::{DiagnosticKind, SeverityKind};
use bray_testing::assert_goal_state_diagnostic_kind;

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
fn a_changing_method_needs_an_element_that_can_change() {
    let counters = "impl Counter { mut func add() { self.value = 1; } }";

    for (function, is_allowed) in [
        ("func run(pos counters: &mut [Counter; 2]) { counters[0].add(); }", true),
        ("func run(pos counters: &mut [box Counter; 2]) { counters[0].add(); }", true),
        ("func run(pos counters: &mut [[Counter; 2]; 2]) { counters[0][1].add(); }", true),
        ("func run(mut counters: [Counter; 2]) { counters[0].add(); }", true),
        (
            "func run(pos counters: &mut [Counter]) { if counters.length() > 0 { counters[0].add(); } }",
            true,
        ),
        ("func run(pos counters: &[Counter; 2]) { counters[0].add(); }", false),
        ("func run(counters: [Counter; 2]) { counters[0].add(); }", false),
        ("func run(pos counters: &mut [&Counter; 2]) { counters[0].add(); }", false),
    ] {
        let expected = (!is_allowed).then_some(DiagnosticKind::CheckingIncompatibleCandidate);

        assert_eq!(
            errors(&format!("{counters} {function}")),
            Vec::from_iter(expected),
            "{function}"
        );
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
fn storage_without_a_fixed_size_is_no_value() {
    for (body, count) in [
        ("let part = values[1..2];", 1),
        ("_ = values[1..2];", 1),
        ("let part = { yield values[1..2]; };", 1),
        ("let pair = (values[1..2], 1);", 1),
        (
            "let part = if values[0] == 1 { yield values[1..2]; } else { yield values[0..1]; };",
            2,
        ),
        ("let shared = &values[1..2]; let part = shared.*;", 1),
        ("let part = &values[1..2]; let count = part.length();", 0),
    ] {
        let source = format!("func run(pos values: [usize; 3])\n{{\n    {body}\n}}");

        assert_eq!(errors(&source), vec![DiagnosticKind::CheckingUnsizedValue; count], "{source}");
    }

    let compilation = compilation(
        "module app; trait Read { func value() -> u32; } func run(pos reader: &view Read) { let held = reader.*; }",
    );

    assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingUnsizedValue);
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
