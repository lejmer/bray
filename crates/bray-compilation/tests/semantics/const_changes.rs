use bray_testing::assert_goal_state_diagnostic_outcome;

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
            self.value = self.value % 100 + amount % 100;
            self.steps[0] = self.steps[0] % 100 + 1;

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

    struct Slot<T> { mut item: T; }

    const func put<T>(pos slot: &mut Slot<T>, pos value: T) with(T: Copyable) { slot.item = value; }

    union Pick { Left(pos place: &mut usize); Right(pos value: usize); }

    struct Countdown { mut left: usize; }

    impl CountdownIterator = Countdown(Iterator)
    {
        type Element = usize;

        const mut func next() -> usize?
        {
            if self.left == 0 { return none; }

            self.left -= 1;

            return self.left + 1;
        }
    }

    impl CountdownFinite = Countdown(FiniteIterator) {}

    const func raise(pos values: &mut [usize]) { for value in mut values.* { value.* = value.* % 100 + 3; } }

    const func later(pos first: &mut usize, pos second: &mut usize) -> &mut usize { return second; }

    const func exchange<T>(pos left: &mut T, pos right: &mut T) with(T: Copyable)
    {
        let held: T = left.*;

        left.* = right.*;
        right.* = held;
    }

    const func bumped(pos value: &mut usize) -> usize { value.* = value.* % 100 + 1; return value.*; }

    const func given(pos value: usize = { let mut kept: usize = 4; let held = &mut kept; held.* += 1; yield kept; }) -> usize
    {
        return value;
    }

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
        "change(&mut counter); return counter.value % 10 + counter.steps[1] % 6;",
        "counter.add(2); counter.add(1); return counter.value % 10 + counter.steps[0] % 10;",
        "return counter.add(2) % 10 + counter.add(0) % 10;",
        "swap(&mut counter.value, &mut counter.steps[0]); return counter.steps[0] % 10 + 5 + counter.value % 10;",
        "if counter.value == 1 { place(&mut counter.value, 6); } return counter.value;",
        "for step in 0..5 { counter.add(1); } return counter.value;",
        "let add = const lambda(pos target: &mut usize) { target.* = target.* % 100 + 5; }; add(&mut counter.value); return counter.value;",
        "let add: const func(pos target: &mut usize) = const lambda(pos target: &mut usize) writes(target) { target.* = target.* % 100 + 5; }; add(&mut counter.value); return counter.value;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_body_changes_storage_through_a_borrow_that_it_holds() {
    for body in [
        "let held = &mut counter; held.value = 6; return counter.value;",
        "let held = &mut counter; held.value = 6; return held.value;",
        "let held = &mut counter; change(held); return held.value % 10 + 1;",
        "let held = &mut counter.steps; held[1] = 6; return counter.steps[1];",
        "let held = &mut counter.value; place(held, 6); return counter.value;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_body_advances_a_cursor_that_it_owns() {
    for (source, product) in [
        ("(&values).iterate()", "left.* % 10 * (right.* % 10)"),
        ("values.iterate()", "left % 10 * (right % 10)"),
        ("(counter.value..4).iterate()", "left % 10 * (right % 10)"),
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
        "let value = value_of(&mut counter); return value.* % 10 + 5;",
        "counter.value = 6; let holder: Holder = { item = &mut counter.value }; return holder.item.*;",
        "counter.value = 6; let holder: Holder = { item = &mut counter.value }; return item_of(&holder);",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_body_changes_storage_through_a_borrow_that_a_call_returned() {
    for body in [
        "let value = value_of(&mut counter); value.* = 6; return counter.value;",
        "let value = value_of(&mut counter); place(value, 6); return counter.value;",
        "place(value_of(&mut counter), 6); return counter.value;",
        "let mut holder: Holder = { item = &mut counter.value }; holder.item.* = 6; return item_of(&holder);",
        "let mut holder: Holder = { item = &mut counter.value }; place(holder.item, 6); return item_of(&holder);",
        "for step in mut counter.steps { step.* = 3; } return counter.steps[0] % 10 + counter.steps[1] % 10;",
        "let chosen = later(&mut counter.steps[0], &mut counter.steps[1]); chosen.* = 6; return counter.steps[1];",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_body_changes_the_part_that_a_borrow_names() {
    for body in [
        "let part = &mut counter.steps[0..2]; part[1] = 6; return counter.steps[1];",
        "let part = &mut counter.steps[0..2]; let tail = &mut part[1..2]; tail[0] = 6; return counter.steps[1];",
        "let steps: &mut [usize] = &mut counter.steps[0..2]; steps[0] = steps.length() % 10 + 4; return counter.steps[0];",
        "let mut rows: [[usize; 2]; 2] = [[0, 0], [0, 0]]; for row in mut rows { for cell in mut row.* { cell.* = cell.* % 10 + 3; } } return rows[0][1] % 10 + rows[1][0] % 10;",
        "for step in mut counter.steps { step.* = 6; break; } return counter.steps[0] % 10 + counter.steps[1] % 10;",
        "let found: (&mut usize)? = &mut counter.value; if let ?value = found { value.* = 6; } return counter.value;",
        "let mut index: usize = 0; while index < 2 { let held = &mut counter.steps[index]; held.* = 3; index += 1; } return counter.steps[0] % 10 + counter.steps[1] % 10;",
        "for index in 0..2 { let mut fresh: usize = 0; let held = &mut fresh; held.* += 2; counter.value = counter.value % 10 + fresh % 10; } return counter.value % 10 + 1;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_borrow_can_move_to_another_variable() {
    for body in [
        "let mut inner: Holder = { item = &mut counter.value }; let outer = &mut inner; outer.item.* = 6; return counter.value;",
        "let mut other: usize = 0; { let mut holder: Holder = { item = &mut counter.value }; holder.item = &mut other; holder.item.* = 5; } return counter.value % 10 + other % 10;",
        "let held = &mut counter; held.value = 6; let seen = &held.value; return seen.*;",
        "let mut other: usize = 6; exchange<usize>(&mut counter.value, &mut other); return counter.value;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_value_keeps_a_borrow_in_one_of_its_parts() {
    for body in [
        "let mut slot: Slot<&mut usize> = { item = &mut counter.value }; slot.item.* = 6; return counter.value;",
        "let mut slot: Slot<usize> = { item = 1 }; put<usize>(&mut slot, 6); return slot.item;",
        "let pair: (&mut usize, usize) = (&mut counter.value, 5); pair.0.* = pair.0.* % 10 + pair.1 % 10; return counter.value;",
        "let held: [&mut usize; 1] = [&mut counter.value]; held[0].* = 6; return counter.value;",
        "let picked = Pick.Left(&mut counter.value); match picked { case .Left(held) { held.* = 6; } case .Right(_) { } } return counter.value;",
        "let held = if counter.value == 1 { yield &mut counter.steps[0]; } else { yield &mut counter.steps[1]; }; held.* = 6; return counter.steps[0];",
        "let mut held = &mut counter.steps[0]; held.* = 1; held = &mut counter.steps[1]; held.* = 5; return counter.steps[0] % 10 + counter.steps[1] % 10;",
        "let copy = counter.steps; let held = &mut counter.steps[0]; held.* = 9; return copy[0] % 10 + 6;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_argument_gives_each_of_its_parts_its_own_type() {
    for (function, argument) in [
        (
            "sum(pos parts: [usize; 3]) -> usize { let mut kept = parts[1]; let held = &mut kept; held.* = held.* % 10 + 4; return kept; }",
            "[1, 2, 3]",
        ),
        (
            "sum(pos parts: (usize, usize)) -> usize { let mut kept = parts.1; let held = &mut kept; held.* = held.* % 10 + 4; return kept; }",
            "(1, 2)",
        ),
        (
            "sum(pos parts: Slot<usize>) -> usize { let mut kept = parts.item; let held = &mut kept; held.* = held.* % 10 + 4; return kept; }",
            "{ item = 2 }",
        ),
        (
            "sum(pos parts: usize?) -> usize { if let ?part = parts { let mut kept = part; let held = &mut kept; held.* = held.* % 10 + 4; return kept; } return 0; }",
            "2",
        ),
    ] {
        let source = format!(
            "{COUNTER}
            const func {function}
            func build() -> [u8; sum({argument})] {{ let bytes: [u8; 6] = [0; 6]; return bytes; }}"
        );

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
    }
}

#[test]
fn a_constant_loop_changes_the_cursor_that_it_iterates() {
    for body in [
        "let mut total: usize = 0; for item in move Countdown { left = 3 } { total = total % 10 + item % 10; } return total;",
        "let mut source: Countdown = { left = 6 }; let held = &mut source; if let ?first = held.next() { return first; } return 0;",
        "raise(&mut counter.steps[0..2]); return counter.steps[0] % 10 + counter.steps[1] % 10;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_borrow_can_name_storage_without_a_variable() {
    for body in [
        "return bumped(&mut 5);",
        "return counter.value % 10 + given() % 10;",
        "let grow = const lambda() -> usize { let mut kept: usize = 5; let held = &mut kept; held.* += 1; return kept; }; return grow();",
        "let grow = const lambda(pos target: &mut usize) { let mut kept: usize = 4; place(&mut kept, 5); target.* = target.* % 10 + kept % 10; }; grow(&mut counter.value); return counter.value;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_loop_keeps_the_changes_of_the_exit_that_it_takes() {
    for body in [
        "for index in counter.value..9 { if index == 4 { break; } counter.value = counter.value % 10 + index; } return counter.value ^ 1;",
        "for index in counter.value..5 { if index == 2 { continue; } counter.value = counter.value % 10 + index; } if counter.value == 9 { return 6; } return 0;",
        "while counter.value < 9 { counter.value += 1; if counter.value == 6 { break; } } return counter.value;",
        "while counter.value < 3 { counter.value += 1; } else { counter.value += 3; } return counter.value;",
        "let mut left: usize = 5; loop { if left == 0 { break; } left -= 1; counter.value = counter.value % 10 + 1; } return counter.value;",
        "return for index in counter.value..9 { if index == 6 { break index; } } else { break 0; };",
        "return for index in counter.value..5 { if index == 6 { break index; } } else { break 6; };",
        "for row in 0..2 { for column in 0..9 { if column == 3 { break; } counter.value = counter.value % 10 + 1; } } return counter.value ^ 1;",
        "for row in 0..9 { for column in 0..2 { counter.value = counter.value % 10 + 1; if counter.value == 6 { return 6; } } } return 0;",
        "counter.value = 3; if let ?completed = take_all(&mut counter.value) { return 0; } return counter.value % 10 + 6;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_loop_keeps_the_variables_that_only_a_nested_loop_reads() {
    for body in [
        "let limit: usize = 2; for row in 0..3 { let mut left: usize = 0; while left < limit { left += 1; } counter.value = counter.value % 10 + left % 10; } return counter.value ^ 1;",
        "let limit: usize = 2; let mut total: usize = 0; for row in 0..3 { for column in 0..2 { let mut left: usize = 0; while left < limit { left += 1; } total = total % 100 + left % 10; } } return total / 2;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_array_generator_fills_an_array() {
    for body in [
        "let filled: [usize; 3] = [each index in 0..3 { counter.value = counter.value % 10 + 1; yield counter.value; }]; return filled[0] % 10 + counter.value % 10;",
        "let source: [usize; 3] = [1, 2, 3]; let filled: [usize; 3] = [each item in source { yield item.* % 10 * 2; }]; return filled[2];",
        "let filled: [[usize; 2]; 2] = [each row in 0..2 { yield [each column in 0..2 { yield 3; }]; }]; return filled[0][1] % 10 + filled[1][0] % 10;",
        "let filled: [usize; 0] = [each index in 0..0 { yield 1; }]; return filled.length() % 10 + 6;",
        "let values = count_up<4>(); return values[1] % 10 + values[3] % 10;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_constant_body_evaluates_what_was_proven_not_to_panic() {
    for body in [
        "assert(counter.value == 1); return 6;",
        "let caught = catch counter.value % 10 + 5; match caught { case .Ok(value) { return value; } case .Error(report) { return 0; } }",
        "let caught = catch { counter.value = 6; yield unit; }; return counter.value;",
    ] {
        assert_returns_six(body);
    }
}

#[test]
fn a_callable_can_be_passed_and_chosen() {
    for body in [
        "return apply(const lambda(pos value: usize) -> usize { return value % 100 + 1; }, 5);",
        "let chosen: const func(pos value: usize) -> usize =
             if counter.value == 2 { yield const lambda(pos value: usize) -> usize { return value; }; }
             else { yield const lambda(pos value: usize) -> usize { return value % 100 + 1; }; };

         return chosen(5);",
    ] {
        assert_returns_six(body);
    }
}
