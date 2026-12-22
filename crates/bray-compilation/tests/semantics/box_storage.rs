use crate::test_support::{compilation, source_function_body_key};
use bray_diagnostics::DiagnosticKind;
use bray_ir::{MirOperationKind, MirTerminatorKind};
use bray_testing::assert_goal_state_diagnostic_outcome;

#[test]
fn box_construction_transfers_its_noncopyable_input_storage() {
    let fixture = repository_text!("xtask/fixtures/native-execution/guarded-part-cleanup.bray");

    let (declarations, _) = fixture.split_once("func main").expect("fixture has a main body");

    for (reuse, valid) in [("", true), ("take(pair.left);", false)] {
        let source = format!(
            "{declarations}{}",
            r#"
            func box_input()
            {
                let mut first: Counter = Counter { value = 0 };
                let mut second: Counter = Counter { value = 0 };
                let pair = Pair {
                    left = Guard { counter = &mut first },
                    right = Guard { counter = &mut second },
                };
                let owned: box[InlineStorage<Pair>] Pair = box[InlineStorage<Pair>](pair, options = 9);
                boxed(owned);
                REUSE
            }
        "#
            .replace("REUSE", reuse)
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

            let lowered = crate::test_support::source_function_lowering(&compilation, "box_input");

            assert!(!lowered.diagnostics().has_errors(), "{:?}", lowered.diagnostics());
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingUseOfMovedStorage);
        }
    }
}

#[test]
fn partially_moved_box_projects_through_policy_and_releases_on_reachable_exits() {
    let source = repository_text!("xtask/fixtures/native-execution/guarded-part-cleanup.bray");

    let (declarations, _) = source.split_once("func main").expect("fixture `split_once` call must succeed");

    let compilation = compilation(declarations);
    let key = source_function_body_key(&compilation, "boxed");

    let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

    let mir = crate::test_support::lowered_mir(&lowered);

    let reaches_release = |entry| {
        let mut pending = vec![entry];
        let mut visited = std::collections::BTreeSet::new();

        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }

            let block = mir.block(id).expect("reachable cleanup block must exist");

            if block.operations().iter().any(|id| {
                matches!(
                    mir.operation(*id).expect("cleanup operation must exist").kind(),
                    MirOperationKind::ReleaseOwnedStorage { .. }
                )
            }) {
                return true;
            }

            block.terminator().kind().for_each_successor(|target| pending.push(target));
        }

        false
    };

    let mut normal = false;
    let mut body_panic = false;
    let mut body_cancellation = false;

    for block in mir.blocks() {
        match block.terminator().kind() {
            MirTerminatorKind::BeginCleanup(edge) => {
                normal |= reaches_release(edge.edge().target());
            }
            MirTerminatorKind::CheckCallOutcome { panicked, cancelled, .. } => {
                body_panic |= reaches_release(panicked.target());
                body_cancellation |= reaches_release(cancelled.target());
            }
            _ => {}
        }
    }

    // `take` doesn't promise `total`, so its call can also end by cancellation.
    assert!(
        normal && body_panic && body_cancellation,
        "release reachability: normal={normal}, body_panic={body_panic}, body_cancellation={body_cancellation}; {mir:?}"
    );

    assert!(mir.operations().iter().any(|operation| matches!(operation.kind(),
            bray_ir::MirOperationKind::Cleanup { place, .. } if place.projections().first().is_some_and(|projection| projection.kind() == &bray_ir::MirProjectionKind::Dereference)
        )), "surviving fields must use the policy's borrowed target: {mir:?}");
}

#[test]
fn box_patterns_select_borrows_independently_of_partial_cleanup() {
    let source = repository_text!("xtask/fixtures/native-execution/guarded-part-cleanup.bray");

    let (declarations, _) = source.split_once("func main").expect("fixture `split_once` call must succeed");

    let compilation = compilation(declarations);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    for (name, kind) in [
        ("observe_box", bray_symbols::BorrowKind::Shared),
        ("observe_borrowed_box", bray_symbols::BorrowKind::Shared),
        ("move_box_target", bray_symbols::BorrowKind::Mutable),
    ] {
        let key = source_function_body_key(&compilation, name);

        let storage = compilation
            .storage_plan(key.clone())
            .expect("fixture callable must have a storage plan");

        let calls = storage.value().owned_borrows().collect::<Vec<_>>();

        assert_eq!(calls.len(), 2, "{name}: {storage:?}");

        let (_, _, selected) = calls
            .iter()
            .find(|(_, candidate, _)| *candidate == kind)
            .expect("fixture lookup must find its expected value");

        let lowered = compilation
            .lowered_unit(key.clone())
            .expect("fixture callable must lower successfully");

        let mir = crate::test_support::lowered_mir(&lowered);

        assert!(
            mir.operations().iter().any(|operation| matches!(operation.kind(),
                MirOperationKind::Call(call) if matches!(call.target(),
                    bray_ir::MirCallTarget::Direct(reference) if reference.instance() == selected.callable())
            )),
            "{name} must use the selected {kind:?} policy borrow: {mir:?}"
        );

        if matches!(name, "observe_box" | "observe_borrowed_box") {
            assert!(
                !mir.operations().iter().any(|operation| matches!(operation.kind(),
                    MirOperationKind::Store { destination, .. } if !destination.projections().is_empty()
                )),
                "observed aliases must not write back to source storage: {mir:?}"
            );

            let analysis = compilation
                .storage_cleanup(key)
                .expect("fixture callable must have its storage cleanup");

            assert!(
                analysis
                    .value()
                    .requirements()
                    .iter()
                    .all(|requirement| requirement.parts().is_none()),
                "observation must not require partial cleanup metadata: {analysis:?}"
            );
        }
    }
}

