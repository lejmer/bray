use bray_diagnostics::DiagnosticKind;
use bray_testing::{assert_goal_state_diagnostic_kind, assert_goal_state_diagnostic_outcome};

use crate::test_support::compilation;

const COUNTER: &str = "
    module app;

    struct Holder { mut item: &mut usize; }

    const func item_of(pos holder: &Holder) -> usize { return holder.item.*; }

    struct Counter { mut value: usize; mut steps: [usize; 2]; }

    impl Counter
    {
        const mut func add(pos amount: usize) -> usize
        {
            self.value += amount;
            self.steps[0] += 1;

            return self.value;
        }
    }

    const func place(pos target: &mut usize, pos value: usize) { target.* = value; }

    const func change(pos counter: &mut Counter)
    {
        place(&mut counter.value, 5);
        place(&mut counter.steps[1], 7);
    }

    const func value_of(pos counter: &mut Counter) -> &mut usize { return &mut counter.value; }

    const func swap(pos left: &mut usize, pos right: &mut usize)
    {
        let held: usize = left.*;

        left.* = right.*;
        right.* = held;
    }

    const func take(pos left: &mut usize) -> bool?
    {
        if left.* == 0 { return none; }

        left.* -= 1;

        return true;
    }

    const func take_all(pos left: &mut usize) -> usize? { while take(left)? { } return 1; }

    const func count_up<const N: usize>() -> [usize; N] { return [each index in 0..N { yield index + 1; }]; }

    const func apply(pos action: const func(pos value: usize) -> usize, pos value: usize) -> usize
    {
        return action(value);
    }
";

/// Returns a program that needs a constant function with this body to return 6 for a counter that starts at 1.
fn needs_six(body: &str) -> String {
    format!(
        "{COUNTER}
        const func six() -> usize
        {{
            let mut counter: Counter = {{ value = 1, steps = [0, 0] }};

            {body}
        }}

        func build() -> [u8; six()]
        {{
            let bytes: [u8; 6] = [0; 6];

            return bytes;
        }}"
    )
}

fn assert_returns_six(body: &str) {
    let source = needs_six(body);

    assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
}

