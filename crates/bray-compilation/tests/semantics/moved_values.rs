use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_outcome;

const DECLARATIONS: &str = r"
    module app;

    struct Item { mut id: i32; }

    struct Slot { mut item: Item; mut id: i32; }

    func make() -> Item { return { id = 1 }; }

    func eat(pos item: Item) {}

    func observe<T>(pos value: &T) {}
";

/// Checks bodies that get `items`, `slots`, `rows` and `index`.
fn assert_moves(cases: &[(&str, bool)]) {
    for (body, valid) in cases {
        let source = format!(
            r"{DECLARATIONS}
            func run(
                mut pos items: [Item; 3],
                mut pos slots: [Slot; 2],
                mut pos rows: [[Item; 2]; 2],
                index: usize,
                flag: bool
            )
                requires(index < 2)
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
