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

    mut func add() -> usize
    {{
        self.value += 1;

        return self.value;
    }}

    consume mut func with_value(pos value: usize) -> Counter
    {{
        self.value = value;

        return self;
    }}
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

union Choice
{{
    One(mut counter: Counter);
    Neither;
}}

func make() -> Counter
{{
    return {{ value = 1, fixed = 2 }};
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
    for (function, is_allowed) in [
        ("func run(pos counters: &mut [Counter; 2]) { counters[0].add(); }", true),
        ("func run(pos counters: &mut [box Counter; 2]) { counters[0].add(); }", true),
        ("func run(pos counters: &mut [[Counter; 2]; 2]) { counters[0][1].add(); }", true),
        ("func run(mut counters: [Counter; 2]) { counters[0].add(); }", true),
        (
            "func run(pos counters: &mut [Counter]) { if counters.length() > 0 { counters[0].add(); } }",
            true,
        ),
        ("func run(pos counters: &mut [Counter; 2]) { counters[0..1][0].add(); }", true),
        ("func run(pos counters: &[Counter; 2]) { counters[0].add(); }", false),
        ("func run(counters: [Counter; 2]) { counters[0].add(); }", false),
        ("func run(pos counters: &mut [&Counter; 2]) { counters[0].add(); }", false),
        ("func run(pos counters: &[Counter; 2]) { counters[0..1][0].add(); }", false),
    ] {
        let expected = (!is_allowed).then_some(DiagnosticKind::CheckingIncompatibleCandidate);

        assert_eq!(errors(function), Vec::from_iter(expected), "{function}");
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

#[test]
fn a_mutable_method_changes_what_a_pattern_found_in_changeable_storage() {
    for (parameter, valid) in [
        ("mut pos choice: Choice", true),
        ("pos choice: &mut Choice", true),
        ("pos choice: Choice", false),
        ("pos choice: &Choice", false),
    ] {
        for change in ["return counter.add();", "counter.value = 3;"] {
            let expected = (!valid).then_some(DiagnosticKind::CheckingMissingMutationAuthority);

            let source = format!(
                "func run({parameter}) -> usize\n{{\n    if let .One(counter = counter) = choice\n    {{\n        {change}\n    }}\n\n    return 0;\n}}"
            );

            assert_eq!(errors(&source), expected.into_iter().collect::<Vec<_>>(), "{source}");
        }
    }
}

#[test]
fn a_mutable_method_can_change_a_temporary_value() {
    for (call, expected) in [
        ("make().add()", None),
        ("make().with_value(3).with_value(4).value", None),
        ("LOCKED.add()", Some(DiagnosticKind::CheckingIncompatibleCandidate)),
    ] {
        let source = format!("func run() -> usize\n{{\n    return {call};\n}}");

        assert_eq!(errors(&source), expected.into_iter().collect::<Vec<_>>(), "{source}");
    }
}
