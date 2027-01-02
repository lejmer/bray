use bray_diagnostics::{
    DiagnosticArgValue, DiagnosticCondition, DiagnosticConstantOperation, DiagnosticKind, DiagnosticLabelKind,
    DiagnosticNoteKind, SeverityKind,
};

use super::support::fixtures::source_errors;
use super::test_support::compilation;

const DECLARATIONS: &str = r#"
    trusted module app;

    trusted predicate witnessed();

    struct Cell { mut value: i64; }
    struct Quiet { id: i64; destruct() executes(pure, total) {} }
    struct Failing { id: i64; destruct() executes(pure) { panic("failed"); } }
    struct Loud { id: i64; destruct() { touch(self.id); } }

    static START: i64 = 3;

    func touch(pos id: i64) {}
    func unchanged(pos value: i64) -> i64 executes(pure, total) { return value; }

    func guarded(pos value: i64, pos by: i64) -> i64 when(by > 0) { executes(pure, total) } { return value / by; }
"#;

/// Returns the promised property and the source that breaks it for each broken promise, in source order.
fn broken_promises(body: &str) -> Vec<(String, String)> {
    let source = format!("{DECLARATIONS}{body}");
    let compilation = compilation(&source);
    let diagnostics = compilation.check_diagnostics();

    let text = |span: bray_source::SourceSpan| {
        compilation
            .text_span(span)
            .range()
            .slice_str(&source)
            .expect("a label lies in the source")
            .to_owned()
    };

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

        // An operation that can fail names its unproven condition, and anything else names why the proof fails.
        let reason = diagnostic
            .labels()
            .iter()
            .find(|label| {
                matches!(
                    label.kind(),
                    DiagnosticLabelKind::ExecutionProofFailure | DiagnosticLabelKind::UnprovenContractCondition
                )
            })
            .expect("a broken promise has a reason");

        broken.push((compilation.text_span(promise).start(), text(promise), text(reason.span())));
    }

    broken.sort();

    broken.into_iter().map(|(_, property, reason)| (property, reason)).collect()
}

/// Checks a body and compares the promises that it breaks, and by what, in source order.
pub(super) fn assert_broken(body: &str, expected: &[(&str, &str)]) {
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
fn a_pure_body_changes_nothing_through_a_borrow_inside_an_input() {
    assert_broken(
        r#"
            struct Holder { number: &mut u32; }

            func in_struct(pos holder: Holder) executes(pure) { holder.number.* = 4; }
            func behind(pos holder: &mut Holder) executes(pure) { holder.number.* = 5; }
            func in_nullable(pos number: (&mut u32)?) executes(pure) { if let ?found = number { found.* = 6; } }

            func bump(pos number: &mut u32, count: i32 = { number.* = 7; yield 1; }) -> i32 executes(pure)
            {
                return count;
            }

            func omits(pos number: &mut u32) -> i32 executes(pure) { return bump(number); }
            func gives(pos number: &mut u32) -> i32 executes(pure) { return bump(number, count = 1); }
            func names(pos number: &mut u32) writes(number) { _ = bump(number); }

            func changes_own() -> i32 executes(pure)
            {
                let mut number: u32 = 1;

                return bump(&mut number);
            }

            const func change(pos holder: &mut Holder) -> u32 { holder.number.* = 8; return 1; }
            const func read(pos holder: &Holder) -> u32 { return holder.number.*; }

            func calls(pos holder: Holder) -> u32 executes(pure)
            {
                let mut own: Holder = holder;

                return change(&mut own);
            }

            func lends(pos holder: Holder) -> u32 executes(pure) { return read(&holder); }
            func reads(pos holder: Holder) -> u32 executes(pure) { return holder.number.*; }
            func returns(pos holder: Holder) -> Holder executes(pure) { return holder; }
        "#,
        &[
            ("pure", "holder.number.* = 4"),
            ("pure", "holder.number.* = 5"),
            ("pure", "found.* = 6"),
            ("pure", "bump(number)"),
            ("pure", "change(&mut own)"),
        ],
    );
}

#[test]
fn a_default_value_changes_what_an_earlier_argument_leads_to() {
    let callers = [
        ("", "bump(&mut number)"),
        ("pos tool: &view Tool", "tool.bump(&mut number)"),
    ];

    for (input, call) in callers {
        for expected in [1, 5] {
            let source = format!(
                "module app;

                func bump(pos number: &mut u32, count: i32 = {{ number.* = 7; yield 1; }}) -> i32 {{ return count; }}

                trait Tool
                {{
                    func bump(pos number: &mut u32, count: i32 = {{ number.* = 7; yield 1; }}) -> i32
                        executes(pure);
                }}

                func shown({input}) -> u32
                    ensures(result == {expected})
                {{
                    let mut number: u32 = 1;

                    _ = {call};

                    return number;
                }}"
            );

            let kinds = source_errors(&source).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>();

            assert_eq!(kinds, [DiagnosticKind::CheckingPostconditionNotProven], "{call}: {expected}");
        }
    }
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
                return values[..end][start] | values[start..end][0];
            }

            func divide(pos value: i64, pos by: i64) -> i64 executes(total) { return value / by; }
            func index(pos items: &[i64], pos at: usize) -> &i64 executes(total) { return &items[at]; }
        "#,
        &[("total", "value / by"), ("total", "items[at]")],
    );
}

