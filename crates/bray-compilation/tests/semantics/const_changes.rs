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
