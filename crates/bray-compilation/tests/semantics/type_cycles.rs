//! Types that own themselves through a shared owner, and types that lead back to themselves through the type member of a
//! trait.

use bray_diagnostics::{DiagnosticKind, DiagnosticLabelKind, DiagnosticNoteKind, SeverityKind};

use crate::test_support::compilation;

const SHARED: &str = "
    struct Channel<T> { state: core.memory.SharedOwner<Core<T>>; }
    struct Sender<T> { state: core.memory.SharedPointer<Core<T>>; }
    struct Core<T> { waiting: core.memory.Guarded<T?>; }
    trait Source { type Input; }
    struct Plan {}";

/// Returns the errors of `declarations` with the source text that each one points at.
fn reported(declarations: &str) -> Vec<(DiagnosticKind, String)> {
    let source = format!("module app;\nusing core.atomic;\nusing core.memory;{SHARED}\n{declarations}");
    let application = compilation(&source);

    application
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let range = diagnostic.primary_span().expect("an error points at the source").range();

            let [start, end] = [range.start(), range.end()]
                .map(|offset| usize::try_from(offset.bytes()).expect("a source offset fits"));

            (diagnostic.kind(), source[start..end].to_owned())
        })
        .collect()
}

fn assert_reported(kind: DiagnosticKind, cases: &[(&str, &[&str])]) {
    for (declarations, members) in cases {
        let expected = members.iter().map(|member| (kind, (*member).to_owned())).collect::<Vec<_>>();

        assert_eq!(reported(declarations), expected, "{declarations}");
    }
}

#[test]
fn a_type_that_owns_itself_through_a_shared_owner_is_reported_with_a_way_out() {
    let application = compilation(
        "module app; using core.memory; struct Node { next: core.memory.SharedOwner<core.memory.Guarded<Node?>>; }",
    );

    let diagnostics = application.check_diagnostics();

    bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingSelfOwningType);

    let error = diagnostics.iter().next().expect("the type has one error");

    assert_eq!(error.labels()[0].kind(), DiagnosticLabelKind::SelfOwningType);
    assert_eq!(error.notes()[0].kind(), DiagnosticNoteKind::KeepSharedOwnerOutside);
}

#[test]
fn a_shared_owner_of_its_type_is_found_through_other_types() {
    assert_reported(
        DiagnosticKind::CheckingSelfOwningType,
        &[
            ("struct Message { inbox: Channel<Message>; }", &["inbox: Channel<Message>;"]),
            (
                "struct Message { inboxes: [Channel<Message>; 2]; }",
                &["inboxes: [Channel<Message>; 2];"],
            ),
            (
                "union Message { Inbox(pos inbox: Channel<Message>); Nothing; }",
                &["pos inbox: Channel<Message>"],
            ),
            ("struct Work { task: Task<Work>; }", &["task: Task<Work>;"]),
            (
                "struct Node { count: core.memory.SharedOwner<Counted>; }
                 struct Counted { count: core.atomic.Atomic<usize>; node: Uninit<Node>; }",
                &[
                    "count: core.memory.SharedOwner<Counted>;",
                    "node: Uninit<Node>;",
                ],
            ),
        ],
    );
}

#[test]
fn a_type_can_reach_itself_through_what_it_does_not_own() {
    for declarations in [
        "struct Message { reply: Sender<Message>; }",
        "struct Message { inbox: Channel<u32>; reply: Sender<Message>; }",
        "struct Message { inbox: &Channel<Message>; }",
        "struct Message { inbox: DataPointer<Channel<Message>>; }",
        "struct Message { make: func() -> Channel<Message>; }",
        // The content of the owner never changes, so nothing can be put into it.
        "struct Node { next: core.memory.SharedOwner<Node?>; }",
    ] {
        assert_eq!(reported(declarations), [], "{declarations}");
    }
}

#[test]
fn a_type_member_that_closes_a_cycle_is_reported() {
    assert_reported(
        DiagnosticKind::CheckingSelfTakingTotalFunction,
        &[
            (
                "struct Step<T> with(T: Source) { run: func(pos step: &T(Source).Input) executes(total); }
                 impl PlanSource = Plan(Source) { type Input = Step<Plan>; }",
                &["type Input = Step<Plan>;"],
            ),
            (
                "struct Step<T> with(T: Source) { run: func(pos step: &T(Source).Input) executes(total); }
                 struct Wrap<T> { value: T; }
                 impl WrapSource = Wrap<T>(Source) { type Input = (Step<Wrap<T>>, u32); }",
                &["type Input = (Step<Wrap<T>>, u32);"],
            ),
            // The declaration shows this cycle already.
            (
                "struct Step { run: func(pos step: &Step) executes(total); }
                 impl PlanSource = Plan(Source) { type Input = &Step; }",
                &["run: func(pos step: &Step) executes(total);"],
            ),
        ],
    );

    assert_reported(
        DiagnosticKind::CheckingSelfOwningType,
        &[(
            "struct Message<T> with(T: Source) { inbox: Channel<T(Source).Input>; }
             impl PlanSource = Plan(Source) { type Input = Message<Plan>; }",
            &["type Input = Message<Plan>;"],
        )],
    );

    assert_reported(
        DiagnosticKind::CheckingRecursiveTypeRepresentation,
        &[(
            "struct Step<T> with(T: Source) { next: T(Source).Input?; }
             impl PlanSource = Plan(Source) { type Input = Step<Plan>; }",
            &["type Input = Step<Plan>;"],
        )],
    );

    for declarations in [
        "struct Step<T> with(T: Source) { next: T(Source).Input?; }
         impl PlanSource = Plan(Source) { type Input = u32; }
         struct Other { step: Step<Plan>; }",
        "struct Step<T> with(T: Source) { next: (box T(Source).Input)?; }
         impl PlanSource = Plan(Source) { type Input = Step<Plan>; }",
    ] {
        assert_eq!(reported(declarations), [], "{declarations}");
    }
}
