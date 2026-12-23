use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_outcome;

const DECLARATIONS: &str = r"
    module app;

    struct Item { mut id: i32; }

    struct At { mut index: usize; }

    struct Slot { mut item: Item; mut id: i32; }

    func make() -> Item { return { id = 1 }; }

    func eat(pos item: Item) {}

    func observe<T>(pos value: &T) {}

    func advance(pos at: &mut At) { at.index = 1; }
";

/// Checks bodies that get `items`, `slots`, `rows`, `index` and `other`.
fn assert_moves(cases: &[(&str, bool)]) {
    for (body, valid) in cases {
        let source = format!(
            r"{DECLARATIONS}
            func run(
                mut pos items: [Item; 3],
                mut pos slots: [Slot; 2],
                mut pos rows: [[Item; 2]; 2],
                index: usize,
                other: usize,
                flag: bool
            )
                requires(index < 2, other < 2)
            {{
                {body}
            }}"
        );

        let expected = (!valid).then_some(DiagnosticKind::CheckingUseOfMovedStorage);

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, body);
    }
}

#[test]
fn an_array_is_whole_again_once_every_moved_element_is_put_back() {
    assert_moves(&[
        ("eat(items[0]); items[0] = make(); observe(&items);", true),
        ("eat(items[0]); items[0] = make(); observe(&items[index]);", true),
        (
            "eat(items[0]); eat(items[1]); items[1] = make(); items[0] = make(); observe(&items);",
            true,
        ),
        ("eat(slots[1].item); slots[1].item = make(); observe(&slots);", true),
        ("eat(rows[1][0]); rows[1][0] = make(); observe(&rows);", true),
        ("while flag { eat(items[2]); items[2] = make(); } observe(&items);", true),
        ("eat(items[0]); observe(&items);", false),
        ("eat(items[0]); observe(&items[index]);", false),
        ("eat(items[0]); eat(items[1]); items[1] = make(); observe(&items);", false),
        ("eat(slots[1].item); slots[1].id = 3; observe(&slots);", false),
        ("eat(rows[1][0]); eat(rows[0][0]); rows[1][0] = make(); observe(&rows);", false),
        ("eat(items[0]); if flag { items[0] = make(); } observe(&items);", false),
    ]);
}

#[test]
fn an_element_put_back_at_a_fixed_position_does_not_replace_one_moved_at_a_run_time_index() {
    assert_moves(&[
        ("eat(items[index]); items[0] = make(); observe(&items);", false),
        ("eat(rows[index][0]); rows[0][0] = make(); observe(&rows);", false),
        ("eat(rows[0][index]); rows[0][0] = make(); observe(&rows);", false),
        ("eat(items[index]); items = [make(), make(), make()]; observe(&items);", true),
    ]);
}

#[test]
fn an_element_put_back_at_the_index_it_was_moved_from_makes_the_array_whole() {
    assert_moves(&[
        ("eat(items[index]); items[index] = make(); observe(&items);", true),
        ("eat(items[index]); items[index] = make(); eat(items[0]);", true),
        ("eat(slots[index].item); slots[index].item = make(); observe(&slots);", true),
        (
            "eat(slots[index].item); slots[index] = { item = make(), id = 1 }; observe(&slots);",
            true,
        ),
        ("eat(rows[index][other]); rows[index][other] = make(); observe(&rows);", true),
        (
            "let at: At = { index = other }; if at.index < 2 { eat(items[at.index]); items[at.index] = make(); } observe(&items);",
            true,
        ),
        // Every way to the write puts back the element that this way moved.
        ("if flag { eat(items[index]); } items[index] = make(); observe(&items);", true),
        (
            "for at in 0..index { if flag { eat(items[at]); } items[at] = make(); } observe(&items);",
            true,
        ),
    ]);
}

#[test]
fn an_element_put_back_at_an_index_calculated_in_the_same_way_makes_the_array_whole() {
    assert_moves(&[
        (
            "eat(items[index + 1]); items[index + 1] = make(); observe(&items);",
            true,
        ),
        (
            "eat(items[index + other]); if flag { items[index + other] = make(); } else { items[index + other] = make(); } observe(&items);",
            true,
        ),
        (
            "let order: [usize; 2] = [0, 1]; if order[index] < 2 { eat(items[order[index]]); items[order[index]] = make(); } observe(&items);",
            true,
        ),
        (
            "let order: [usize; 2] = [0, 1]; if order[index] < 2 { eat(items[order[index] + 1]); items[order[index] + 1] = make(); } observe(&items);",
            true,
        ),
        (
            "eat(items[index + 1]); items[other + 1] = make(); observe(&items);",
            false,
        ),
        ("eat(items[index + 1]); items[index] = make(); observe(&items);", false),
        (
            "let mut at = index; eat(items[at + 1]); at = other; items[at + 1] = make(); observe(&items);",
            false,
        ),
        (
            "let mut order: [usize; 2] = [0, 1]; if order[index] < 2 { eat(items[order[index]]); order[0] = 1; if order[index] < 2 { items[order[index]] = make(); } } observe(&items);",
            false,
        ),
    ]);
}

#[test]
fn an_element_put_back_at_an_index_that_may_be_another_one_leaves_the_array_incomplete() {
    assert_moves(&[
        ("eat(items[index]); items[other] = make(); observe(&items);", false),
        ("eat(items[0]); items[index] = make(); observe(&items);", false),
        ("eat(rows[index][other]); rows[other][index] = make(); observe(&rows);", false),
        ("eat(slots[index].item); slots[index].id = 3; observe(&slots);", false),
        ("eat(items[index]); if flag { items[index] = make(); } observe(&items);", false),
        (
            "let mut at = index; eat(items[at]); at = other; items[at] = make(); observe(&items);",
            false,
        ),
        (
            "let mut at: At = { index = 0 }; eat(items[at.index]); at.index = 1; items[at.index] = make(); observe(&items);",
            false,
        ),
        (
            "let mut at: At = { index = 0 }; eat(items[at.index]); advance(&mut at); if at.index < 2 { items[at.index] = make(); } observe(&items);",
            false,
        ),
        (
            "let order: [usize; 2] = [0, 1]; let mut at = index; if order[at] < 2 { eat(items[order[at]]); at = other; if order[at] < 2 { items[order[at]] = make(); } } observe(&items);",
            false,
        ),
        // The loop variable is not known to be the index that the element comes back at.
        (
            "for at in 0..other { if at == index { eat(items[at]); break; } } items[index] = make(); observe(&items);",
            false,
        ),
    ]);
}
