//! What a body knows of the promises of the destructors that ended its values.

use bray_diagnostics::DiagnosticKind;

use crate::support::fixtures::source_errors;

const DECLARATIONS: &str = r#"
    module app;

    struct Clear
    {
        target: &mut u32;

        destruct() ensures(self.target.* == 0) { self.target.* = 0; }
    }

    struct Reset
    {
        target: &mut u32;

        destruct() executes(total) ensures(self.target.* == 0) { self.target.* = 0; }
    }

    struct Holder { clear: Clear; count: u32; }

    struct Set
    {
        target: &mut u32;
        value: u32;

        destruct() ensures(self.target.* == self.value) { self.target.* = self.value; }
    }

    struct StaysZero
        requires(self.number.* == 0)
    {
        number: &mut u32;

        destruct() requires(self.number.* == 0) {}
    }

    func keep(pos clear: Clear) {}
    func need_zero(pos value: u32) requires(value == 0) {}
"#;

/// Checks declarations and expects one error of a kind for each of these texts, in source order. The source that an
/// error names contains its text.
fn assert_unproven(kind: DiagnosticKind, body: &str, expected: &[&str]) {
    let errors = source_errors(&format!("{DECLARATIONS}{body}"));

    let matches = errors.len() == expected.len()
        && errors
            .iter()
            .zip(expected)
            .all(|((found, source), text)| *found == kind && source.contains(text));

    assert!(matches, "{body}\nexpected {expected:#?}, found {errors:#?}");
}

#[test]
fn what_a_destructor_promises_holds_after_the_value_ended() {
    assert_unproven(
        DiagnosticKind::CheckingPostconditionNotProven,
        r#"
            func after_a_scope(pos mut value: u32) -> u32
                ensures(result == 0)
            {
                { let clear: Clear = { target = &mut value }; }

                return value;
            }

            func inside_another_value(pos mut value: u32) -> u32
                ensures(result == 0)
            {
                { let holder: Holder = { clear = { target = &mut value }, count = 3 }; }

                return value;
            }

            func in_a_tuple(pos mut value: u32) -> u32
                ensures(result == 0)
            {
                { let pair: (u32, Clear) = (1, { target = &mut value }); }

                return value;
            }

            func in_an_array(pos mut first: u32, pos mut second: u32) -> u32
                ensures(result == 0)
            {
                { let both: [Clear; 2] = [{ target = &mut first }, { target = &mut second }]; }

                return first;
            }

            func in_a_nullable(pos mut value: u32) -> u32
                ensures(result == 0)
            {
                { let clear: Clear? = Clear { target = &mut value }; }

                return value;
            }

            func replaced(pos mut first: u32, pos mut second: u32) -> u32
                ensures(result == 0)
            {
                let mut clear: Clear = { target = &mut first };

                clear = { target = &mut second };

                return first;
            }

            func thrown_away(pos mut value: u32) -> u32
                ensures(result == 0)
            {
                { _ = Clear { target = &mut value }; }

                return value;
            }

            func of_the_caller(pos clear: Clear)
                ensures(clear.target.* == 0)
            {
            }

            func wrong(pos mut value: u32) -> u32
                ensures(result == 1)
            {
                { let clear: Clear = { target = &mut value }; }

                return value;
            }

            func changed_later(pos mut value: u32, pos next: u32) -> u32
                ensures(result == 0)
            {
                { let clear: Clear = { target = &mut value }; }

                value = next;

                return value;
            }
        "#,
        &["result == 1", "result == 0"],
    );
}

#[test]
fn a_promise_holds_only_on_the_paths_where_the_value_ended() {
    assert_unproven(
        DiagnosticKind::CheckingPostconditionNotProven,
        r#"
            func on_one_path(pos mut value: u32, pos flag: bool) -> u32
                ensures(!flag || result == 0)
            {
                if flag { let clear: Clear = { target = &mut value }; }

                return value;
            }

            func moved_on_one_path(pos mut value: u32, pos flag: bool) -> u32
                ensures(flag || result == 0)
            {
                {
                    let clear: Clear = { target = &mut value };

                    if flag { keep(clear); }
                }

                return value;
            }

            func not_on_the_other_path(pos mut value: u32, pos flag: bool) -> u32
                ensures(result == 0)
            {
                if flag { let clear: Clear = { target = &mut value }; }

                return value;
            }

            func not_after_the_move(pos mut value: u32, pos flag: bool) -> u32
                ensures(result == 0)
            {
                {
                    let clear: Clear = { target = &mut value };

                    if flag { keep(clear); }
                }

                return value;
            }
        "#,
        &["result == 0", "result == 0"],
    );
}

