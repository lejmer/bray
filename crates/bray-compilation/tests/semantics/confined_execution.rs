use super::call_requirements::unproven_calls;
use super::execution_promises::assert_broken;

#[test]
fn a_confined_body_may_only_change_what_it_is_given() {
    assert_broken(
        r#"
            func changes(pos cell: &mut Cell) executes(confined, total) { cell.value = 4; }
            func calls_confined(pos cell: &mut Cell) executes(confined, total) { changes(cell); }
            func calls_pure(pos cell: &mut Cell) executes(confined, total) { cell.value = unchanged(5); }
            func calls_other(pos cell: &mut Cell) executes(confined) { touch(cell.value); }
            func ends_loud(pos value: Loud) executes(confined) {}
        "#,
        &[("confined", "touch(cell.value)"), ("confined", "{}")],
    );
}

#[test]
fn a_pure_body_calls_const_functions_that_change_its_own_values() {
    assert_broken(
        r#"
            const func set(pos cell: &mut Cell, pos value: i64) { cell.value = value; }

            func own(pos start: i64) -> i64 executes(pure, total)
            {
                let mut cell = Cell { value = start };

                set(&mut cell, 3);

                return cell.value;
            }

            func given(pos cell: &mut Cell) executes(pure, total) { set(cell, 3); }

            func given_value(pos cell: &mut Cell, pos change: const func(pos cell: &mut Cell)) executes(pure) { change(cell); }
        "#,
        &[("pure", "set(cell, 3)"), ("pure", "change(cell)")],
    );
}

#[test]
fn a_confined_call_without_a_write_set_can_change_anything() {
    assert_broken(
        r#"
            func changes(pos cell: &mut Cell) executes(confined, total) { cell.value = 4; }

            func own() -> i64 executes(pure)
            {
                let mut cell = Cell { value = 1 };

                changes(&mut cell);

                return cell.value;
            }
        "#,
        &[("pure", "changes(&mut cell)")],
    );
}

#[test]
fn a_pure_callable_value_changes_nothing() {
    let call = |promise: &str, ty: &str| {
        format!(
            r#"
                module app;

                struct State {{ mut ready: bool; }}

                func need(pos ready: bool) requires(ready) {{}}

                func use_value(pos state: &mut State, pos run: {ty}(pos state: &mut State) {promise})
                    requires(state.ready)
                {{
                    run(state);
                    need(state.ready);
                }}
            "#
        )
    };

    assert!(unproven_calls(&call("executes(pure, total)", "func"), &[]).is_empty());

    for (promise, ty) in [
        ("executes(confined, total)", "func"),
        ("", "const func"),
        ("", "func"),
    ] {
        assert_eq!(unproven_calls(&call(promise, ty), &[]), ["need(state.ready)"], "{ty} {promise}");
    }
}

#[test]
fn a_confined_implementation_fulfills_a_confined_member() {
    assert_broken(
        r#"
            trait Change { mut func change() executes(confined, total); }

            impl CellChange = Cell(Change) { mut func change() executes(confined, total) { self.value = 4; } }
            impl QuietChange = Quiet(Change) { mut func change() executes(pure, total) {} }
        "#,
        &[],
    );
}