#[test]
fn guarded_part_fixture_preserves_payload_and_nullable_cleanup() {
    let compilation = compilation(repository_text!("xtask/fixtures/native-execution/guarded-part-cleanup.bray"));

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    for name in [
        "fields",
        "tupled",
        "payload",
        "nullable",
        "destructed",
        "indexed",
        "indexed_return",
        "nested_indexed",
        "indexed_repaired",
        "guarded",
        "guarded_alternative",
        "boxed",
        "boxed_panic",
        "observe_box",
        "observe_borrowed_box",
        "move_box_target",
        "main",
    ] {
        let key = source_function_body_key(&compilation, name);

        let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        assert!(lowered.value().is_some(), "{name}: {lowered:?}");

        if matches!(name, "payload" | "nullable") {
            let mir = crate::test_support::lowered_mir(&lowered);

            assert!(
                mir.operations().iter().any(|operation| matches!(operation.kind(),
                    bray_ir::MirOperationKind::Cleanup { place, .. } if !place.projections().is_empty()
                )),
                "{name}: {mir:?}"
            );
        }
    }
}

#[test]
fn borrowed_box_patterns_do_not_grant_target_ownership() {
    let source = repository_text!("xtask/fixtures/native-execution/guarded-part-cleanup.bray");

    let (declarations, _) = source.split_once("func main").expect("fixture `split_once` call must succeed");

    let source = format!(
        r#"{declarations}
        func invalid_borrow_move(pos pair: &box[InlineStorage<Pair>] Pair)
        {{
            let box(value) = pair;

            consume_pair(value);
        }}
        "#
    );

    let compilation = compilation(&source);
    let diagnostics = compilation.check_diagnostics();

    assert!(
        diagnostics
            .by_kind(DiagnosticKind::CheckingMissingStorageOwnership)
            .next()
            .is_some(),
        "{diagnostics:?}"
    );

    let key = source_function_body_key(&compilation, "invalid_borrow_move");

    assert!(
        compilation
            .lowered_unit(key)
            .expect("fixture callable must lower successfully")
            .value()
            .is_none()
    );
}

