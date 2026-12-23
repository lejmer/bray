use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

const JOBS: &str = r#"
    module app;

    trait Job { func pages() -> u32; }

    struct Print { value: u32; }
    struct Scan { value: u32; }
    struct Note { value: u32; }

    impl PrintJob = Print(Job) { func pages() -> u32 { return self.value; } }
    impl ScanJob = Scan(Job) { func pages() -> u32 { return self.value; } }

    func show_job(pos job: &view Job) {}
    func show_flag(pos flag: bool) {}
    overload show = { show_job, show_flag }

    func change_job(pos job: &mut view Job) {}
    func change_flag(pos flag: bool) {}
    overload change = { change_job, change_flag }

    func keep_job(pos job: box view Job) {}
    func keep_flag(pos flag: bool) {}
    overload keep = { keep_job, keep_flag }

    func maybe_job(pos job: (&view Job)?) {}
    func maybe_flag(pos flag: bool) {}
    overload maybe = { maybe_job, maybe_flag }

    func look_job(pos job: &view Job) {}
    func look_print(pos job: &Print) {}
    overload look = { look_job, look_print }

    func store_job(pos job: box view Job) {}
    func store_print(pos job: box Print) {}
    overload store = { store_job, store_print }

    struct Desk { value: u32; }

    impl Desk
    {
        func put_job(pos job: box view Job) {}
        func put_flag(pos flag: bool) {}
        overload put = { put_job, put_flag }
    }

    func print() -> box Print { return box(Print { value = 1 }); }
    func scan() -> box Scan { return box(Scan { value = 1 }); }
    func note() -> box Note { return box(Note { value = 1 }); }
"#;

fn errors(body: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&format!(
        "{JOBS} func caller(pos first: bool, pos desk: &Desk, pos a: &Print, pos b: &Scan, pos c: &Note, \
         pos m: &mut Print, pos n: &mut Note) {{ {body} }}"
    ))
}

/// Checks that every body has exactly the expected errors, and names all that don't.
fn assert_errors(bodies: &[&str], expected: &[DiagnosticKind]) {
    let failing = bodies
        .iter()
        .map(|body| (*body, errors(body)))
        .filter(|(_, errors)| !errors.iter().map(|(kind, _)| kind).eq(expected))
        .collect::<Vec<_>>();

    assert!(failing.is_empty(), "{failing:#?}");
}

#[test]
fn an_overload_takes_an_argument_that_can_form_the_view_of_one_arm() {
    assert_errors(
        &[
            "show(&a.*);",
            "change(&mut m.*);",
            "keep(box(Print { value = 1 }));",
            "keep(print());",
            "let job = print(); keep(job);",
            "maybe(&a.*);",
            "desk.put(print());",
            "show(true);",
        ],
        &[],
    );
}

#[test]
fn an_overload_forms_a_view_from_each_value_of_an_argument() {
    assert_errors(
        &[
            "show(if first { yield &a.*; } else { yield &a.*; });",
            "show(if first { yield &a.*; } else { yield &b.*; });",
            "keep(if first { yield print(); } else { yield print(); });",
            "keep(if first { yield print(); } else { yield scan(); });",
        ],
        &[],
    );
}

#[test]
fn an_overload_rejects_an_argument_whose_type_does_not_implement_the_trait() {
    assert_errors(
        &[
            "show(&c.*);",
            "change(&mut n.*);",
            "keep(box(Note { value = 1 }));",
            "keep(note());",
            "maybe(&c.*);",
            "desk.put(note());",
        ],
        &[DiagnosticKind::CheckingIncompatibleCandidate],
    );
}

#[test]
fn an_overload_with_an_exact_type_and_a_view_that_both_match_is_ambiguous() {
    assert_errors(
        &[
            "look(&a.*);",
            "store(box(Print { value = 1 }));",
            "store(print());",
            "store(if first { yield print(); } else { yield print(); });",
        ],
        &[DiagnosticKind::CheckingAmbiguousCandidate],
    );

    assert_errors(&["look(&b.*);", "store(scan());"], &[]);
}

#[test]
fn a_constraint_lets_an_overload_form_a_view() {
    let generic = |clause: &str| {
        source_errors(&format!(
            "{JOBS} func caller<T>(pos value: &T) {clause} {{ show(&value.*); }}"
        ))
        .into_iter()
        .map(|(kind, _)| kind)
        .collect::<Vec<_>>()
    };

    assert_eq!(generic("with(T: Job)"), []);
    assert_eq!(generic(""), [DiagnosticKind::CheckingIncompatibleCandidate]);
}
