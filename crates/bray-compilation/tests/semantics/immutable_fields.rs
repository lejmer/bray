use super::call_requirements::unproven_calls;

const DECLARATIONS: &str = r#"
    module app;

    struct Inner { mut count: u32; limit: u32; }
    struct Outer { id: u32; mut inner: Inner; mut open: u32; }
    struct Linked { id: u32; target: &mut Inner; }
    struct Slot<T> { id: u32; mut value: T; }

    func high(pos value: u32) requires(value > 5) {}

    func inner(pos outer: &mut Outer) -> &mut Inner
        requires(outer.id > 5, outer.open > 5, outer.inner.limit > 5)
        ensures(outer.id > 5, outer.open > 5, outer.inner.limit > 5)
    {
        return &mut outer.inner;
    }

    func whole(pos outer: &mut Outer) -> &mut Outer requires(outer.id > 5) ensures(outer.id > 5) { return outer; }

    func linked_to(pos linked: &mut Linked) -> &mut Inner
        requires(linked.id > 5, linked.target.count > 5)
        ensures(linked.id > 5, linked.target.count > 5)
    {
        return linked.target;
    }

    func value<T>(pos slot: &mut Slot<T>) -> &mut T requires(slot.id > 5) ensures(slot.id > 5)
    {
        return &mut slot.value;
    }

    func choose<T>(pos outer: &mut Outer, pos other: &mut T) -> &mut T requires(outer.id > 5) ensures(outer.id > 5)
    {
        return other;
    }

    func change(pos inner: &mut Inner) {}
    func change_whole(pos outer: &mut Outer) {}
"#;

/// Checks a body and compares the calls whose requirements it doesn't establish, in source order.
fn assert_unproven(body: &str, expected: &[&str]) {
    assert_eq!(unproven_calls(&format!("{DECLARATIONS}{body}"), &[]), expected, "{body}");
}

#[test]
fn an_immutable_field_stays_while_other_code_changes_the_rest() {
    assert_unproven(
        r#"
            func assigned(pos outer: &mut Outer)
                requires(outer.id > 5, outer.open > 5, outer.inner.limit > 5)
            {
                inner(outer).count = 1;
                high(outer.id);
            }

            func called(pos start: Outer, pos rounds: u32)
                requires(start.id > 5, start.open > 5, start.inner.limit > 5)
            {
                let mut outer = start;
                let part = inner(&mut outer);

                for _ in 0..rounds { change(part); }

                high(outer.id);
            }

            func behind_a_stored_borrow(pos linked: &mut Linked)
                requires(linked.id > 5, linked.target.count > 5)
            {
                linked_to(linked).count = 1;
                high(linked.id);
            }

            func of_an_unknown_type<T>(pos slot: &mut Slot<T>, pos next: T)
                requires(slot.id > 5)
                with(disposable<T>())
            {
                value<T>(slot).* = next;
                high(slot.id);
            }
        "#,
        &[],
    );
}

#[test]
fn a_field_is_forgotten_when_other_code_can_change_it() {
    assert_unproven(
        r#"
            func mutable(pos outer: &mut Outer)
                requires(outer.id > 5, outer.open > 5, outer.inner.limit > 5)
            {
                inner(outer).count = 1;
                high(outer.open);
            }

            func inside_a_mutable_field(pos outer: &mut Outer)
                requires(outer.id > 5, outer.open > 5, outer.inner.limit > 5)
            {
                inner(outer).* = { count = 1, limit = 1 };
                high(outer.inner.limit);
            }

            func replaced(pos outer: &mut Outer, pos other: Outer)
                requires(outer.id > 5)
            {
                whole(outer).* = other;
                high(outer.id);
            }

            func given_away(pos first: &mut Outer)
                requires(first.id > 5)
            {
                change_whole(whole(first));
                high(first.id);
            }

            func behind_a_stored_borrow(pos linked: &mut Linked)
                requires(linked.id > 5, linked.target.count > 5)
            {
                linked_to(linked).count = 1;
                high(linked.target.count);
            }

            func maybe_the_same_type<T>(pos second: &mut Outer, pos other: &mut T, pos next: T)
                requires(second.id > 5)
                with(disposable<T>())
            {
                choose<T>(second, other).* = next;
                high(second.id);
            }
        "#,
        &[
            "high(outer.open)",
            "high(outer.inner.limit)",
            "high(outer.id)",
            "high(first.id)",
            "high(linked.target.count)",
            "high(second.id)",
        ],
    );
}

#[test]
fn a_result_that_borrows_a_field_leaves_the_other_fields_as_they_are() {
    assert_unproven(
        r#"
            func part(pos outer: &mut Outer) -> &mut Inner borrows(&mut outer.inner) writes() { return &mut outer.inner; }
            func any_part(pos outer: &mut Outer) -> &mut Inner writes() { return &mut outer.inner; }

            func through_part(pos outer: &mut Outer) requires(outer.open > 5)
            {
                part(outer).count = 1;
                high(outer.open);
            }

            func through_any_part(pos outer: &mut Outer) requires(outer.open > 5)
            {
                any_part(outer).count = 1;
                high(outer.open);
            }
        "#,
        &["high(outer.open)"],
    );
}