#[test]
fn a_constant_body_proves_that_each_result_fits_its_type() {
    assert_broken(
        r#"
            const func next(pos value: i8) -> i8 { return value + 1; }
            const func previous(pos value: u8) -> u8 { return value - 1; }
            const func double(pos value: i64) -> i64 { return value * 2; }
            const func squared(pos value: i32) -> i32 { return value ** 2; }
            const func opposite(pos value: i16) -> i16 { return -value; }

            const func magnitude(pos value: i16) -> i16
                requires(assert(value != -32768))
            {
                if value < 0 { return -value; }

                return value;
            }

            const func inside(pos value: i8) -> i8
            {
                if value < 5 || value > 10 { return 0; }

                return -(value + 1) * 11 - value ** 2 / 20;
            }

            const func scaled(pos count: i64) -> i64
                requires(assert(count >= -9223372036854775808 / 3600 && count <= 9223372036854775807 / 3600))
            {
                return count * 3600;
            }

            const func reals(pos value: r64) -> r64 { return -(value + 1.0) * 2.0 - value ** 2.0; }
        "#,
        &[
            ("const func next(pos value: i8) -> i8 { return value + 1; }", "value + 1"),
            ("const func previous(pos value: u8) -> u8 { return value - 1; }", "value - 1"),
            ("const func double(pos value: i64) -> i64 { return value * 2; }", "value * 2"),
            ("const func squared(pos value: i32) -> i32 { return value ** 2; }", "value ** 2"),
            ("const func opposite(pos value: i16) -> i16 { return -value; }", "-value"),
        ],
    );
}

#[test]
fn a_loop_over_a_range_proves_that_its_items_lie_in_the_range() {
    assert_broken(
        r#"
            func last_of(pos items: &[i64]) -> i64 executes(total)
            {
                let mut last: i64 = 0;

                for at in 0..items.length() { last = items[at]; }

                return last;
            }

            func between(pos items: &[i64; 8], pos start: usize, pos end: usize) -> i64
                requires(end <= 8)
                executes(total)
            {
                let mut last: i64 = 0;

                for at in start..end
                {
                    if at > start { last = items[at] ^ items[at - 1]; }
                }

                return last;
            }

            func below_zero(pos from: i32) -> i32 executes(total)
            {
                let mut sum: i32 = 0;

                for step in from..0 { sum = -(step + 1); }

                return sum;
            }

            func up_to_the_largest(pos start: u8) -> u8 executes(total)
            {
                let mut last: u8 = 0;

                for step in start..255 { last = step + 1; }

                return last;
            }

            func one_too_far(pos items: &[i64]) -> i64 executes(total)
            {
                let mut last: i64 = 0;

                for at in 0..items.length() { last = items[at + 1]; }

                return last;
            }
        "#,
        &[("total", "items[at + 1]")],
    );
}

