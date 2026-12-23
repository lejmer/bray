use crate::test_support::compilation;
use bray_compilation::Compilation;
use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind, SeverityKind};
use bray_testing::assert_goal_state_diagnostic_kind;

/// Compiles a program with the functions in `source`.
fn program(source: &str) -> Compilation {
    compilation(&format!(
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
    Other(mut counter: Counter);
    Fixed(counter: Counter);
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
    ))
}

/// Returns the errors of a program with the functions in `source`.
fn errors(source: &str) -> Vec<DiagnosticKind> {
    let compilation = program(source);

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
                "func run({parameter}) -> usize\n{{\n    if let .One(counter = mut counter) = choice\n    {{\n        {change}\n    }}\n\n    return 0;\n}}"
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

#[test]
fn an_assignment_to_an_unnamed_value_says_that_nothing_keeps_it() {
    for (change, hint) in [
        ("(first, second) = (second, first);", DiagnosticNoteKind::AssignToNamedStorage),
        ("make().value = 3;", DiagnosticNoteKind::AssignToNamedStorage),
        ("fixed.value = 3;", DiagnosticNoteKind::MakeStorageMutable),
        ("shared().value = 3;", DiagnosticNoteKind::MakeStorageMutable),
    ] {
        let source = format!(
            "func run(pos fixed: Counter)\n{{\n    let shared = lambda() -> &Counter borrows(&fixed) {{ return &fixed; }};\n    let mut first = 1;\n    let mut second = 2;\n    {change}\n}}"
        );

        let compilation = program(&source);

        let errors = compilation
            .check_diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
            .map(|diagnostic| {
                let hints = diagnostic.notes().iter().map(|note| note.kind()).collect::<Vec<_>>();

                (diagnostic.kind(), hints)
            })
            .collect::<Vec<_>>();

        assert_eq!(
            errors,
            [(DiagnosticKind::CheckingMissingMutationAuthority, vec![hint])],
            "{source}"
        );
    }
}

#[test]
fn a_pattern_name_without_mut_does_not_change() {
    for (pattern, subject) in [
        (".One(counter = {name})", "&mut choice"),
        (".One(counter = {name})", "choice"),
        ("?{name}", "optional"),
        ("({name}, _)", "pair"),
    ] {
        for (change, expected) in [
            ("counter = make();", DiagnosticKind::CheckingMissingMutationAuthority),
            ("counter.value = 3;", DiagnosticKind::CheckingMissingMutationAuthority),
            ("change(&mut counter);", DiagnosticKind::CheckingMissingMutationAuthority),
            ("counter.add();", DiagnosticKind::CheckingIncompatibleCandidate),
        ] {
            for (name, expected) in [("counter", vec![expected]), ("mut counter", Vec::new())] {
                let pattern = pattern.replace("{name}", name);

                let source = format!(
                    r#"
                    func run(pos mut choice: Choice, pos mut optional: Counter?, pos mut pair: (Counter, usize))
                    {{
                        match {subject}
                        {{
                            case {pattern} {{ {change} }}
                            case _ {{}}
                        }}
                    }}
                    "#
                );

                assert_eq!(errors(&source), expected, "{source}");
            }
        }
    }
}

#[test]
fn a_change_goes_through_every_pattern_name_on_its_way() {
    for (outer, inner, valid) in [
        ("mut outer", "mut counter", true),
        ("outer", "mut counter", false),
        ("mut outer", "counter", false),
    ] {
        let source = format!(
            r#"
            func run(pos mut pair: (Outer, usize))
            {{
                if let ({outer}, _) = pair
                {{
                    if let {{ inner = {inner} }} = outer
                    {{
                        counter.value = 3;
                    }}
                }}
            }}
            "#
        );

        let expected = (!valid).then_some(DiagnosticKind::CheckingMissingMutationAuthority);

        assert_eq!(errors(&source), expected.into_iter().collect::<Vec<_>>(), "{source}");
    }
}

#[test]
fn a_pattern_name_without_mut_still_changes_what_its_borrow_reaches() {
    for change in ["counter.value = 3;", "counter.add();", "change(counter);"] {
        let source = format!(
            "func run(pos optional: (&mut Counter)?)\n{{\n    if let ?counter = optional\n    {{\n        {change}\n    }}\n}}"
        );

        assert_eq!(errors(&source), [], "{source}");
    }
}

#[test]
fn a_name_of_several_alternatives_changes_only_what_each_of_them_may_change() {
    for (parameter, pattern, valid) in [
        (
            "mut pos choice: Choice",
            ".One(counter = mut counter) | .Other(counter = mut counter)",
            true,
        ),
        (
            "pos choice: &mut Choice",
            ".One(counter = mut counter) | .Other(counter = mut counter)",
            true,
        ),
        (
            "pos choice: Choice",
            ".One(counter = mut counter) | .Other(counter = mut counter)",
            false,
        ),
        (
            "pos choice: &Choice",
            ".One(counter = mut counter) | .Other(counter = mut counter)",
            false,
        ),
        (
            "pos choice: &mut Choice",
            ".One(counter = mut counter) | .Other(counter = counter)",
            false,
        ),
        (
            "pos choice: &mut Choice",
            ".One(counter = mut counter) | .Fixed(counter = mut counter)",
            false,
        ),
    ] {
        let expected = (!valid).then_some(DiagnosticKind::CheckingMissingMutationAuthority);

        let source = format!(
            "func run({parameter})\n{{\n    if let {pattern} = choice\n    {{\n        counter.value = 3;\n    }}\n}}"
        );

        assert_eq!(errors(&source), expected.into_iter().collect::<Vec<_>>(), "{source}");
    }
}

#[test]
fn a_name_of_several_alternatives_does_not_give_its_value_away() {
    let source = r#"
        func run(pos choice: Choice) -> Counter
        {
            if let .One(counter = counter) | .Other(counter = counter) = choice
            {
                return counter;
            }

            return make();
        }
    "#;

    assert_eq!(errors(source), [DiagnosticKind::CheckingMissingStorageOwnership]);
}

#[test]
fn an_assignment_needs_a_place_that_keeps_the_value() {
    for (assignment, valid) in [
        ("(first, second) = (1, 2);", false),
        ("make().value = 1;", false),
        ("reached(&mut counter).value = 1;", true),
    ] {
        let source = format!(
            r#"
            func reached(pos counter: &mut Counter) -> &mut Counter
            {{
                return counter;
            }}

            func run(pos mut counter: Counter, pos mut first: i32, pos mut second: i32)
            {{
                {assignment}
            }}
            "#
        );

        let expected = (!valid).then_some(DiagnosticKind::CheckingMissingMutationAuthority);

        assert_eq!(errors(&source), expected.into_iter().collect::<Vec<_>>(), "{source}");
    }
}
