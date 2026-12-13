use bray_diagnostics::{DiagnosticKind, DiagnosticLabelKind, SeverityKind};

use super::test_support::compilation;

const DECLARATIONS: &str = r#"
    module app;

    struct Cell { mut value: i64; }
    struct Quiet { id: i64; destruct() executes(pure, total) {} }
    struct Failing { id: i64; destruct() executes(pure) { panic("failed"); } }
    struct Loud { id: i64; destruct() { touch(self.id); } }

    static START: i64 = 3;

    func touch(pos id: i64) {}
    func same(pos value: i64) -> i64 executes(pure, total) { return value; }

    func guarded(pos value: i64, pos by: i64) -> i64 when(by > 0) { executes(pure, total) } { return value / by; }
"#;

/// Returns the promised property and the source that breaks it for each broken promise, in source order.
fn broken_promises(body: &str) -> Vec<(String, String)> {
    let source = format!("{DECLARATIONS}{body}");
    let compilation = compilation(&source);
    let diagnostics = compilation.check_diagnostics();

    let text =
        |span: bray_source::SourceSpan| span.range().slice_str(&source).expect("a label lies in the source").to_owned();

    let mut broken = Vec::new();

    for diagnostic in diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
    {
        assert_eq!(
            diagnostic.kind(),
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            "{body}: {diagnostic:?}"
        );

        let promise = diagnostic.primary_span().expect("the promise has a source");

        let reason = diagnostic
            .labels()
            .iter()
            .find(|label| label.kind() == DiagnosticLabelKind::ExecutionProofFailure)
            .expect("a broken promise has a reason");

        broken.push((promise.range().start(), text(promise), text(reason.span())));
    }

    broken.sort();

    broken.into_iter().map(|(_, property, reason)| (property, reason)).collect()
}

/// Checks a body and compares the promises that it breaks, and by what, in source order.
fn assert_broken(body: &str, expected: &[(&str, &str)]) {
    let broken = broken_promises(body);

    let broken = broken
        .iter()
        .map(|(property, reason)| (property.as_str(), reason.as_str()))
        .collect::<Vec<_>>();

    assert_eq!(broken, expected, "{body}");
}

#[test]
fn a_body_may_change_its_own_values() {
    assert_broken(
        r#"
            func changed(pos start: i64) -> i64 executes(pure, total)
            {
                let mut cell = Cell { value = start };
                let spot = &mut cell;

                spot.value = 3;

                return cell.value + START;
            }
        "#,
        &[],
    );
}

#[test]
fn a_pure_body_changes_nothing_that_others_can_see() {
    assert_broken(
        r#"
            func changes(pos cell: &mut Cell) executes(pure) { cell.value = 4; }
            func calls(pos id: i64) executes(pure) { touch(id); }
            func calls_value(pos run: func(), pos id: i64) executes(pure) { run(); }
        "#,
        &[
            ("pure", "cell.value = 4"),
            ("pure", "touch(id)"),
            ("pure", "run()"),
        ],
    );
}

#[test]
fn an_operation_that_can_fail_needs_a_proof_in_a_total_body() {
    assert_broken(
        r#"
            func halve(pos value: i64, pos by: i64) -> i64 requires(by > 0) executes(total) { return value / by; }
            func pick(pos items: &[i64], pos at: usize) -> i64 requires(at < items.length()) executes(total)
            {
                return items[at];
            }

            func of_a_part(pos values: &[u8; 2], pos start: usize, pos end: usize) -> u8
                requires(start < end, end <= 2)
                executes(total)
            {
                return values[..end][start] + values[start..end][0];
            }

            func divide(pos value: i64, pos by: i64) -> i64 executes(total) { return value / by; }
            func index(pos items: &[i64], pos at: usize) -> &i64 executes(total) { return &items[at]; }
        "#,
        &[("total", "value / by"), ("total", "&items[at]")],
    );
}

#[test]
fn a_panic_that_cannot_happen_keeps_total() {
    assert_broken(
        r#"
            func proven(pos value: i64) requires(value > 3) executes(total) { assert(value > 2); }
            func unproven(pos value: i64) executes(total) { assert(value > 2); }
        "#,
        &[("total", "assert(value > 2)")],
    );
}

#[test]
fn a_call_keeps_what_its_callee_promises_for_the_given_arguments() {
    assert_broken(
        r#"
            func promised(pos value: i64) -> i64 executes(pure, total) { return guarded(same(value), 2); }
            func forwarded(pos value: i64, pos by: i64) -> i64 when(by > 0) { executes(pure, total) }
            {
                return guarded(value, by);
            }

            func unknown(pos value: i64, pos by: i64) -> i64 executes(pure, total) { return guarded(value, by); }
            func silent(pos id: i64) executes(total) { touch(id); }
        "#,
        &[
            ("pure", "guarded(value, by)"),
            ("total", "guarded(value, by)"),
            ("total", "touch(id)"),
        ],
    );
}