#[test]
fn a_promise_can_name_what_the_ended_value_held() {
    assert_unproven(
        DiagnosticKind::CheckingPostconditionNotProven,
        r#"
            func set(pos mut value: u32) -> u32
                ensures(result == 7)
            {
                { let setter: Set = { target = &mut value, value = 7 }; }

                return value;
            }

            func set_to_an_input(pos mut value: u32, pos next: u32) -> u32
                ensures(result == next)
            {
                { let setter: Set = { target = &mut value, value = next }; }

                return value;
            }

            func set_to_another(pos mut value: u32, pos next: u32) -> u32
                ensures(result == 8)
            {
                { let setter: Set = { target = &mut value, value = next }; }

                return value;
            }
        "#,
        &["result == 8"],
    );
}

#[test]
fn a_destructor_changes_what_the_references_in_its_receiver_reach() {
    // Both bodies know the number before the end. The last destructor speaks of a part that no body names.
    assert_unproven(
        DiagnosticKind::CheckingPostconditionNotProven,
        r#"
            struct Link { number: &mut u32; count: u32; }

            struct Follow
            {
                link: Link;

                destruct() ensures(self.link.number.* == self.link.count) { self.link.number.* = self.link.count; }
            }

            struct Mark { is_kept: bool; }

            struct Marked
            {
                target: &mut u32;
                mark: Mark;

                destruct() ensures(self.target.* == 0 || self.mark.is_kept) { self.target.* = 0; }
            }

            func direct(pos mut value: u32) -> u32
                requires(value == 5)
                ensures(result == 0)
                ensures(result == 5)
            {
                { let clear: Clear = { target = &mut value }; }

                return value;
            }

            func nested(pos mut value: u32) -> u32
                requires(value == 5)
                ensures(result == 3)
                ensures(result == 6)
            {
                { let follow: Follow = { link = { number = &mut value, count = 3 } }; }

                return value;
            }

            func received(pos marked: Marked, pos value: u32) -> u32
                requires(value == 5)
                ensures(result == 5)
            {
                return value;
            }
        "#,
        &["result == 5", "result == 6"],
    );
}

#[test]
fn a_promise_holds_in_each_round_of_a_loop() {
    assert_unproven(
        DiagnosticKind::CheckingRequirementNotProven,
        r#"
            func each_round(pos mut value: u32, pos count: u32)
            {
                for index in 0..count
                {
                    { let clear: Clear = { target = &mut value }; }

                    need_zero(value);

                    value = index;
                }

                need_zero(value);
            }
        "#,
        &["need_zero(value)"],
    );
}

#[test]
fn a_cleanup_that_goes_on_after_a_panic_does_not_rely_on_the_promise() {
    let body = |ended: &str| {
        format!(
            r#"
                func cleaned(pos mut value: u32)
                    requires(value == 0)
                {{
                    let last: StaysZero = {{ number = &mut value }};
                    let first: {ended} = {{ target = &mut last.number.* }};
                }}
            "#
        )
    };

    // The destructor may panic after it has changed the number, and then the other value still ends.
    assert_unproven(
        DiagnosticKind::CheckingRequirementNotProven,
        &body("Clear"),
        &["let last: StaysZero"],
    );

    assert_unproven(DiagnosticKind::CheckingRequirementNotProven, &body("Reset"), &[]);
}

#[test]
fn a_value_that_ended_does_not_have_to_satisfy_its_type_any_more() {
    assert_unproven(
        DiagnosticKind::CheckingRequirementNotProven,
        r#"
            struct Zero
                requires(self.number.* == 0)
            {
                number: &mut u32;

                destruct() { self.number.* = 1; }
            }

            struct Nothing
                requires(self.number == 0)
            {
                mut number: u32;
            }

            func ended(pos mut value: u32)
                requires(value == 0)
            {
                let last: Zero = { number = &mut value };
            }

            func moved(pos value: Nothing, pos flag: bool)
            {
                let mut other: Nothing = { number = 0 };

                if flag { other = value; }

                need_zero(other.number);
            }

            func used_later(pos mut value: u32)
                requires(value == 0)
            {
                { let last: Zero = { number = &mut value }; }

                need_zero(value);
            }

            func changed_before_a_move(pos flag: bool) -> Nothing
            {
                let mut other: Nothing = { number = 0 };

                if flag { other.number = 1; }

                let next = other;

                return next;
            }
        "#,
        &["need_zero(value)", "next"],
    );
}
