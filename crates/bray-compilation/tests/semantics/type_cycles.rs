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
            let range = application
                .text_span(diagnostic.primary_span().expect("an error points at the source"))
                .range();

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

#[test]
fn a_type_member_that_names_itself_is_reported() {
    for input in [
        "Plan(Source).Input",
        "Self(Source).Input",
        "[Self(Source).Input; 2]",
        "&Self(Source).Input",
        "func(pos input: Plan(Source).Input) -> u32",
    ] {
        let declarations = format!("impl PlanSource = Plan(Source) {{ type Input = {input}; }}");

        assert_reported(DiagnosticKind::BindingCyclicTypeDefinition, &[(&declarations, &[input])]);
    }

    assert_reported(
        DiagnosticKind::BindingCyclicTypeDefinition,
        &[
            // Every use of the member names a larger type.
            (
                "struct Wrap<T> { value: T; }
                 impl WrapSource = Wrap<T>(Source) { type Input = Wrap<Wrap<T>>(Source).Input; }
                 func f(pos input: Wrap<u32>(Source).Input) {}",
                &["Wrap<Wrap<T>>(Source).Input"],
            ),
            // The second member leads back to the first only for this type.
            (
                "struct Wrap<T> { value: T; }
                 impl PlanSource = Plan(Source) { type Input = Wrap<Plan>(Source).Input; }
                 impl WrapSource = Wrap<T>(Source) with(T: Source) { type Input = T(Source).Input; }
                 func f(pos input: Plan(Source).Input) {}",
                &["Wrap<Plan>(Source).Input"],
            ),
            // The constraint decides which implementation the member names.
            (
                "struct Wrap<T> { value: T; }
                 struct Pair<T> { value: T; }
                 impl WrapSource = Wrap<T>(Source) with(T: Source) { type Input = Pair<T>(Source).Input; }
                 impl PairSource = Pair<T>(Source) with(T: Source) { type Input = Wrap<T>(Source).Input; }",
                &["Pair<T>(Source).Input", "Wrap<T>(Source).Input"],
            ),
            (
                "struct Wrap<T> { value: T; }
                 impl PlanSource = Plan(Source) { type Input = Wrap<u32>(Source).Input; }
                 impl WrapSource = Wrap<T>(Source) { type Input = [Plan(Source).Input; 2]; }",
                &["Wrap<u32>(Source).Input", "[Plan(Source).Input; 2]"],
            ),
        ],
    );

    // The methods that use the member get no error of their own.
    let counting = "struct Counting {}
        impl CountingIterator = Counting(Iterator)
        {
            type Element = Counting(Iterator).Element;

            mut func next() -> u32? { return none; }
        }";

    assert_reported(
        DiagnosticKind::BindingCyclicTypeDefinition,
        &[(counting, &["Counting(Iterator).Element"])],
    );
}

#[test]
fn a_type_member_of_an_unknown_type_gets_no_other_error() {
    // The type of the implementation has an error too, so that the member seems to be its own.
    let declarations = "struct Wrap<T> { value: T; }
        impl WrapIterator = Wrap<.>(Iterator)
        {
            type Element = Missing(Iterator).Element;

            mut func next() -> u32? { return none; }
        }";

    let kinds = reported(declarations).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>();

    assert_eq!(
        kinds,
        [
            DiagnosticKind::SyntaxUnexpectedToken,
            DiagnosticKind::BindingUnresolvedName
        ],
        "{declarations}"
    );
}

#[test]
fn a_type_member_can_name_the_same_member_of_a_smaller_type() {
    let declarations = "struct Wrap<T> { value: T; }
        impl PlanSource = Plan(Source) { type Input = Wrap<Wrap<u32>>(Source).Input; }
        impl WrapSource = Wrap<T>(Source) with(T: Source) { type Input = &T(Source).Input; }
        impl NumberSource = u32(Source) { type Input = u8; }
        func f(pos input: Plan(Source).Input) -> u8 { return input.*.*; }";

    assert_eq!(reported(declarations), [], "{declarations}");
}
