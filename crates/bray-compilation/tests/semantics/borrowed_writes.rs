use bray_diagnostics::DiagnosticKind;

use crate::support::fixtures::source_errors;

const DECLARATIONS: &str = r#"
    module app;

    struct Pair { mut first: u32; mut second: u32; }
    struct Holder { mut value: &mut u32; }

    func change(pos value: &mut u32) {}
    func change_pair(pos pair: &mut Pair) {}
    func change_held(pos holder: &mut Holder) {}
    func look(pos value: &u32) {}
    func clear(pos value: &mut u32) ensures(value.* == 0) { value.* = 0; }
    func clear_first(pos pair: &mut Pair) ensures(pair.first == 0) { pair.first = 0; }
"#;

/// Checks declarations and compares the postconditions that their bodies don't establish, in source order.
fn assert_unproven(body: &str, expected: &[&str]) {
    let expected = expected
        .iter()
        .map(|condition| (DiagnosticKind::CheckingPostconditionNotProven, (*condition).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&format!("{DECLARATIONS}{body}")), expected, "{body}");
}

#[test]
fn a_mutable_input_that_moved_still_leads_to_the_value_of_the_caller() {
    assert_unproven(
        r#"
            func variable(pos pair: &mut Pair) ensures(pair.first == 0) { let other = pair; let last = other; last.first = 0; }
            func field(pos value: &mut u32) ensures(value.* == 0) { let holder = Holder { value = value }; holder.value.* = 0; }
            func tuple(pos pair: &mut Pair) ensures(pair.first == 0) { let held = (pair, 1); held.0.first = 0; }
            func nullable(pos value: &mut u32) ensures(value.* == 0) { let held: (&mut u32)? = value; if let ?own = held { own.* = 0; } else {} }
            func call(pos pair: &mut Pair) ensures(pair.first == 0) { let other = pair; clear_first(other); }
            func reborrow(pos pair: &mut Pair) ensures(pair.first == 0) { let other = pair; let first = &mut other.first; first.* = 0; }

            func keeps(pos pair: &mut Pair) requires(pair.second == 3) ensures(pair.second == 3) { let other = pair; other.first = 0; }
            func keeps_other(pos left: &mut Pair, pos right: &mut Pair) requires(right.first == 3) ensures(right.first == 3) { let other = left; other.first = 0; }
            func keeps_replaced(pos left: &mut Pair, pos right: &mut Pair) ensures(left.first == 0) { let mut other = left; other.first = 0; other = right; other.first = 1; }
        "#,
        &[],
    );

    assert_unproven(
        r#"
            func other_input(pos left: &mut Pair, pos right: &mut Pair) ensures(left.first == 0) { let other = right; other.first = 0; }
            func replaced(pos left: &mut u32, pos right: &mut u32) ensures(left.* == 1) { let mut holder = Holder { value = left }; holder.value = right; holder.value.* = 1; }
            func changed(pos pair: &mut Pair) ensures(pair.first == 0) { pair.first = 0; let other = pair; change_pair(other); }
            func changed_held(pos value: &mut u32) ensures(value.* == 2) { value.* = 2; let mut holder = Holder { value = value }; change_held(&mut holder); }
            func read(pos pair: &mut Pair) -> u32 requires(pair.first == 3) ensures(result == 3) { let other = pair; change_pair(other); return other.first; }
        "#,
        &[
            "left.first == 0",
            "left.* == 1",
            "pair.first == 0",
            "value.* == 2",
            "result == 3",
        ],
    );
}

#[test]
fn a_call_that_gets_a_shared_borrow_of_a_part_changes_nothing() {
    assert_unproven(
        r#"
            func input(pos pair: &mut Pair) requires(pair.first == 3) ensures(pair.first == 3) { let other = pair; look(&other.first); look(&other.second); }
            func local() -> u32 ensures(result == 3) { let mut pair = Pair { first = 3, second = 4 }; let other = &mut pair; look(&other.first); look(&other.second); return other.first; }
        "#,
        &[],
    );
}

