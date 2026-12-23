use crate::support::fixtures::assert_storage_flow_error_free;
use crate::test_support::{compilation, source_function_body_key};
use bray_compilation::Compilation;
use bray_diagnostics::{DiagnosticKind, SeverityKind};

#[test]
fn earlier_operands_survive_later_short_circuit_and_conditional_blocks() {
    for body in [
        "return (value == first) == (first || second);",
        "return compare(value == first, first && second);",
        "let values: [bool; 2] = [value == first, first || second]; return values[0];",
        "return (value == first) == (if first { yield second; } else { yield value; });",
    ] {
        let source = format!(
            "module app; func compare(pos left: bool, pos right: bool) -> bool {{ return left == right; }} func probe(pos value: bool, pos first: bool, pos second: bool) -> bool {{ {body} }}"
        );

        let compilation = compilation(&source);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{source}: {:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "probe");

        let lowered = compilation
            .lowered_unit(key)
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));

        assert!(
            lowered.value().as_ref().and_then(|unit| unit.mir()).is_some(),
            "{source}: {lowered:?}"
        );
    }
}

#[test]
fn iteration_cursor_cleanup_lowers_valid_mir() {
    for body in [
        "for value in items {}",
        "for value in items { break; }",
        "for value in items { continue; }",
        "for value in items { return; }",
        r#"for value in items { panic("iteration"); }"#,
        "let result: bool = for value in items { break value; } else { break false; };",
        "let result: bool = all(&items);",
        "let result: bool = any(&items);",
        "let result = { each value in items { yield value; } };",
    ] {
        let source = format!(
            r#"
            module app;
            using core.atomic;
            static COUNT: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);
            struct Items {{}}
            struct IterationCursor {{
                mut pending: u32;

                async finalize() {{
                    let previous = core.atomic.load<usize, 1>(&COUNT);
                    core.atomic.store<usize, 4>(&COUNT, previous + 1);
                }}
            }}
            impl &Items(Iterable) {{
                type Element = bool;
                type Cursor = IterationCursor;
                consume func iterate() -> IterationCursor {{ return IterationCursor {{ pending = 1 }}; }}
            }}
            impl IterationCursor(Iterator) {{
                type Element = bool;
                mut func next() -> bool? {{
                    if self.pending == 0 {{ return none; }}

                    self.pending -= 1;

                    return true;
                }}
            }}
            impl IterationCursor(FiniteIterator) {{}}
            async func probe() {{ let items = Items {{}}; {body} }}
            "#
        );

        let compilation = compilation(&source);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{body}: {:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "probe");

        let lowered = compilation.lowered_unit(key).expect("iteration cleanup lowers");

        assert_eq!(
            lowered.value().as_ref().and_then(|unit| unit.mir()).map(|mir| mir.validate()),
            Some(Ok(())),
            "{body}: {lowered:?}"
        );
    }
}

#[test]
fn partial_cleanup_ignores_repaired_moves_at_retained_inner_exits() {
    for repair in ["outer.inner.first = replacement;", ""] {
        let source = format!(
            "module app; struct Guard {{ destruct() {{}} }} struct Inner {{ mut first: Guard; second: Guard; }} struct Outer {{ mut inner: Inner; other: Guard; }} func take(pos value: Guard) {{}} func probe(pos mut outer: Outer, pos replacement: Guard, pos flag: bool) {{ {{ let taken: Guard = outer.inner.first; }} {repair} if flag {{ take(outer.other); }} }}",
        );

        let compilation = compilation(&source);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{source}: {:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "probe");

        let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        assert!(
            lowered.value().as_ref().and_then(|unit| unit.mir()).is_some(),
            "{source}: {lowered:?}"
        );
    }
}

