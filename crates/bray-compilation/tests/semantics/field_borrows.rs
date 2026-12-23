use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

const DECLARATIONS: &str = r#"
    module app;

    struct Item { mut id: i32; }
    struct Pair { mut left: &Item; mut right: &Item; }
    struct Nested { mut pair: Pair; mut other: &Item; }
    struct Slot { mut item: &Item; }
    struct Slots { mut near: Slot; mut far: Slot; }

    func look(pos item: &Item) {}
    func put(pos slot: &mut Slot, pos item: &Item) {}
    func fill(pos slots: &mut Slots, pos item: &Item) {}
    func last(pos items: [&Item; 3]) -> &Item { return items[2]; }
    func pair_up(pos item: &Item) -> Pair { return { left = item, right = item }; }

    struct Tag { mut item: &Item; mut number: i32; }
    struct Label { item: &Item; number: &i32; }

    func tag(pos item: &Item) -> Tag { return { item = item, number = 1 }; }
    func count(pos slot: &mut Slot, pos number: &i32) {}
    func raise(pos slot: &mut Slot, pos number: &mut i32) {}
    func file(pos slot: &mut Slot, pos tag: &Tag) {}
    func label(pos slot: &mut Slot, pos label: Label) {}
"#;

/// Checks the bodies of functions that get `outer: &Item` and return a borrow that outlives them.
fn assert_returns(bodies: &[&str], is_valid: bool) {
    for body in bodies {
        let source = format!(
            r#"{DECLARATIONS}
            func subject(pos outer: &Item, flag: bool) -> &Item
            {{
                let own: Item = {{ id = 1 }};

                {body}
            }}"#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if is_valid {
            assert!(!diagnostics.has_errors(), "{body}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
        }
    }
}

#[test]
fn a_part_of_a_new_value_holds_only_its_own_borrows() {
    assert_returns(
        &[
            "let pair = (outer, &own); return pair.0;",
            "let pair: Pair = { left = outer, right = &own }; return pair.left;",
            "let pair = ((outer, &own), &own); return (pair.0).0;",
            "let nested: Nested = { pair = { left = &own, right = outer }, other = &own }; return nested.pair.right;",
            "let pair = (outer, &own); let copy = pair; return copy.0;",
            "let pair = (outer, &own); let (first, _) = pair; return first;",
            "let pair = if flag { yield (outer, &own); } else { yield (outer, outer); }; return pair.0;",
            "let pair = (outer, &own); let lent = &pair; return lent.0;",
        ],
        true,
    );

    assert_returns(
        &[
            "let pair = (outer, &own); return pair.1;",
            "let pair: Pair = { left = outer, right = &own }; return pair.right;",
            "let pair = ((outer, &own), outer); return (pair.0).1;",
            "let pair = (outer, &own); let copy = pair; return copy.1;",
            "let pair = if flag { yield (outer, &own); } else { yield (&own, outer); }; return pair.0;",
            "let pair = (outer, &own); let lent = &pair; return lent.1;",
        ],
        false,
    );
}

#[test]
fn a_write_to_a_part_replaces_only_what_that_part_holds() {
    assert_returns(
        &[
            "let mut pair: Pair = { left = &own, right = &own }; pair.left = outer; return pair.left;",
            "let mut nested: Nested = { pair = pair_up(&own), other = &own }; nested.pair = pair_up(outer);
             return nested.pair.right;",
            "let mut pair: Pair = { left = outer, right = outer }; let mut turn: i32 = 0;
             while turn < 3 { pair.right = &own; turn = turn + 1; } return pair.left;",
        ],
        true,
    );

    assert_returns(
        &[
            "let mut pair: Pair = { left = outer, right = outer }; pair.left = &own; return pair.left;",
            "let mut pair: Pair = { left = &own, right = &own }; pair.left = outer; return pair.right;",
            "let mut pair: Pair = { left = &own, right = &own }; if flag { pair.left = outer; } return pair.left;",
        ],
        false,
    );
}

#[test]
fn an_element_of_an_array_holds_only_its_own_borrows() {
    assert_returns(
        &[
            "let items: [&Item; 2] = [outer, &own]; return items[0];",
            "let mut items: [&Item; 2] = [outer, outer]; items[1] = &own; return items[0];",
            "let mut items: [&Item; 2] = [&own, &own]; items[0] = outer; return items[0];",
            "let pairs: [Pair; 2] = [{ left = outer, right = &own }, { left = &own, right = &own }];
             return pairs[0].left;",
        ],
        true,
    );

    assert_returns(
        &[
            "let items: [&Item; 2] = [outer, &own]; return items[1];",
            "let mut items: [&Item; 2] = [outer, outer]; items[0] = &own; return items[0];",
            // Any element may be the one at an index that the body calculates.
            "let index: usize = if flag { yield 0; } else { yield 1; }; let mut items: [&Item; 2] = [outer, outer];
             items[index] = &own; return items[1];",
            "let index: usize = if flag { yield 0; } else { yield 1; }; let items: [&Item; 2] = [outer, &own];
             return items[index];",
            // The body names no part that holds the borrow, but the call can return it.
            "let items: [&Item; 3] = [outer, outer, &own]; look(items[0]); return last(items);",
        ],
        false,
    );
}

#[test]
fn what_a_call_returns_or_stores_can_be_in_any_part_that_it_reaches() {
    assert_returns(
        &[
            "let mut slots: Slots = { near = { item = outer }, far = { item = outer } }; put(&mut slots.far, &own);
           return slots.near.item;",
        ],
        true,
    );

    assert_returns(
        &[
            "let pair = pair_up(&own); return pair.left;",
            // The parts that nothing names keep what the call returned, whatever happens to the others.
            "let mut nested: Nested = { pair = pair_up(&own), other = outer }; let mut pair = nested.pair;
             pair.left = outer; nested.pair = pair; let moved = nested; return moved.pair.right;",
            "let mut slots: Slots = { near = { item = outer }, far = { item = outer } }; put(&mut slots.far, &own);
             return slots.far.item;",
            "let mut slots: Slots = { near = { item = outer }, far = { item = outer } }; fill(&mut slots, &own);
             return slots.near.item;",
        ],
        false,
    );
}

#[test]
fn a_borrow_of_a_part_without_borrows_leads_to_none() {
    assert_returns(
        &[
            "let mut slot: Slot = { item = outer }; let tagged = tag(&own); count(&mut slot, &tagged.number);
             return slot.item;",
            "let mut slot: Slot = { item = outer }; let tagged = tag(&own); let number = &tagged.number;
             count(&mut slot, number); return slot.item;",
            "let mut slot: Slot = { item = outer }; let tagged = tag(&own); let lent = &tagged;
             count(&mut slot, &lent.number); return slot.item;",
            "let mut slot: Slot = { item = outer }; let mut tagged = tag(&own); let lent = &mut tagged;
             raise(&mut slot, &mut lent.number); return slot.item;",
            "let mut slot: Slot = { item = outer }; let tags: [Tag; 2] = [tag(&own), tag(&own)];
             count(&mut slot, &tags[1].number); return slot.item;",
            "let mut slot: Slot = { item = outer }; let mut other: Item = { id = 2 }; let tagged = tag(&other);
             label(&mut slot, { item = outer, number = &tagged.number }); other.id = 3; look(slot.item);
             return outer;",
        ],
        true,
    );

    assert_returns(
        &[
            "let mut slot: Slot = { item = outer }; let tagged = tag(&own); file(&mut slot, &tagged);
             return slot.item;",
            "let mut slot: Slot = { item = outer }; let pair = (tag(&own), 1); file(&mut slot, &pair.0);
             return slot.item;",
        ],
        false,
    );
}

#[test]
fn a_part_that_got_a_new_value_leaves_the_old_target_free() {
    for (left, is_valid) in [("&second", true), ("&first", false)] {
        let source = format!(
            r#"{DECLARATIONS}
            func subject()
            {{
                let mut first: Item = {{ id = 1 }};
                let second: Item = {{ id = 2 }};
                let mut pair: Pair = {{ left = &first, right = &second }};

                pair.left = {left};
                first.id = 3;
                look(pair.left);
                look(pair.right);
            }}"#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if is_valid {
            assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingConflictingBorrow);
        }
    }
}

#[test]
fn a_borrow_in_a_loop_conflicts_with_one_that_is_kept_from_an_earlier_turn() {
    for (turn, is_valid) in [
        ("kept = &mut item;", true),
        ("change(kept); kept = &mut item;", true),
        ("let next = &mut item; change(kept); kept = next;", false),
        ("let next = &mut item; change_both(kept, next); kept = next;", false),
    ] {
        let application = compilation(&format!(
            r#"{DECLARATIONS}
            func change(pos item: &mut Item) {{ item.id = 1; }}
            func change_both(pos left: &mut Item, pos right: &mut Item) {{ left.id = 1; right.id = 2; }}

            func subject(flag: bool)
            {{
                let mut item: Item = {{ id = 1 }};
                let mut other: Item = {{ id = 2 }};
                let mut kept = &mut other;

                while flag {{ {turn} }}

                change(kept);
            }}"#
        ));

        let diagnostics = application.check_diagnostics();

        if is_valid {
            assert!(!diagnostics.has_errors(), "{turn}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingConflictingBorrow);
        }
    }
}