#[test]
fn a_write_through_a_borrow_of_a_field_changes_that_field_of_the_input() {
    assert_unproven(
        r#"
            func variable(pos pair: &mut Pair) ensures(pair.first == 0, old.pair.second == pair.second) { let first = &mut pair.first; first.* = 0; }
            func field(pos pair: &mut Pair) ensures(pair.first == 0) { let holder = Holder { value = &mut pair.first }; holder.value.* = 0; }
            func call(pos pair: &mut Pair) ensures(pair.first == 0) { let first = &mut pair.first; clear(first); }
        "#,
        &[],
    );

    assert_unproven(
        r#"
            func other_field(pos pair: &mut Pair) ensures(pair.first == 0) { let second = &mut pair.second; second.* = 0; }
            func written_later(pos pair: &mut Pair) ensures(pair.first == 1) { let first = &mut pair.first; first.* = 1; pair.first = 2; }
            func changed(pos pair: &mut Pair) ensures(pair.first == 2) { let first = &mut pair.first; first.* = 2; change(first); }
            func one_of_two(pos pair: &mut Pair, pos which: bool) ensures(pair.first == 3)
            {
                let chosen = if which { yield &mut pair.first; } else { yield &mut pair.second; };
                chosen.* = 3;
            }
        "#,
        &[
            "pair.first == 0",
            "pair.first == 1",
            "pair.first == 2",
            "pair.first == 3",
        ],
    );
}

/// The borrow leads to the element that the index chose, also when the index changes later.
#[test]
fn a_write_through_a_borrow_of_an_element_changes_the_element_that_the_index_chose() {
    assert_unproven(
        r#"
            func input(pos values: &mut [u32], pos at: usize) requires(at < values.length()) ensures(values[at] == 0) { let value = &mut values[at]; value.* = 0; }
            func local(pos at: usize) -> u32 requires(at < 4) ensures(result == 5) { let mut values: [u32; 4] = [0; 4]; let value = &mut values[at]; value.* = 5; return values[at]; }
            func both(pos values: &mut [u32]) requires(values.length() == 2) ensures(values[0] == 1, values[1] == 2)
            {
                let mut at: usize = 0;
                let first = &mut values[at];

                first.* = 1;
                at += 1;

                let holder = Holder { value = &mut values[at] };

                holder.value.* = 2;
                at = 0;
            }
            func in_loop(pos values: &mut [u32]) requires(values.length() == 5) ensures(values[0] == 7)
            {
                values[0] = 7;

                let mut index: usize = 1;

                while index < 5 { let value = &mut values[index]; value.* = 0; index += 1; }
            }
        "#,
        &[],
    );

    assert_unproven(
        r#"
            func assigned(pos values: &mut [u32]) requires(values.length() == 3) ensures(values[2] == 1) { let mut at: usize = 1; let value = &mut values[at]; at = 2; value.* = 1; }
            func held(pos values: &mut [u32]) requires(values.length() == 3) ensures(values[2] == 2) { let mut at: usize = 1; let holder = Holder { value = &mut values[at] }; at = 2; holder.value.* = 2; }
            func borrowed(pos values: &mut [u32]) requires(values.length() == 3) ensures(values[2] == 3)
            {
                let mut at: usize = 1;
                let value = &mut values[at];
                let index = &mut at;

                index.* = 2;
                value.* = 3;
            }
            func on_one_path(pos values: &mut [u32], pos flag: bool) requires(values.length() == 3) ensures(values[2] == 4)
            {
                let mut at: usize = 1;
                let value = &mut values[at];

                if flag { at = 2; }
                value.* = 4;
            }
            func changed(pos at: usize) -> u32 requires(at < 4) ensures(result == 0) { let mut values: [u32; 4] = [0; 4]; let value = &mut values[at]; change(value); return value.*; }
        "#,
        &[
            "values[2] == 1",
            "values[2] == 2",
            "values[2] == 3",
            "values[2] == 4",
            "result == 0",
        ],
    );
}

