use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

const DECLARATIONS: &str = r#"
    module app;

    struct Item { mut id: i32; }
    struct Slot<T> { mut item: T; }

    func take<T>(pos slot: &mut Slot<T>) -> T { panic("not called"); }
    func take_item(pos slot: &mut Slot<(&Item)>) -> &Item { panic("not called"); }
    func get<T>(pos slot: &Slot<T>) -> &T { return &slot.item; }
    func keep<T>(pos slot: &mut Slot<T>, pos item: T) {}

    trait Source
    {
        type Output;

        mut func next() -> Output;
        mut func current() -> &Item;
    }

    impl Slot<(&Item)>(Source)
    {
        type Output = (&Item);

        mut func next() -> &Item { panic("not called"); }
        mut func current() -> &Item { panic("not called"); }
    }
"#;

fn assert_borrows(source: &str, valid: bool) {
    let application = compilation(&format!("{DECLARATIONS}{source}"));
    let diagnostics = application.check_diagnostics();

    if valid {
        assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
    } else {
        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingConflictingBorrow);
    }
}

#[test]
fn a_result_keeps_a_lent_borrow_only_where_its_declared_type_has_a_place_for_one() {
    for (first, second, valid) in [
        ("take<(&Item)>(&mut slot)", "take<(&Item)>(&mut slot)", true),
        ("take_item(&mut slot)", "take_item(&mut slot)", false),
        ("take_item(&mut slot)", "take<(&Item)>(&mut slot)", false),
    ] {
        assert_borrows(
            &format!(
                r#"
                func caller(pos slot: &mut Slot<(&Item)>) -> i32
                {{
                    let first: &Item = {first};
                    let second: &Item = {second};

                    return first.id;
                }}
            "#
            ),
            valid,
        );
    }
}

#[test]
fn a_type_parameter_is_no_place_for_a_lent_borrow_in_a_generic_caller() {
    assert_borrows(
        r#"
            func caller<T>(pos slot: &mut Slot<T>) -> T
            {
                let first: T = take<T>(&mut slot);
                let second: T = take<T>(&mut slot);

                return first;
            }
        "#,
        true,
    );
}

#[test]
fn a_fulfillment_keeps_what_its_trait_declares() {
    for (member, valid) in [("next", true), ("current", false)] {
        assert_borrows(
            &format!(
                r#"
                func caller(pos slot: &mut Slot<(&Item)>) -> i32
                {{
                    let first: &Item = slot(Source).{member}();
                    let second: &Item = slot(Source).{member}();

                    return first.id;
                }}
            "#
            ),
            valid,
        );
    }
}

#[test]
fn a_result_keeps_the_borrows_that_lie_inside_its_inputs() {
    for changed in ["item.id = 2;", ""] {
        assert_borrows(
            &format!(
                r#"
                func caller() -> i32
                {{
                    let mut item: Item = {{ id = 1 }};
                    let mut slot: Slot<(&Item)> = {{ item = &item }};
                    let first: &Item = take<(&Item)>(&mut slot);

                    {changed}

                    return first.id;
                }}
            "#
            ),
            changed.is_empty(),
        );
    }
}

#[test]
fn a_result_that_borrows_the_input_protects_it() {
    assert_borrows(
        r#"
            func read(pos value: &i32) -> i32 { return 1; }
            func caller(pos slot: &mut Slot<i32>) -> i32
            {
                let first = get<i32>(&slot);

                slot.item = 2;

                return read(first);
            }
        "#,
        false,
    );
}

#[test]
fn a_callee_stores_what_it_gets_by_value() {
    assert_borrows(
        r#"
            func caller(pos slot: &mut Slot<(&Item)>, pos item: &mut Item) -> i32
            {
                keep<(&Item)>(&mut slot, &item);

                item.id = 2;

                return slot.item.id;
            }
        "#,
        false,
    );
}

#[test]
fn an_awaited_result_keeps_only_what_the_completion_can_hold() {
    for (result, callee, valid) in [
        ("T", "later<(&Item)>", true),
        ("&T", "later_item<(&Item)>", false),
    ] {
        assert_borrows(
            &format!(
                r#"
                async func later<T>(pos slot: &mut Slot<T>) -> T {{ panic("not called"); }}
                async func later_item<T>(pos slot: &mut Slot<T>) -> &T {{ panic("not called"); }}
                async func caller(pos slot: &mut Slot<(&Item)>) -> i32
                {{
                    // The completion is declared as `{result}`.
                    let first = await {callee}(&mut slot);
                    let second = await later<(&Item)>(&mut slot);

                    return first.id;
                }}
            "#
            ),
            valid,
        );
    }
}

#[test]
fn a_future_keeps_every_argument_until_it_completes() {
    assert_borrows(
        r#"
            async func later<T>(pos slot: &mut Slot<T>) -> T { panic("not called"); }
            async func caller(pos slot: &mut Slot<(&Item)>) -> i32
            {
                let pending = later<(&Item)>(&mut slot);
                let second: &Item = take<(&Item)>(&mut slot);
                let first = await pending;

                return first.id;
            }
        "#,
        false,
    );
}

#[test]
fn a_callable_value_may_return_what_it_is_lent() {
    assert_borrows(
        r#"
            func caller<T>(pos slot: &mut Slot<T>, pos call: func(pos slot: &mut Slot<T>) -> T) -> T
            {
                let first: T = call(&mut slot);
                let second: T = call(&mut slot);

                return first;
            }
        "#,
        false,
    );
}

#[test]
fn the_completion_of_a_returned_future_keeps_what_the_future_was_lent() {
    for changed in ["item.id = 2;", ""] {
        assert_borrows(
            &format!(
                r#"
                async func pass<T>(pos value: T) -> T {{ return value; }}
                func prepare(pos item: &Item) -> Future<(&Item)> {{ return pass<(&Item)>(item); }}
                async func caller() -> i32
                {{
                    let mut item: Item = {{ id = 1 }};
                    let first = await prepare(&item);

                    {changed}

                    return first.id;
                }}
            "#
            ),
            changed.is_empty(),
        );
    }
}