#[test]
fn a_constant_call_changes_what_its_caller_owns() {
    for body in [
        "place(&mut counter.value, 6); return counter.value;",
        "change(&mut counter); return counter.value + counter.steps[1] - 6;",
        "counter.add(2); counter.add(1); return counter.value + counter.steps[0];",
        "return counter.add(2) + counter.add(0);",
        "swap(&mut counter.value, &mut counter.steps[0]); return counter.steps[0] + 5 + counter.value;",
        "if counter.value == 1 { place(&mut counter.value, 6); } return counter.value;",
        "for step in 0..5 { counter.add(1); } return counter.value;",
        "let add = const lambda(pos target: &mut usize) { target.* += 5; }; add(&mut counter.value); return counter.value;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_body_changes_storage_through_a_borrow_that_it_holds() {
    for body in [
        "let held = &mut counter; held.value = 6; return counter.value;",
        "let held = &mut counter; held.value = 6; return held.value;",
        "let held = &mut counter; change(held); return held.value + 1;",
        "let held = &mut counter.steps; held[1] = 6; return counter.steps[1];",
        "let held = &mut counter.value; place(held, 6); return counter.value;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_body_advances_a_cursor_that_it_owns() {
    for (source, product) in [
        ("(&values).iterate()", "left.* * right.*"),
        ("values.iterate()", "left * right"),
        ("(counter.value..4).iterate()", "left * right"),
    ] {
        assert_returns_six(&format!(
            "let values: [usize; 3] = [1, 2, 3];
             let mut cursor = {source};
             let first = cursor.next();
             let second = cursor.next();

             if let ?left = first {{ if let ?right = second {{ return {product} + 4; }} }}

             return 0;"
        ));
    }
}

#[test]
fn a_constant_body_reads_through_a_borrow_that_a_call_returned() {
    for body in [
        "let value = value_of(&mut counter); return value.* + 5;",
        "counter.value = 6; let holder: Holder = { item = &mut counter.value }; return holder.item.*;",
        "counter.value = 6; let holder: Holder = { item = &mut counter.value }; return item_of(&holder);",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_body_cannot_change_storage_through_a_borrow_that_a_call_returned() {
    for body in [
        "let value = value_of(&mut counter); value.* = 6; return counter.value;",
        "let value = value_of(&mut counter); place(value, 6); return counter.value;",
        "place(value_of(&mut counter), 6); return counter.value;",
        "let mut holder: Holder = { item = &mut counter.value }; holder.item.* = 6; return item_of(&holder);",
        "let mut holder: Holder = { item = &mut counter.value }; place(holder.item, 6); return item_of(&holder);",
        "for step in mut counter.steps { step.* = 3; } return counter.steps[0] + counter.steps[1];",
    ] {
        assert_goal_state_diagnostic_kind(
            compilation(&needs_six(body)).check_diagnostics(),
            DiagnosticKind::CheckingInvalidConstantExpression,
        );
    }
}

#[test]
fn a_constant_loop_keeps_the_changes_of_the_exit_that_it_takes() {
    for body in [
        "for index in counter.value..9 { if index == 4 { break; } counter.value += index; } return counter.value - 1;",
        "for index in counter.value..5 { if index == 2 { continue; } counter.value += index; } return counter.value - 3;",
        "while counter.value < 9 { counter.value += 1; if counter.value == 6 { break; } } return counter.value;",
        "while counter.value < 3 { counter.value += 1; } else { counter.value += 3; } return counter.value;",
        "let mut left: usize = 5; loop { if left == 0 { break; } left -= 1; counter.value += 1; } return counter.value;",
        "return for index in counter.value..9 { if index == 6 { break index; } } else { break 0; };",
        "return for index in counter.value..5 { if index == 6 { break index; } } else { break 6; };",
        "for row in 0..2 { for column in 0..9 { if column == 3 { break; } counter.value += 1; } } return counter.value - 1;",
        "for row in 0..9 { for column in 0..2 { counter.value += 1; if counter.value == 6 { return 6; } } } return 0;",
        "counter.value = 3; if let ?completed = take_all(&mut counter.value) { return 0; } return counter.value + 6;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_array_generator_fills_an_array() {
    for body in [
        "let filled: [usize; 3] = [each index in 0..3 { counter.value += 1; yield counter.value; }]; return filled[0] + counter.value;",
        "let source: [usize; 3] = [1, 2, 3]; let filled: [usize; 3] = [each item in source { yield item.* * 2; }]; return filled[2];",
        "let filled: [[usize; 2]; 2] = [each row in 0..2 { yield [each column in 0..2 { yield 3; }]; }]; return filled[0][1] + filled[1][0];",
        "let filled: [usize; 0] = [each index in 0..0 { yield 1; }]; return filled.length() + 6;",
        "let values = count_up<4>(); return values[1] + values[3];",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_body_evaluates_what_was_proven_not_to_panic() {
    for body in [
        "assert(counter.value == 1); return 6;",
        "let caught = catch counter.value + 5; match caught { case .Ok(value) { return value; } case .Error(report) { return 0; } }",
        "let caught = catch { counter.value = 6; yield unit; }; return counter.value;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_callable_has_no_constant_value() {
    for body in [
        "return apply(const lambda(pos value: usize) -> usize { return value + 1; }, 5);",
        "let chosen: const func(pos value: usize) -> usize =
             if counter.value == 2 { yield const lambda(pos value: usize) -> usize { return value; }; }
             else { yield const lambda(pos value: usize) -> usize { return value + 1; }; };

         return chosen(5);",
    ] {
        assert_goal_state_diagnostic_kind(
            compilation(&needs_six(body)).check_diagnostics(),
            DiagnosticKind::CheckingInvalidConstantExpression,
        );
    }
}