#[test]
fn a_write_through_a_slice_changes_the_element_of_the_whole_sequence() {
    assert_unproven(
        r#"
            func tail(pos values: &mut [u32], pos at: usize) requires(at + 1 < values.length()) ensures(values[at + 1] == 0) { let rest = &mut values[1..]; rest[at] = 0; }
            func tail_of_tail(pos values: &mut [u32]) requires(values.length() > 5, values[0] == 9) ensures(values[3] == 0, values[0] == 9)
            {
                let rest = &mut values[1..];
                let last = &mut rest[1..];

                last[1] = 0;
            }
            func halves(pos values: &mut [u32]) requires(values.length() == 6) ensures(values[2] == 1, values[4] == 2)
            {
                let head = &mut values[..3];

                head[2] = 1;

                let last = &mut values[3..];
                let value = &mut last[1];

                value.* = 2;
            }
        "#,
        &[],
    );

    assert_unproven(
        r#"
            func same_position(pos values: &mut [u32], pos at: usize) requires(at + 1 < values.length()) ensures(values[at] == 0) { let rest = &mut values[1..]; rest[at] = 0; }
            func changed_bound(pos values: &mut [u32]) requires(values.length() > 5) ensures(values[3] == 0) { let mut from: usize = 1; let rest = &mut values[from..]; from = 2; rest[1] = 0; }
        "#,
        &["values[at] == 0", "values[3] == 0"],
    );
}

#[test]
fn a_write_through_several_references_changes_what_the_last_one_reaches() {
    const NESTED: &str = r#"
        struct Outer { mut holder: &mut Holder; }

        func clear_held(pos holder: &mut Holder) writes(holder.value.*) ensures(holder.value.* == 0) { holder.value.* = 0; }
        func clear_outer(pos outer: &mut Outer) writes(outer.holder.value.*) ensures(outer.holder.value.* == 0) { outer.holder.value.* = 0; }
    "#;

    assert_unproven(
        &format!(
            r#"{NESTED}
                func borrowed(pos holder: &mut Holder) ensures(holder.value.* == 0) {{ let value = &mut holder.value.*; value.* = 0; }}
                func lent(pos holder: &mut Holder) ensures(holder.value.* == 0) {{ clear(&mut holder.value.*); }}
                func lent_twice(pos outer: &mut Outer) ensures(outer.holder.value.* == 0) {{ clear(&mut outer.holder.value.*); }}
                func lent_holder(pos outer: &mut Outer) ensures(outer.holder.value.* == 0) {{ clear_held(&mut outer.holder.*); }}

                func own() -> u32 ensures(result == 0) {{ let mut cell: u32 = 1; {{ let mut holder = Holder {{ value = &mut cell }}; let way = &mut holder; way.value.* = 0; }} return cell; }}
                func own_lent() -> u32 ensures(result == 0) {{ let mut cell: u32 = 1; {{ let mut holder = Holder {{ value = &mut cell }}; let way = &mut holder; clear(&mut way.value.*); }} return cell; }}
                func own_nested() -> u32 ensures(result == 0) {{ let mut cell: u32 = 1; {{ let mut holder = Holder {{ value = &mut cell }}; let mut outer = Outer {{ holder = &mut holder }}; outer.holder.value.* = 0; }} return cell; }}
                func own_nested_lent() -> u32 ensures(result == 0) {{ let mut cell: u32 = 1; {{ let mut holder = Holder {{ value = &mut cell }}; let mut outer = Outer {{ holder = &mut holder }}; clear_outer(&mut outer); }} return cell; }}

                func moved(pos value: &mut u32) ensures(value.* == 0) {{ let mut holder = Holder {{ value = value }}; let way = &mut holder; way.value.* = 0; }}
                func moved_lent(pos value: &mut u32) ensures(value.* == 0) {{ let mut holder = Holder {{ value = value }}; let way = &mut holder; clear(&mut way.value.*); }}
                func reborrowed(pos value: &mut u32) ensures(value.* == 0) {{ let mut holder = Holder {{ value = &mut value.* }}; let way = &mut holder; way.value.* = 0; }}
                func part(pos pair: &mut Pair) requires(pair.second == 3) ensures(pair.first == 0, pair.second == 3) {{ let mut holder = Holder {{ value = &mut pair.first }}; let way = &mut holder; way.value.* = 0; }}
            "#
        ),
        &[],
    );

    assert_unproven(
        &format!(
            r#"{NESTED}
                func borrowed(pos holder: &mut Holder) requires(holder.value.* == 1) ensures(holder.value.* == 1) {{ clear(&mut holder.value.*); }}
                func own() -> u32 ensures(result == 1) {{ let mut cell: u32 = 1; {{ let mut holder = Holder {{ value = &mut cell }}; let way = &mut holder; way.value.* = 0; }} return cell; }}
                func own_lent() -> u32 ensures(result == 1) {{ let mut cell: u32 = 1; {{ let mut holder = Holder {{ value = &mut cell }}; let way = &mut holder; clear(&mut way.value.*); }} return cell; }}
                func own_nested() -> u32 ensures(result == 1) {{ let mut cell: u32 = 1; {{ let mut holder = Holder {{ value = &mut cell }}; let mut outer = Outer {{ holder = &mut holder }}; clear_outer(&mut outer); }} return cell; }}
                func moved(pos value: &mut u32) requires(value.* == 1) ensures(value.* == 1) {{ let mut holder = Holder {{ value = value }}; let way = &mut holder; way.value.* = 0; }}
            "#
        ),
        &[
            "holder.value.* == 1",
            "result == 1",
            "result == 1",
            "result == 1",
            "value.* == 1",
        ],
    );
}