#[test]
fn releasing_a_box_whose_target_holds_a_loan_is_accepted() {
    let fixture = repository_text!("xtask/fixtures/native-execution/guarded-part-cleanup.bray");

    let (declarations, _) = fixture.split_once("func main").expect("fixture has a main body");

    // The guard destructor writes through the loan held in the box target, so the referent
    // observed after the release is not known from its initializer.
    let source = format!(
        r#"{declarations}
        func released_guard(pos guard: box[InlineStorage<Guard>] Guard) {{}}

        func scope_release() -> i32
        {{
            let mut first: Counter = Counter {{ value = 0 }};

            {{
                let owned = box[InlineStorage<Guard>](Guard {{ counter = &mut first }});
            }}

            if first.value != 1 {{ return 1; }}

            return 0;
        }}

        func call_release() -> i32
        {{
            let mut first: Counter = Counter {{ value = 0 }};

            released_guard(box[InlineStorage<Guard>](Guard {{ counter = &mut first }}));

            if first.value != 1 {{ return 1; }}

            return 0;
        }}
        "#
    );

    let compilation = compilation(&source);
    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

const HOLDER: &str = r#"
    module app;

    trait Counter { func total() -> u32; }

    struct Single { value: u32; }

    impl SingleCounter = Single(Counter) { func total() -> u32 { return self.value; } }

    struct Holder { mut small: box u8; mut counter: box view Counter; mut other: (box view Counter)?; }
"#;

#[test]
fn a_box_takes_the_type_that_its_context_expects() {
    for body in [
        "holder.small = box(4);",
        "holder.*.small = box(4);",
        "holder.counter = box(Single { value = 1 });",
        "holder.*.counter = box(Single { value = 1 });",
        "holder.other = box(Single { value = 1 });",
        "let small: (box u8)? = box(3);",
        "let views: [box view Counter; 1] = [box(Single { value = 1 })];",
    ] {
        let source = format!("{HOLDER} func change(pos holder: &mut Holder) {{ {body} }}");
        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{body}: {diagnostics:#?}");
    }
}

#[test]
fn a_wrong_box_has_one_error() {
    for (body, expected) in [
        ("holder.small = box(\"x\");", DiagnosticKind::CheckingIncompatibleExpressionType),
        ("holder.other = box(3);", DiagnosticKind::CheckingMissingViewImplementation),
        (
            "let empty: box view Counter = box();",
            DiagnosticKind::CheckingIncompatibleCandidate,
        ),
        ("let unknown: box Missing = box(3);", DiagnosticKind::BindingUnresolvedName),
        ("let unknown: box view Missing = box(3);", DiagnosticKind::BindingUnresolvedName),
        (
            "let policy: box[Missing] view Counter = box(3);",
            DiagnosticKind::BindingUnresolvedName,
        ),
    ] {
        let source = format!("{HOLDER} func change(pos holder: &mut Holder) {{ {body} }}");
        let compilation = compilation(&source);

        let errors = compilation
            .check_diagnostics()
            .errors()
            .map(|error| error.kind())
            .collect::<Vec<_>>();

        assert_eq!(errors, [expected], "{body}");
    }
}

#[test]
fn a_box_of_an_unresolved_type_adds_no_error() {
    for declaration in [
        "func wrap(pos value: &Missing) { let boxed = box(value); }",
        "func wrap(pos value: &Missing) -> box view Counter { return box(value); }",
        "func wrap() -> box Missing { return box(3); }",
    ] {
        let compilation = compilation(&format!("{HOLDER} {declaration}"));

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::BindingUnresolvedName,
        );

        assert_eq!(compilation.check_diagnostics().errors().count(), 1, "{declaration}");
    }
}

const BOXED_COUNTERS: &str = r"
    module app;

    struct Counter
    {
        mut value: i32;
        mut other: i32;

        mut func add() -> i32
        {
            self.value += 1;

            return self.value;
        }

        consume func finish() -> i32
        {
            return self.value;
        }
    }

    struct Holder
    {
        mut counter: box Counter;
        mut spare: box Counter;

        mut func renew() -> i32
        {
            self.counter = make();

            return 1;
        }

        func current() -> i32
        {
            return self.counter.value;
        }
    }

    struct Row
    {
        mut cells: [i32; 2];
    }

    func make() -> box Counter
    {
        return box({ value = 1, other = 2 });
    }
";

#[test]
fn a_consuming_method_moves_the_target_out_of_its_box() {
    for (body, expected) in [
        ("return counter.finish();", None),
        ("return make().finish();", None),
        ("return box(counter).finish();", None),
        (
            "let first = counter.finish(); return first + counter.finish();",
            Some(DiagnosticKind::CheckingUseOfMovedStorage),
        ),
        (
            "let first = counter.finish(); return first + counter.value;",
            Some(DiagnosticKind::CheckingUseOfMovedStorage),
        ),
    ] {
        let compilation = compilation(&format!(
            "{BOXED_COUNTERS} func finish(pos counter: box Counter) -> i32 {{ {body} }}"
        ));

        assert_goal_state_diagnostic_outcome(compilation.check_diagnostics(), expected, body);
    }
}

#[test]
fn a_place_in_a_box_keeps_the_box_until_it_was_used() {
    for (body, valid) in [
        // The right side can read the box and change what is in it.
        ("counter.value = counter.other + counter.add();", true),
        ("counter.value += { counter.other = 3; counter.* = make().*; yield 1; };", true),
        ("holder.counter.value = holder.current();", true),
        ("holder.counter.value = { holder.spare = make(); yield 1; };", true),
        ("holder.counter = make(); holder.counter.value = 1;", true),
        ("row.cells[{ row.cells[1] = 2; yield 0; }] = 3;", true),
        (
            "holders[index].counter.value = { holders[index].spare = make(); yield 1; };",
            true,
        ),
        // It can't replace the box that the place lies in.
        ("counter.value = { counter = make(); yield 1; };", false),
        ("counter.value += { counter = make(); yield 1; };", false),
        ("counter.value = { if choose { counter = make(); } yield 1; };", false),
        ("row.cells[{ row = box({ cells = [3, 4] }); yield 0; }] = 3;", false),
        ("let cell = row.cells[{ row = box({ cells = [3, 4] }); yield 0; }];", false),
        ("holder.counter.value = holder.renew();", false),
        (
            "holders[index].counter.value = { holders[index].counter = make(); yield 1; };",
            false,
        ),
        ("let lent = &mut counter; counter.value = { lent.* = make(); yield 1; };", false),
        // A reference on the way must stay for the same reason.
        (
            "let mut chosen = holder; chosen.counter.value = { chosen = other; yield 1; };",
            false,
        ),
    ] {
        let compilation = compilation(&format!(
            "{BOXED_COUNTERS}
            func change(
                mut pos counter: box Counter,
                mut pos row: box Row,
                pos holder: &mut Holder,
                pos other: &mut Holder,
                pos holders: &mut [Holder; 3],
                pos index: usize,
                pos choose: bool,
            )
                requires(index < 3)
            {{
                {body}
            }}"
        ));

        assert_goal_state_diagnostic_outcome(
            compilation.check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingConflictingBorrow),
            body,
        );
    }
}