#[test]
fn a_default_value_keeps_what_its_loops_prove() {
    assert_broken(
        r#"
            const func in_range(
                pos count: i32,
                complete: bool = all({ each item in 0..count { yield item < count; } }),
            ) -> bool
            {
                return complete;
            }

            func counted(
                pos count: usize,
                steps: usize = { let mut at: usize = 0; while at < count { at += 1; } yield at; },
            ) -> usize executes(total)
            {
                return steps;
            }

            func endless(
                pos count: usize,
                steps: usize = { let mut at: usize = 0; while at < count { at = 0; } yield at; },
            ) -> usize executes(total)
            {
                return steps;
            }

            func ends(pos count: i32, pos size: usize) -> usize
                requires(assert(in_range(count)))
                executes(total)
            {
                return counted(size);
            }

            func never_ends(pos size: usize) -> usize executes(total) { return endless(size); }
        "#,
        &[("total", "endless(size)")],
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
            func promised(pos value: i64) -> i64 executes(pure, total) { return guarded(unchanged(value), 2); }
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
                    for column in 0..row { sum = sum ^ column; }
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
fn a_loop_over_a_finite_cursor_ends() {
    assert_broken(
        r#"
            struct Countdown { mut left: u32; }
            struct Forever { mut seen: u32; }

            impl CountdownIterator = Countdown(Iterator)
            {
                type Element = u32;

                mut func next() -> u32? executes(total)
                {
                    if self.left == 0 { return none; }

                    self.left -= 1;

                    return self.left;
                }
            }

            impl CountdownFinite = Countdown(FiniteIterator) {}

            impl ForeverIterator = Forever(Iterator)
            {
                type Element = u32;

                mut func next() -> u32? executes(total) { return self.seen; }
            }

            func add_up(pos count: u32) -> u32 executes(total)
            {
                let mut sum: u32 = 0;

                for left in move Countdown { left = count } { sum = sum ^ left; }

                return sum;
            }

            func endless(pos count: u32) -> u32 executes(total)
            {
                let mut sum: u32 = 0;

                for seen in move Forever { seen = count } { sum = sum ^ seen; }

                return sum;
            }
        "#,
        &[("total", "for seen in move Forever { seen = count } { sum = sum ^ seen; }")],
    );
}

#[test]
fn a_loop_ends_when_a_bounded_index_grows() {
    assert_broken(
        r#"
            func find(pos rows: &[i64], pos wanted: i64) -> usize? executes(pure, total)
            {
                let mut index: usize = 0;

                while index < rows.length()
                {
                    if rows[index] == wanted { return index; }

                    index += 1;
                }

                return none;
            }

            func count_to(pos limit: i64) -> i64 executes(pure, total)
            {
                let mut step: i64 = 0;
                let mut odd: i64 = 0;

                while true
                {
                    if step >= limit { break; }

                    if odd == 0 { odd = 1; } else { odd = 0; }

                    step += 1;
                }

                return odd;
            }

            func forgets(pos limit: i64) executes(total)
            {
                let mut step: i64 = 0;

                while step < limit { if step != 3 { step += 1; } }
            }

            func moves_the_limit(pos start: i64) executes(total)
            {
                let mut step: i64 = 0;
                let mut limit = start;

                while step < limit { step += 1; limit += 1; }
            }
        "#,
        // The growing limit ends the loop when its addition fails.
        &[("total", "step < limit"), ("total", "limit += 1")],
    );
}

#[test]
fn a_loop_ends_when_a_count_shrinks() {
    assert_broken(
        r#"
            func down(pos from: u64) executes(pure, total)
            {
                let mut rest = from;

                while rest > 0 { rest -= 1; }
            }

            func below(pos from: i64) executes(pure, total)
            {
                let mut rest = from;

                while rest != 0 { rest -= 1; }
            }
        "#,
        // A negative count ends the loop when its subtraction fails.
        &[("total", "rest -= 1")],
    );
}

#[test]
fn a_loop_ends_when_a_distance_shrinks() {
    assert_broken(
        r#"
            func signed(pos from: i64) executes(pure, total)
            {
                let mut rest = from;

                while rest > 0 { rest -= 1; }
            }

            func search(pos values: &[u32], pos wanted: u32) -> usize executes(pure, total)
            {
                let mut low: usize = 0;
                let mut high = values.length();

                while low < high
                {
                    let middle = low + (high - low) / 2;

                    if values[middle] < wanted { low = middle + 1; } else { high = middle; }
                }

                return low;
            }

            func both_grow(pos count: u32) executes(pure, total)
            {
                let mut low: u32 = 0;
                let mut high = count;

                while low < high && high < 5000 { low += 2; high += 1; }
            }

            func below_zero(pos start: i64) executes(pure, total)
            {
                let low = start;
                let mut high: i64 = 0;

                while low != high { if high > -50 { high -= 1; } }
            }
        "#,
        &[("total", "low != high")],
    );
}

#[test]
fn a_loop_ends_when_a_quotient_shrinks() {
    assert_broken(
        r#"
            func digits(pos from: u64) executes(pure, total)
            {
                let mut rest = from;

                while rest > 0 { rest = rest / 10; }
            }

            func halves(pos from: u64) executes(pure, total)
            {
                let mut rest = from;

                while rest > 0 { rest = rest >> 1; }
            }

            func middle(pos values: &[u32], pos low: usize, pos high: usize) -> u32 executes(pure, total)
            {
                if low >= high || high > values.length()
                {
                    return 0;
                }

                return values[low + (high - low) / 2];
            }

            func stays(pos from: u64) executes(pure, total)
            {
                let mut rest = from;

                while rest > 0 { rest = rest / 1; }
            }
        "#,
        // Dividing by 1 keeps the count.
        &[("total", "rest > 0")],
    );
}

#[test]
fn loops_inside_loops_end_on_their_own() {
    assert_broken(
        r#"
            func grid(pos width: usize, pos height: usize) -> usize executes(pure, total)
            {
                let mut row: usize = 0;
                let mut last: usize = 0;

                while row < height
                {
                    let mut column: usize = 0;

                    while column < width { last = column; column += 1; }

                    for step in 0..width { last = step; }

                    row += 1;
                }

                return last;
            }

            func stuck(pos width: usize, pos height: usize) executes(total)
            {
                let mut row: usize = 0;

                while row < height
                {
                    let mut column: usize = 0;

                    while column < width { if column > 2 { column += 1; } }

                    row += 1;
                }
            }
        "#,
        &[("total", "column < width")],
    );
}

#[test]
fn a_loop_that_can_start_over_has_no_end() {
    assert_broken(
        r#"
            func reset(pos value: &mut u64) executes(total) { value.* = 0; }

            func calls(pos limit: u64) executes(total)
            {
                let mut step: u64 = 0;

                while step < limit { step += 1; reset(&mut step); }
            }

            func nests(pos limit: u64) executes(total)
            {
                let mut step: u64 = 0;

                while step < limit
                {
                    let mut inner: u64 = 0;

                    step += 1;

                    while inner < 3 { inner += 1; step = 0; }
                }
            }

            func skips(pos limit: u64) executes(total)
            {
                let mut step: u64 = 0;

                while step < limit
                {
                    if step == 5 { continue; }

                    step += 1;
                }
            }

            func approaches(pos limit: r64, pos jump: r64) executes(total)
            {
                let mut step: r64 = 0.0;

                while step < limit { if step < jump { step = jump; } }
            }
        "#,
        &[
            ("total", "step < limit"),
            ("total", "step < limit"),
            ("total", "step < limit"),
            ("total", "step < limit"),
        ],
    );
}

#[test]
fn a_loop_can_have_one_measure_after_another() {
    assert_broken(
        r#"
            func steps(pos rows: u64, pos width: u64) executes(pure, total)
            {
                let mut row = rows;
                let mut column: u64 = 0;

                while row > 0
                {
                    if column < width
                    {
                        column += 1;
                    }
                    else
                    {
                        column = 0;
                        row -= 1;
                    }
                }
            }

            func swaps(pos first: u64, pos second: u64) executes(total)
            {
                let mut left = first;
                let mut right = second;

                while left > 0 && left < 100
                {
                    if right > 0 { right -= 1; left += 1; } else { left -= 1; right += 1; }
                }
            }
        "#,
        &[("total", "left > 0")],
    );
}

#[test]
fn a_loop_ends_when_it_goes_deeper_into_a_value() {
    assert_broken(
        r#"
            struct Node { id: i64; next: (&Node)?; }

            func length(pos first: &Node) -> u64 executes(pure, total)
            {
                let mut node = first;

                while true
                {
                    if let ?next = node.next { node = next; } else { break; }
                }

                return 0;
            }

            func stays(pos first: &Node) executes(total)
            {
                let mut node = first;

                while node.id > 0 { node = first; }
            }
        "#,
        &[("total", "node.id > 0")],
    );
}

#[test]
fn a_guarded_promise_covers_the_loops_that_end_there() {
    assert_broken(
        r#"
            func waits(pos count: u64, pos step: u64)
                when(step > 0) { executes(total) }
            {
                let mut rest = count;

                while rest >= step { rest -= step; }
            }

            func waits_longer(pos count: u64, pos step: u64)
                when(count > 0) { executes(total) }
            {
                let mut rest = count;

                while rest >= step { rest -= step; }
            }
        "#,
        &[("total", "rest >= step")],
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
            ("total", "values[0]"),
            ("total", "values[3]"),
            ("total", "values[7]"),
            ("total", "values[1..3][2]"),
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

    assert_eq!(reasons, ["each item in 0..3 { yield item > 0; }", "digits[at]"]);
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
            async func plain(pos value: Quiet) -> i64 executes(pure, total) { return unchanged(value.id); }
            async func waits(pos value: Quiet) -> i64 executes(pure) { return await plain(value); }
            async func panics() executes(total) { panic("failed"); }
        "#,
        &[("pure", "plain(value)"), ("total", r#"panic("failed")"#)],
    );
}

/// Returns the unproven condition and the help of each error about an access to an element, with its source.
fn missing_elements(source: &str) -> Vec<(String, Option<String>)> {
    let source = format!("module app; {source}");
    let compilation = compilation(&source);

    compilation
        .check_diagnostics()
        .iter()
        .map(|diagnostic| {
            assert_eq!(
                diagnostic.kind(),
                DiagnosticKind::CheckingExecutionGuaranteeNotProven,
                "{diagnostic:?}"
            );

            assert_eq!(
                diagnostic.notes().iter().map(|note| note.kind()).collect::<Vec<_>>(),
                [DiagnosticNoteKind::CompareIndexWithLength],
                "{diagnostic:?}"
            );

            let label = diagnostic
                .labels()
                .iter()
                .find(|label| {
                    matches!(
                        label.kind(),
                        DiagnosticLabelKind::ExecutionProofFailure | DiagnosticLabelKind::UnprovenContractCondition
                    )
                })
                .expect("a missing element has a source");

            let access = compilation
                .text_span(label.span())
                .range()
                .slice_str(&source)
                .expect("a label lies in the source");

            let condition = label.args().iter().find_map(|argument| match argument.value() {
                DiagnosticArgValue::ContractObligation(obligation) => Some(format_operands(&obligation.actual)),
                _ => None,
            });

            (access.to_owned(), condition)
        })
        .collect()
}

/// Returns the index and the sequence of the condition that an index is less than a length.
fn format_operands(condition: &DiagnosticCondition) -> String {
    let DiagnosticCondition::Operation {
        operation: DiagnosticConstantOperation::Less,
        operands,
    } = condition
    else {
        panic!("an index is less than a length: {condition:?}");
    };

    let [
        DiagnosticCondition::Source(index) | DiagnosticCondition::SourceOperation(index),
        DiagnosticCondition::Application { arguments, .. },
    ] = operands.as_slice()
    else {
        panic!("a condition compares an index with a length: {operands:?}");
    };

    let [DiagnosticCondition::Source(sequence)] = arguments.as_slice() else {
        panic!("a length belongs to one sequence: {arguments:?}");
    };

    format!("{index} < {sequence}")
}

#[test]
fn an_access_that_may_have_no_element_names_its_index_and_sequence() {
    for (source, access, condition) in [
        (
            "func take(pos values: &[u32], pos at: usize) requires(values[at] > 0) {}",
            "values[at]",
            Some("at < values"),
        ),
        (
            "func take(pos values: &[u32], pos at: usize) requires(at < values.length() && values[at] <= values[at + 1]) {}",
            "values[at + 1]",
            Some("at + 1 < values"),
        ),
        (
            "func take(pos rows: &[[u32; 3]], pos row: usize, pos at: usize) requires(at < 3 && rows[row][at] > 0) {}",
            "rows[row][at]",
            Some("row < rows"),
        ),
        (
            "func take(pos rows: &[[u32; 3]], pos row: usize, pos at: usize) requires(row < rows.length() && rows[row][at] > 0) {}",
            "rows[row][at]",
            Some("at < rows[row]"),
        ),
        (
            "func take(pos values: &[u32], pos at: usize) -> u32 executes(total) { return values[at]; }",
            "values[at]",
            Some("at < values"),
        ),
        (
            "func take(pos values: &[u32], pos end: usize) -> &[u32] executes(total) { return &values[..end]; }",
            "values[..end]",
            None,
        ),
    ] {
        assert_eq!(
            missing_elements(source),
            [(access.to_owned(), condition.map(str::to_owned))],
            "{source}"
        );
    }
}