#[test]
fn a_borrow_still_leads_to_the_same_place_once_a_reference_on_the_way_leads_elsewhere() {
    const TWO: &str = "let mut left: u32 = 1; let mut right: u32 = 1; {";

    const HELD: &str =
        "let mut holder = Holder { value = &mut left }; let way = &mut holder; let value = &mut way.value.*;";

    for replacement in [
        "way.value = &mut right;",
        "way.* = Holder { value = &mut right };",
        "if flag { way.value = &mut right; }",
        "if flag { way.* = Holder { value = &mut right }; } else { way.value = &mut right; }",
    ] {
        let source = |condition: &str, returned: &str| {
            format!(
                "func f(pos flag: bool) -> u32 ensures({condition}) {{ {TWO} {HELD} {replacement} value.* = 0; }} return {returned}; }}"
            )
        };

        assert_unproven(&source("result == 1", "right"), &[]);
        assert_unproven(&source("result == 1", "left"), &["result == 1"]);
        assert_unproven(&source("result == 0", "right"), &["result == 0"]);
    }

    // The place that an input leads to has no other name once the reference in the input leads elsewhere.
    for replacement in [
        "holder.value = other;",
        "holder.* = Holder { value = other };",
    ] {
        let source = |requires: &str, ensures: &str| {
            format!(
                r#"
                    func f(pos holder: &mut Holder, pos other: &mut u32)
                        borrows(holder.value, other)
                        requires({requires})
                        ensures({ensures})
                    {{
                        let value = &mut holder.value.*;

                        {replacement}
                        value.* = 0;
                    }}
                "#
            )
        };

        assert_unproven(&source("true", "other.* == 0"), &["other.* == 0"]);
        assert_unproven(&source("true", "holder.value.* == 0"), &["holder.value.* == 0"]);
    }
}