#[test]
fn reassigning_an_owner_from_values_derived_through_its_borrows_is_accepted() {
    // Each derived owner borrows its inputs only during the call. Moving the second derived
    // owner back into `current` must not make `current` and `total` depend on each other.
    for call in ["derive", "trusted derive"] {
        let source = format!(
            r#"trusted module app;
struct Guard
{{
    value: bool;
    destruct() {{}}
}}
trusted func derive(pos value: &Guard) -> Guard
{{
    return Guard {{ value = value.value }};
}}
trusted func advance()
{{
    let mut current: Guard = Guard {{ value = true }};
    let total: Guard = {call}(&current);
    let next: Guard = {call}(&total);
    current = next;
}}
"#
        );

        assert_storage_flow_error_free(&compilation(&source), "advance");
    }
}

#[test]
fn staged_call_inputs_with_a_panicking_later_input_are_accepted() {
    // `choose` returns one of its owned inputs, so its result retains both. Staging the inputs
    // must not make them depend on each other through that result.
    let compilation = compilation(
        r#"
        module app;
        struct Guard { destruct() {} }
        func make() -> Guard { return Guard {}; }
        func choose(pos first: Guard, pos second: Guard, pos pick: bool) -> Guard {
            if pick { return first; }
            return second;
        }
        func flag(pos fail: bool) -> bool {
            if fail { panic("failed"); }
            return true;
        }
        func caller(pos fail: bool) {
            let kept = choose(make(), make(), flag(fail));
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn conditional_whole_moves_lower_guarded_cleanup_and_preserve_return_values() {
    let compilation = compilation(
        r#"module app;
struct Guard
{
    value: bool;
    destruct() {}
}
func take(pos guard: Guard) {}
func conditional(pos flag: bool, pos guard: Guard) -> i32
{
    if flag { take(guard); }
    return 7;
}
func reinitialized(pos flag: bool, pos mut guard: Guard) -> i32
{
    if flag
    {
        take(guard);
        guard = Guard { value = true };
    }
    return 9;
}
"#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    for name in ["conditional", "reinitialized"] {
        let key = source_function_body_key(&compilation, name);

        let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        assert!(lowered.value().is_some(), "{name}: {lowered:?}");

        let mir = crate::test_support::lowered_mir(&lowered);

        if name == "conditional" {
            assert!(mir.blocks().iter().any(|block| {
                block.kind() == bray_ir::MirBlockKind::LifecycleResolution
                    && matches!(
                        block.terminator().kind(),
                        bray_ir::MirTerminatorKind::Branch { condition: bray_ir::MirOperand::Copy(_), .. }
                    )
            }));
        }
    }
}

#[test]
fn projected_moves_lower_guarded_remainder_cleanup() {
    let compilation = compilation(
        r#"module app;
struct Guard { value: i32; destruct() {} }
struct Pair { mut left: Guard; right: Guard; }
func take(pos guard: Guard) {}
func projected(pos flag: bool, pos pair: Pair) -> i32
{
    if flag { take(pair.left); }
    return 7;
}
func tupled(pos flag: bool, pos pair: (Guard, Guard)) -> i32
{
    if flag { take(pair.0); }
    return 9;
}
"#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    for name in ["projected", "tupled"] {
        let key = source_function_body_key(&compilation, name);

        let analysis = compilation
            .storage_cleanup(key.clone())
            .expect("fixture callable must have its storage cleanup");

        let partitions = analysis
            .value()
            .requirements()
            .iter()
            .filter_map(bray_bound_tree::AsyncStorageRequirement::parts)
            .collect::<Vec<_>>();

        assert_eq!(partitions.len(), 1, "{name}: {analysis:?}");
        assert_eq!(partitions[0].len(), 2, "{name}: {analysis:?}");

        let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        assert!(lowered.value().is_some(), "{name}: {lowered:?}");

        let mir = crate::test_support::lowered_mir(&lowered);

        assert!(mir.operations().iter().any(|operation| matches!(operation.kind(),
            bray_ir::MirOperationKind::Cleanup { place, .. } if !place.projections().is_empty()
        )));
    }
}

#[test]
fn differing_complete_moves_exclude_cleanup_even_at_a_mixed_exit() {
    let source = r#"module app;
struct Guard { value: i32; destruct() {} }
struct Pair { whole: bool; mut left: Guard; mut right: Guard; }
struct Remaining { destruct() {} }
func take_pair(pos pair: Pair) {}
func take_guard(pos guard: Guard) {}
func finish(pos pair: Pair%remaining%) -> i32
{
    let choice: i32 = if pair.whole
    {
        take_pair(pair);
        yield 11;
    }
    else
    {
        take_guard(pair.left);
        take_guard(pair.right);
        yield 22;
    };

    return choice;
}
"#;

    for (remaining, has_remaining) in [("", false), (", pos remaining: Remaining", true)] {
        let compilation = compilation(&source.replace("%remaining%", remaining));

        assert_moved_storage_cleanup(&compilation, has_remaining);
    }
}

/// Asserts that `finish` is accepted and that only the `remaining` parameter is cleaned up on
/// a path that returns.
fn assert_moved_storage_cleanup(compilation: &Compilation, has_remaining: bool) {
    let diagnostics = compilation.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let key = source_function_body_key(compilation, "finish");

    let lowered = compilation.lowered_unit(key).expect("the checked return lowers");

    let mir = crate::test_support::lowered_mir(&lowered);

    let mut disposed_parameters = std::collections::BTreeSet::new();

    for (id, block) in mir.blocks_with_ids() {
        let parameters = block
            .operations()
            .iter()
            .filter_map(|operation| {
                let bray_ir::MirOperationKind::Cleanup {
                    phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                    place,
                    ..
                } = mir.operation(*operation).expect("cleanup block retains its operation").kind()
                else {
                    return None;
                };

                let bray_ir::MirStorageKind::Parameter(ordinal) =
                    *mir.storage(place.storage()).expect("cleanup retains its owner").kind()
                else {
                    return None;
                };

                Some(ordinal)
            })
            .collect::<Vec<_>>();

        if !parameters.is_empty()
            && bray_ir::reachable_blocks(mir, [id], &Default::default()).into_iter().any(|id| {
                matches!(
                    mir.block(id).expect("MIR successor exists").terminator().kind(),
                    bray_ir::MirTerminatorKind::Return { .. }
                )
            })
        {
            disposed_parameters.extend(parameters);
        }
    }

    assert_eq!(
        disposed_parameters.into_iter().collect::<Vec<_>>(),
        if has_remaining {
            vec![1]
        } else {
            vec![]
        }
    );
}

#[test]
fn synchronous_scopes_reject_ending_unresolved_tasks() {
    for body in [
        "func discard(pos task: Task<unit>) {}",
        "struct Holder { task: Task<unit>; } func discard(pos holder: Holder) {}",
        "async func holds(pos task: Task<unit>) {} func discard(pos task: Task<unit>) { let pending = holds(task); }",
    ] {
        let source = format!("module app; {body} func main() {{}}");
        let application = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
        );
    }

    for body in [
        "async func discard(pos task: Task<unit>) {} async func main() { await discard(body().start()); }",
        "func keep(pos task: Task<unit>) -> Task<unit> { return task; } async func main() { let task = keep(body().start()); _ = await task.join(); }",
    ] {
        let source = format!("module app; async func body() {{}} {body}");
        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");
    }
}

#[test]
fn differing_complete_moves_exclude_cleanup_after_a_statement_join() {
    let source = r#"module app;
struct Guard { value: i32; destruct() {} }
struct Pair { whole: bool; mut left: Guard; mut right: Guard; }
struct Remaining { destruct() {} }
func take_pair(pos pair: Pair) {}
func take_guard(pos guard: Guard) {}
func finish(pos pair: Pair%remaining%) -> i32
{
    if pair.whole
    {
        take_pair(pair);
    }
    else
    {
        take_guard(pair.left);
        take_guard(pair.right);
    }

    return 0;
}
"#;

    for (remaining, has_remaining) in [("", false), (", pos remaining: Remaining", true)] {
        let compilation = compilation(&source.replace("%remaining%", remaining));

        assert_moved_storage_cleanup(&compilation, has_remaining);
    }
}

/// Returns each error of a program whose `Owner` has a destructor and a field `child`, with the source text that the
/// error points at. `body` declares the functions that move the child out.
fn partial_move_errors(body: &str) -> Vec<(DiagnosticKind, String)> {
    let source = format!(
        r#"
        module app;

        struct Child
        {{
            value: i32;

            destruct()
                executes(pure, total)
            {{
            }}
        }}

        struct Owner
        {{
            mut child: Child;

            destruct() {{}}
        }}

        struct Plain
        {{
            mut child: Child;
        }}

        func keep(pos child: Child)
            executes(pure, total)
        {{
        }}

        func check(pos fail: bool)
        {{
            if fail
            {{
                panic("failed");
            }}
        }}

        {body}
        "#
    );

    let application = compilation(&source);
    let diagnostics = application.check_diagnostics();

    diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let range = application
                .text_span(diagnostic.primary_span().expect("the error names a place"))
                .range();

            (
                diagnostic.kind(),
                source[range.start().bytes() as usize..range.end().bytes() as usize].to_owned(),
            )
        })
        .collect()
}

