use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind};

use crate::test_support::compilation;

const JOBS: &str = r#"
    module app;

    trait Job
    {
        const func pages() -> usize executes(pure, total);
        consume func run() -> usize;
        consume mut func rewrite(pos extra: usize = 1) -> usize;
        consume async func run_later() -> usize;
        consume func proven() -> usize requires(self.pages() > 0);
    }

    struct Print { mut pages: usize; }

    impl PrintJob = Print(Job)
    {
        const func pages() -> usize executes(pure, total) { return self.pages; }
        consume func run() -> usize { return self.pages; }
        consume mut func rewrite(pos extra: usize = 0) -> usize { self.pages += extra; return self.pages; }
        consume async func run_later() -> usize { return self.pages; }
        consume func proven() -> usize { return self.pages; }
    }

    trait Stamp with(Self: Copyable)
    {
        func number() -> usize;
        consume func press(pos times: usize = self.number()) -> usize;
    }

    @copy struct Seal { number: usize; }

    impl SealStamp = Seal(Stamp)
    {
        func number() -> usize { return self.number; }
        consume func press(pos times: usize = 0) -> usize { return self.number * times; }
    }

    func boxed() -> box view Job { return box(Print { pages = 3 }); }
"#;

fn error_kinds(body: &str) -> Vec<DiagnosticKind> {
    compilation(&format!("{JOBS}{body}"))
        .check_diagnostics()
        .errors()
        .map(|error| error.kind())
        .collect()
}

#[test]
fn an_owned_view_can_be_consumed_by_a_method() {
    for body in [
        "func caller() -> usize { let job: box view Job = box(Print { pages = 3 }); return job.run(); }",
        "func caller() -> usize { let job: box[Heap] view Job = box[Heap](Print { pages = 3 }); return job.run(); }",
        "func caller() -> usize { return boxed().run(); }",
        "func caller() -> usize { let job = boxed(); return job.*.run(); }",
        "func caller() -> usize { let mut job = boxed(); return job.rewrite(); }",
        "func caller() -> usize { let mut job = boxed(); return job.rewrite(2); }",
        "func caller() -> usize { let stamp: box view Stamp = box(Seal { number = 3 }); return stamp.press(); }",
        "func caller(pos print: box Print) -> usize { let job: box view Job = print; return job.run(); }",
        "func caller(pos job: box view Job) -> Future<usize> { return job.run_later(); }",
        "func caller(pos job: box box view Job) -> usize { return job.run(); }",
        "func caller(pos job: box view Job) -> usize { if job.pages() > 0 { return job.proven(); } return 0; }",
        "func caller(pos jobs: [box view Job; 2]) -> usize { let [first, second] = jobs; return first.run() + second.run(); }",
    ] {
        assert_eq!(error_kinds(body), [], "{body}");
    }
}

#[test]
fn a_consumed_view_can_not_be_used_again() {
    for body in [
        "func caller() -> usize { let job = boxed(); let first = job.run(); return job.pages(); }",
        "func caller() -> usize { let job = boxed(); let first = job.run(); return job.run(); }",
        "func caller() -> usize { let job = boxed(); let first = job.*.run(); return job.pages(); }",
        "func caller(pos runs: bool) -> usize { let job = boxed(); if runs { _ = job.run(); } return job.pages(); }",
    ] {
        assert_eq!(error_kinds(body), [DiagnosticKind::CheckingUseOfMovedStorage], "{body}");
    }
}

#[test]
fn a_consuming_method_checks_its_contract_through_an_owned_view() {
    assert_eq!(
        error_kinds("func caller(pos job: box view Job) -> usize { return job.proven(); }"),
        [DiagnosticKind::CheckingRequirementNotProven]
    );
}

#[test]
fn a_consuming_method_of_a_borrowed_view_needs_a_box_that_owns_the_value() {
    for body in [
        "func caller(pos job: &view Job) -> usize { return job.run(); }",
        "func caller(pos job: &mut view Job) -> usize { return job.run(); }",
        "func caller(pos job: &mut view Job) -> usize { return job.rewrite(1); }",
        "func caller(pos job: &view Job) -> Future<usize> { return job.run_later(); }",
        "func caller(pos job: &view Job) -> usize { return job.*.run(); }",
        "func caller(pos job: &box view Job) -> usize { return job.run(); }",
        "func caller() -> usize { let job = boxed(); return (&job.*).run(); }",
    ] {
        let compilation = compilation(&format!("{JOBS}{body}"));
        let diagnostics = compilation.check_diagnostics();

        let errors = diagnostics.errors().collect::<Vec<_>>();

        assert_eq!(errors.len(), 1, "{body}: {errors:?}");

        bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingIncompatibleCandidate);

        assert!(
            errors[0]
                .notes()
                .iter()
                .any(|note| note.kind() == DiagnosticNoteKind::ConsumeOwnedView),
            "{body}: {errors:?}"
        );

        let rendered = bray_messages::DiagnosticRenderer::english().render(errors[0]);

        assert!(
            rendered
                .message()
                .contains("the receiver is borrowed but this candidate needs to own the value"),
            "{body}: {}",
            rendered.message()
        );
    }
}

#[test]
fn a_consuming_method_does_not_take_a_box_that_is_only_borrowed() {
    assert_eq!(
        error_kinds("func caller(pos job: &mut box view Job) -> usize { return job.*.run(); }"),
        [DiagnosticKind::CheckingMissingStorageOwnership]
    );
}

#[test]
fn a_borrowed_view_still_forms_for_a_trait_with_a_consuming_method() {
    assert_eq!(
        error_kinds(
            "func shown(pos job: &view Job) -> usize { return job.pages(); }
             func caller() -> usize { let print = Print { pages = 3 }; return shown(&print); }
             func boxed_caller() -> usize { let job = boxed(); return shown(&job.*); }"
        ),
        []
    );
}