#[test]
fn a_loop_over_a_range_ends() {
    assert_broken(
        r#"
            func add_up(pos count: usize) -> usize executes(pure, total)
            {
                let mut sum: usize = 0;

                for row in 0..count
                {
                    for column in 0..row { sum = sum + column; }
                }

                return sum;
            }

            func waits(pos ready: bool) executes(total) { while ready {} }

            func starts_over(pos count: usize, pos ready: bool) executes(total)
            {
                while ready
                {
                    for step in 0..count { if step > 2 { break; } }
                }
            }
        "#,
        &[("total", "ready"), ("total", "ready")],
    );
}

#[test]
fn the_end_of_a_value_counts() {
    assert_broken(
        r#"
            func quiet(pos value: Quiet) executes(pure, total) {}
            func fails(pos value: Failing) executes(pure, total) {}
            func loud(pos value: Loud) executes(pure) {}
        "#,
        &[("total", "{}"), ("pure", "{}")],
    );
}

#[test]
fn a_literal_index_has_to_be_in_range() {
    assert_broken(
        r#"
            func is_set(pos values: &[u8]) -> u8 requires(values.length() > 0) executes(total) { return values[0]; }
            func of_array(pos values: &[u8; 2]) -> u8 executes(total) { return values[1]; }
            func of_range(pos values: &[u8; 4]) -> u8 executes(total) { return values[1..3][1]; }
            func ends(pos values: &[u8; 3]) -> u8 executes(total) { let [_, .., last] = values; return last; }

            func maybe_empty(pos values: &[u8]) -> u8 executes(total) { return values[0]; }
            func changed(pos values: &mut [u8]) executes(total) { values[3] = 1; }
            func of_any_array<const N: usize>(pos values: &[u8; N]) -> u8 executes(total) { return values[7]; }
            func past_range(pos values: &[u8; 4]) -> u8 executes(total) { return values[1..3][2]; }
        "#,
        &[
            ("total", "return values[0]"),
            ("total", "values[3] = 1"),
            ("total", "return values[7]"),
            ("total", "return values[1..3][2]"),
        ],
    );
}

#[test]
fn a_destructor_keeps_what_it_promises_for_the_value_that_ends() {
    assert_broken(
        r#"
            struct Gate
            {
                mut ready: bool;
                destruct() when(self.ready) { executes(total) } { if !self.ready { panic("unfinished"); } }
            }

            func open(pos value: Gate) requires(value.ready) executes(total) {}
            func opened(pos mut value: Gate) executes(total) { value.ready = true; }
            func unknown(pos value: Gate) executes(total) {}
            func closed(pos mut value: Gate) requires(value.ready) executes(total) { value.ready = false; }
        "#,
        &[("total", "{}"), ("total", "{ value.ready = false; }")],
    );
}

#[test]
fn an_empty_value_has_nothing_to_end() {
    assert_broken(
        r#"
            union Choice { Pair(pos left: Loud, pos right: Loud); One(pos id: u32); Empty; }

            func empty(pos value: Choice) when(value matches Choice.Empty) { executes(total) } {}
            func one(pos value: Choice) when(value matches Choice.One(_)) { executes(total) } {}
            func absent(pos value: Loud?) when(value matches none) { executes(total) } {}

            func pair(pos value: Choice) when(value matches Choice.Pair(..)) { executes(total) } { _ = 1; }
            func present(pos value: Loud?) when(value matches ?_) { executes(total) } { _ = 2; }
            func any_choice(pos value: Choice) executes(total) { _ = 3; }
        "#,
        &[
            ("total", "{ _ = 1; }"),
            ("total", "{ _ = 2; }"),
            ("total", "{ _ = 3; }"),
        ],
    );
}

#[test]
fn a_constant_needs_a_const_body_that_keeps_its_promise() {
    let broken = broken_promises(
        r#"
            const func stored() -> bool
            {
                let values = { each item in 0..3 { yield item > 0; } };
                for value in values { _ = value; }
                return true;
            }

            const func called(pos at: usize) -> u8
            {
                return (const lambda(pos at: usize) -> u8 { let digits: [u8; 2] = [1, 2]; return digits[at]; })(at);
            }

            const STORED: bool = stored();
            const CALLED: u8 = called(1);
        "#,
    );

    let reasons = broken.iter().map(|(_, reason)| reason.as_str()).collect::<Vec<_>>();

    assert_eq!(reasons, ["each item in 0..3 { yield item > 0; }", "return digits[at]"]);
}

#[test]
fn a_moved_value_ends_elsewhere() {
    assert_broken(
        r#"
            struct Holder { value: Loud; }

            func relay(pos value: Loud) -> Loud executes(pure, total) { return value; }
            func hold(pos value: Loud) -> Holder executes(pure, total) { return { value = value }; }
            func each_quiet() -> [Quiet; 2] executes(pure, total)
            {
                return [each item in 0..2 { yield Quiet { id = 4 }; }];
            }
        "#,
        &[],
    );
}

#[test]
fn an_async_body_keeps_promises_while_it_waits_for_nothing() {
    assert_broken(
        r#"
            async func plain(pos value: Quiet) -> i64 executes(pure, total) { return same(value.id); }
            async func waits(pos value: Quiet) -> i64 executes(pure) { return await plain(value); }
            async func panics() executes(total) { panic("failed"); }
        "#,
        &[("pure", "plain(value)"), ("total", r#"panic("failed")"#)],
    );
}