#[test]
fn a_part_moved_out_of_a_value_with_a_destructor_and_never_put_back_is_rejected() {
    let errors = partial_move_errors(
        r#"
        func leaves(pos owner: Owner)
        {
            keep(owner.child);
        }
        "#,
    );

    assert_eq!(
        errors,
        [(DiagnosticKind::CheckingIncompleteLifecycleStorage, "owner.child".to_owned())]
    );
}

#[test]
fn a_part_moved_out_of_a_value_with_a_destructor_and_put_back_on_every_path_is_accepted() {
    let errors = partial_move_errors(
        r#"
        func restores(pos owner: Owner)
        {
            let mut local = owner;

            keep(local.child);
            local.child = Child { value = 1 };
        }

        func restores_on_each_branch(pos owner: Owner, pos flag: bool)
        {
            let mut local = owner;

            keep(local.child);

            if flag
            {
                local.child = Child { value = 1 };
            }
            else
            {
                local.child = Child { value = 2 };
            }
        }
        "#,
    );

    assert_eq!(errors, []);
}

#[test]
fn a_part_moved_out_of_a_value_with_a_destructor_and_put_back_on_one_branch_is_rejected() {
    let errors = partial_move_errors(
        r#"
        func restores_once(pos owner: Owner, pos flag: bool)
        {
            let mut local = owner;

            keep(local.child);

            if flag
            {
                local.child = Child { value = 1 };
            }
        }
        "#,
    );

    assert_eq!(
        errors,
        [(DiagnosticKind::CheckingIncompleteLifecycleStorage, "local.child".to_owned())]
    );
}

#[test]
fn a_call_that_may_panic_before_a_moved_part_is_put_back_is_rejected() {
    let errors = partial_move_errors(
        r#"
        func checks(pos owner: Owner, pos fail: bool)
        {
            let mut local = owner;

            keep(local.child);
            check(fail);
            local.child = Child { value = 1 };
        }
        "#,
    );

    assert_eq!(
        errors,
        [(DiagnosticKind::CheckingIncompleteLifecycleStorage, "local.child".to_owned())]
    );
}

#[test]
fn a_value_without_lifecycle_behavior_may_end_without_a_moved_part() {
    let errors = partial_move_errors(
        r#"
        func leaves(pos plain: Plain)
        {
            keep(plain.child);
            check(true);
        }
        "#,
    );

    assert_eq!(errors, []);
}
