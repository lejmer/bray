use crate::test_support::compilation;
use bray_diagnostics::{DiagnosticKind, DiagnosticLabelKind, SeverityKind};

const DECLARATIONS: &str = r#"
    trusted module app;

    using core.memory;

    struct Pair { mut first: u32; mut second: u32; }
    union Failure { Empty; }

    func above() -> u32 ensures(result > 5) { return 9; }
    func unknown() -> u32 { return 9; }
    func clear(pos value: &mut u32) ensures(value == 0) { value.* = 0; }

    trusted predicate admitted(value: u32);

    trusted func issue(pos value: u32) -> u32 ensures(trusted admitted(value = result)) { return value; }
"#;

/// Checks declarations and compares the postconditions that their bodies don't establish, each with the completions that
/// lack it, in source order.
fn assert_unproven(body: &str, expected: &[(&str, &[&str])]) {
    assert_unproven_as(DiagnosticKind::CheckingPostconditionNotProven, body, expected);
}

/// Does the same for trusted postconditions, which have an error of their own.
fn assert_unproven_trusted(body: &str, expected: &[(&str, &[&str])]) {
    assert_unproven_as(DiagnosticKind::CheckingTrustedObligationNotProven, body, expected);
}

fn assert_unproven_as(kind: DiagnosticKind, body: &str, expected: &[(&str, &[&str])]) {
    let source = format!("{DECLARATIONS}{body}");
    let application = compilation(&source);
    let diagnostics = application.check_diagnostics();

    let mut unproven = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            assert_eq!(diagnostic.kind(), kind, "{body}: {diagnostics:#?}");

            let completions = diagnostic
                .labels()
                .iter()
                .filter(|label| label.kind() == DiagnosticLabelKind::UnprovenContractCondition)
                .map(|label| {
                    application
                        .text_span(label.span())
                        .range()
                        .slice_str(&source)
                        .expect("a label names source")
                })
                .collect::<Vec<_>>();

            let range = application
                .text_span(diagnostic.primary_span().expect("the error names a clause"))
                .range();

            (
                range.start().bytes(),
                range.slice_str(&source).expect("the clause has source"),
                completions,
            )
        })
        .collect::<Vec<_>>();

    unproven.sort_unstable();

    let unproven = unproven
        .iter()
        .map(|(_, clause, completions)| (*clause, completions.as_slice()))
        .collect::<Vec<_>>();

    assert_eq!(unproven, expected, "{body}");
}

#[test]
fn every_completion_establishes_the_postconditions() {
    assert_unproven(
        r#"
            func kept(pos flag: bool, pos value: u32) -> u32
                requires(value > 5)
                ensures(result > 5, result != 0)
            {
                if flag { return value; }
                return above();
            }

            func lost(pos flag: bool, pos value: u32) -> u32
                ensures(result > 5, result == result)
            {
                if flag { return value; }
                if value > 5 { return value; }
                return unknown();
            }
        "#,
        &[("result > 5", &["return value", "return unknown()"])],
    );
}

#[test]
fn a_panic_is_not_a_completion() {
    assert_unproven(
        r#"
            func checked(pos value: u32) -> u32
                ensures(value > 5)
            {
                if value <= 5 { panic("too low"); }
                return value;
            }

            func never(pos value: u32)
                ensures(value > 5)
            {
                panic("never");
            }
        "#,
        &[],
    );
}

#[test]
fn a_group_promises_something_only_when_its_guard_held_at_entry() {
    assert_unproven(
        r#"
            func reset(pos value: &mut u32, pos limit: u32)
                when(value > limit) { ensures(value == 0) }
            {
                if value > limit { value.* = 0; }
            }

            func too_late(pos value: &mut u32, pos limit: u32)
                when(value > limit) { ensures(value == 0) }
            {
                value.* = limit;
            }

            func nested(pos first: bool, pos second: bool) -> u32
                when(first) { when(second) { ensures(result == 2) } ensures(result > 0) }
            {
                if first { if second { return 2; } return 1; }
                return 0;
            }
        "#,
        &[("value == 0", &["}"])],
    );
}

#[test]
fn a_borrowed_input_is_seen_as_the_body_leaves_it() {
    assert_unproven(
        r#"
            func store(pos pair: &mut Pair)
                ensures(pair.first == 3, pair.second == 4)
            {
                pair.first = 3;
                pair.second = 4;
                pair.second = 5;
            }

            func lent(pos value: &mut u32)
                ensures(value == 0)
            {
                clear(value);
            }

            func unseen(pos value: &mut u32)
                ensures(value == 0)
            {
                value.* = 1;
            }
        "#,
        &[("pair.second == 4", &["}"]), ("value == 0", &["}"])],
    );
}

#[test]
fn an_input_that_the_body_never_uses_keeps_its_requirements() {
    assert_unproven(
        r#"
            func bounded(pos low: u32, pos high: u32, pos other: u32) -> u32
                requires(low <= high)
                ensures(result <= high)
            {
                return low;
            }

            func unbounded(pos low: u32, pos high: u32, pos other: u32) -> u32
                requires(low <= high)
                ensures(result <= other)
            {
                return low;
            }
        "#,
        &[("result <= other", &["return low"])],
    );
}

#[test]
fn counters_keep_their_distance_when_related_branches_change_them() {
    for (body, promise) in [
        ("first += 1; second += 1;", "first == second"),
        ("first += 1; if value.* > 0 { second += 1; }", "second <= first"),
        (
            "if value.* > 0 { first += 1; } if value.* > 0 { second += 1; }",
            "first == second",
        ),
        (
            "if value.* > 0 { first += 1; } if value.* > 5 { second += 1; }",
            "second <= first",
        ),
        (
            "let is_large = value.* > 3; \
             if is_large { counts[0] += 1; } if value.* > 5 { first += 1; } if is_large { counts[1] += 1; }",
            "counts[0] == counts[1]",
        ),
    ] {
        assert_unproven(
            &format!(
                "func count(pos values: &[u8]) -> bool ensures(result)
                {{
                    let mut first: usize = 0;
                    let mut second: usize = 0;
                    let mut counts: [usize; 2] = [0; 2];

                    for value in values.* {{ {body} }}

                    return {promise};
                }}"
            ),
            &[],
        );
    }
}

#[test]
fn a_loop_with_many_counters_keeps_what_each_of_them_starts_with() {
    let branches = (0..8).fold(String::new(), |branches, index| {
        branches + &format!("if (left.* > 0) != (right.* > {index}) {{ counts[{index}] += 1; }}")
    });

    assert_unproven(
        &format!(
            "func count(pos values: &[i8]) -> i32 ensures(result >= 0)
            {{
                let mut counts: [i32; 8] = [0; 8];

                for left in values.* {{ for right in values.* {{ {branches} }} }}

                return counts[0];
            }}"
        ),
        &[],
    );
}

#[test]
fn loops_and_merges_keep_what_every_way_establishes() {
    assert_unproven(
        r#"
            func merged(pos flag: bool) -> u32
                ensures(result > 5)
            {
                let mut value: u32 = 6;
                if flag { value = above(); }
                return value;
            }

            func looped(pos count: u32) -> u32
                ensures(result == 0 || result > 5)
            {
                let mut value: u32 = 0;
                let mut round: u32 = 0;
                while round < count { round += 1; value = above(); }
                return value;
            }

            func counted(pos count: u32) -> u32
                ensures(result == count)
            {
                let mut round: u32 = 0;
                while round < count { round += 1; }
                return round;
            }
        "#,
        &[("result == count", &["return round"])],
    );
}

#[test]
fn a_returned_error_is_a_completion() {
    assert_unproven(
        r#"
            func fallible() -> Result<u32, Failure> { return Ok(1); }

            func forward() -> Result<u32, Failure>
                ensures(result matches Ok(_))
            {
                let value = try fallible();
                return Ok(value);
            }
        "#,
        &[("result matches Ok(_)", &["try fallible()"])],
    );
}

#[test]
fn a_lambda_establishes_its_own_postconditions() {
    assert_unproven(
        r#"
            func root()
            {
                let kept = lambda(pos value: u32) -> u32
                    requires(value > 5)
                    ensures(result > 5)
                {
                    return value;
                };

                let lost = lambda(pos value: u32, pos flag: bool) -> u32
                    ensures(result >= 0)
                    when(flag) { ensures(result > 5, result != 9) }
                {
                    if flag { return 7; }
                    return value;
                };

                let worse = lambda(pos value: u32, pos flag: bool) -> u32
                    ensures(result >= 0)
                    when(flag) { ensures(result > 5, result != 9) }
                {
                    if flag { return above(); }
                    return value;
                };
            }
        "#,
        &[("result != 9", &["return above()"])],
    );
}

#[test]
fn an_asynchronous_body_completes_where_it_publishes_its_result() {
    assert_unproven(
        r#"
            async func kept() -> u32 ensures(result > 5) { return above(); }

            async func lost() -> u32 ensures(result > 5) { return unknown(); }
        "#,
        &[("result > 5", &["return unknown()"])],
    );
}

#[test]
fn a_result_keeps_what_its_calculation_says() {
    assert_unproven(
        r#"
            func both(pos first: bool, pos second: bool) -> bool
                ensures(result == (first && second))
            {
                return first && second;
            }

            func guarded(pos value: u32) -> u32
                when(value < 100) { ensures(result == value + 2) }
            {
                return value + 2;
            }

            func tested_later(pos value: u32) -> u32
                ensures(result == value + 2 || result == 0)
            {
                let next = value + 2;
                if value > 100 { return 0; }
                return next;
            }

            func checked(pos value: u32) -> u32
                ensures(result == value + 2)
            {
                return value + 2;
            }
        "#,
        // The addition is checked, so a result that the body returns is exact.
        &[],
    );
}

#[test]
fn a_value_that_paths_meet_with_keeps_its_parts() {
    assert_unproven(
        r#"
            func nullable(pos flag: bool, pos value: u32) -> u32
                ensures(result < 10)
            {
                let mut digit: u32? = none;
                if flag { digit = value % 10; }
                match digit { case ?present { return present; } case none { return 0; } }
            }

            func caught(pos value: u32) -> u32
                ensures(result < 10)
            {
                let digit = catch { if value == 1 { panic("failed"); } yield value % 10; };
                match consume digit { case Ok(present) { return present; } case Error(_) { return 0; } }
            }

            func pair() -> (u32, u32) ensures(result.0 < 10) { return (7, 70); }

            func destructured() -> u32
                ensures(result < 10)
            {
                let (digit, _) = pair();
                return digit;
            }

            func wrong_part() -> u32
                ensures(result < 10)
            {
                let (_, other) = pair();
                return other;
            }
        "#,
        &[("result < 10", &["return other"])],
    );
}

#[test]
fn code_after_a_catch_keeps_what_held_before_it() {
    assert_unproven(
        r#"
            func stop(pos code: u32, pos at: u32) { if code == at { panic("stopped"); } }
            func pick(pos code: u32) -> u32 when(code == 3) { ensures(result == 1) } { return 1; }
            func change(pos value: &mut u32) { value.* = 7; }

            func kept(pos code: u32) -> u32
                ensures(result < 10)
            {
                let found = pick(code);
                _ = catch stop(code, 1);
                stop(code, 2);
                if code == 3 { return found; }
                return 0;
            }

            func changed() -> u32
                ensures(result == 5)
            {
                let mut value: u32 = 5;
                _ = catch change(&mut value);
                return value;
            }
        "#,
        &[("result == 5", &["return value"])],
    );
}

#[test]
fn a_write_through_an_address_changes_what_the_address_was_taken_of() {
    assert_unproven(
        r#"
            trusted func cleared(pos value: &mut u32)
                ensures(value == 0)
                uses(raw_memory, unchecked_init)
            {
                trusted core.memory.write<u32>(core.memory.address_of_mut<u32>(value), 0);
            }

            trusted func behind_a_reference(pos value: u32) -> u32
                ensures(result == 0)
                uses(raw_memory, unchecked_init)
            {
                let mut slot: u32 = value;
                let held: &mut u32 = &mut slot;
                trusted core.memory.write<u32>(core.memory.address_of_mut<u32>(held), 0);
                return slot;
            }

            trusted func overwritten(pos pair: &mut Pair)
                requires(pair.first == 3)
                ensures(pair.first == 3)
                uses(raw_memory, unchecked_init)
            {
                trusted core.memory.write<u32>(core.memory.address_of_mut<u32>(&mut pair.first), 4);
            }
        "#,
        &[("pair.first == 3", &["}"])],
    );
}

#[test]
fn a_predicate_about_a_built_value_speaks_of_its_parts() {
    assert_unproven(
        r#"
            predicate sorted(pair: Pair) = pair.first <= pair.second;

            func kept(pos low: u32, pos high: u32)
                requires(low <= high)
                ensures(sorted(pair = Pair { first = low, second = high }))
            {
            }

            func lost(pos low: u32, pos high: u32)
                ensures(sorted(pair = Pair { first = low, second = high }))
            {
            }
        "#,
        &[("sorted(pair = Pair { first = low, second = high })", &["}"])],
    );
}

#[test]
fn evidence_establishes_a_trusted_postcondition_at_every_completion() {
    assert_unproven_trusted(
        r#"
            func forwarded(pos value: u32) -> u32
                ensures(trusted admitted(value = result))
            {
                return issue(value);
            }

            func passed(pos value: u32) -> u32
                requires(trusted admitted(value = value))
                ensures(trusted admitted(value = result))
            {
                return value;
            }

            func merged(pos value: u32, pos flag: bool) -> u32
                ensures(trusted admitted(value = result))
            {
                let chosen = if flag { yield issue(value); } else { yield issue(3); };

                return chosen;
            }

            func half(pos value: u32, pos flag: bool) -> u32
                ensures(trusted admitted(value = result))
            {
                if flag { return issue(value); }
                return value;
            }

            func calculated(pos value: u32) -> u32
                ensures(trusted admitted(value = result))
            {
                return issue(value) & 7;
            }
        "#,
        &[
            ("trusted admitted(value = result)", &["return value"]),
            ("trusted admitted(value = result)", &["return issue(value) & 7"]),
        ],
    );
}

#[test]
fn a_group_promises_trusted_conditions_only_when_its_guard_held_at_entry() {
    assert_unproven_trusted(
        r#"
            func guarded(pos value: u32, pos flag: bool) -> u32
                when(flag) { ensures(trusted admitted(value = result)) }
            {
                if flag { return issue(value); }
                return value;
            }

            func swapped(pos value: u32, pos flag: bool) -> u32
                when(flag) { ensures(trusted admitted(value = result)) }
            {
                if flag { return value; }
                return issue(value);
            }
        "#,
        &[("trusted admitted(value = result)", &["return value"])],
    );
}

#[test]
fn the_author_of_a_trusted_declaration_vouches_for_its_trusted_postconditions() {
    assert_unproven_trusted(
        r#"
            trusted func assumed(pos value: u32) -> u32
                ensures(trusted admitted(value = result))
            {
                return value;
            }

            func made()
            {
                let good = lambda(pos input: u32) -> u32
                    ensures(trusted admitted(value = result))
                {
                    return issue(input);
                };

                let bad = lambda(pos input: u32) -> u32
                    ensures(trusted admitted(value = result))
                {
                    return input;
                };
            }
        "#,
        &[("admitted(value = result)", &["return input"])],
    );

    // Trust doesn't cover the ordinary promises.
    assert_unproven(
        r#"
            trusted func assumed(pos value: u32) -> u32
                ensures(result > 5, trusted admitted(value = result))
            {
                return value;
            }
        "#,
        &[("result > 5", &["return value"])],
    );
}

#[test]
fn a_recursive_call_keeps_what_the_declaration_promises() {
    assert_unproven_trusted(
        r#"
            func descend(pos value: u32) -> u32
                ensures(trusted admitted(value = result))
            {
                if value == 0 { return issue(value); }
                return descend(value - 1);
            }
        "#,
        &[],
    );
}

#[test]
fn a_nullable_copy_of_a_borrow_leads_to_the_same_owner() {
    assert_unproven_trusted(
        r#"
            struct Marker {}

            trusted predicate held(owner: &Marker);

            const func present(pos owner: &((&Marker)?)) -> &Marker
                requires(owner matches ?_)
                executes(pure, total)
            {
                return match owner
                {
                    case ?value { yield value; }
                    case none { panic("missing"); }
                };
            }

            func kept(pos owner: &Marker) -> (&Marker)?
                requires(trusted held(owner))
                ensures(result matches none || trusted held(owner = present(&result)))
            {
                let copy: (&Marker)? = owner;

                return copy;
            }

            func replaced(pos owner: &Marker, pos other: &Marker) -> (&Marker)?
                requires(trusted held(owner))
                ensures(result matches none || trusted held(owner = present(&result)))
            {
                let copy: (&Marker)? = other;

                return copy;
            }
        "#,
        &[(
            "result matches none || trusted held(owner = present(&result))",
            &["return copy"],
        )],
    );
}

#[test]
fn evidence_about_a_length_outlives_the_slice() {
    assert_unproven_trusted(
        r#"
            trusted predicate copied(count: usize);

            trusted func fill(pos values: &[u8])
                ensures(trusted copied(values.length()))
                executes(pure, total)
            {
            }

            func written(pos values: &mut [u8], pos other: &[u8], pos length: usize) -> bool
                ensures(!result || trusted copied(length))
            {
                if values.length() != length { return false; }
                if length > 0 { values[0] = 1; }

                fill(&values.*);

                return true;
            }

            func another(pos values: &mut [u8], pos other: &[u8], pos length: usize) -> bool
                ensures(!result || trusted copied(length))
            {
                if values.length() != length { return false; }

                fill(other);

                return true;
            }
        "#,
        &[("!result || trusted copied(length)", &["return true"])],
    );
}

#[test]
fn a_value_that_paths_meet_with_keeps_its_evidence_inside_another_value() {
    assert_unproven_trusted(
        r#"
            struct Marker {}

            struct Owner { marker: Marker; }

            struct Holder { slot: Slot; }

            union Slot
            {
                Open(pos owner: Owner);
                Closed(pos owner: Owner);
            }

            trusted predicate held(owner: &Marker);

            trusted func close(pos owner: Owner) -> Owner
                requires(trusted held(owner = &owner.marker))
                ensures(trusted held(owner = &result.marker))
            {
                return owner;
            }

            const func owner(pos slot: &Slot) -> &Owner
                executes(pure, total)
            {
                return match slot
                {
                    case Slot.Open(value) { yield &value; }
                    case Slot.Closed(value) { yield &value; }
                };
            }

            func closed(pos holder: Holder) -> Holder
                requires(trusted held(owner = &owner(&holder.slot).marker))
                ensures(trusted held(owner = &owner(&result.slot).marker))
            {
                let kept = match consume holder.slot
                {
                    case Slot.Open(value) { yield trusted close(value); }
                    case Slot.Closed(value) { yield value; }
                };

                return { slot = Slot.Closed(kept) };
            }

            func fabricated(pos holder: Holder) -> Holder
                requires(trusted held(owner = &owner(&holder.slot).marker))
                ensures(trusted held(owner = &owner(&result.slot).marker))
            {
                let kept = match consume holder.slot
                {
                    case Slot.Open(value) { yield trusted close(value); }
                    case Slot.Closed(_) { yield { marker = Marker {} }; }
                };

                return { slot = Slot.Closed(kept) };
            }
        "#,
        &[(
            "trusted held(owner = &owner(&result.slot).marker)",
            &["return { slot = Slot.Closed(kept) }"],
        )],
    );
}

#[test]
fn an_implementation_member_promises_what_its_trait_member_promises() {
    assert_unproven(
        r#"
            trait Source
            {
                func next() -> u32 ensures(result > 5);
            }

            struct Seven {}

            impl Seven(Source)
            {
                func next() -> u32 { return 7; }
            }

            struct Three {}

            impl Three(Source)
            {
                func next() -> u32 { return 3; }
            }

            func through<T>(pos source: &T) -> u32 with(T: Source) ensures(result > 5) { return source.next(); }
        "#,
        &[("func next() -> u32 { return 3; }", &["return 3"])],
    );
}

#[test]
fn an_implementation_member_can_promise_more_than_its_trait_member() {
    assert_unproven(
        r#"
            trait Source
            {
                func next() -> u32 ensures(result > 5);
            }

            struct Nine {}

            impl Nine(Source)
            {
                func next() -> u32 ensures(result == 9) { return 9; }
            }

            struct Eight {}

            impl Eight(Source)
            {
                func next() -> u32 ensures(result == 9) { return 8; }
            }

            func known(pos source: &Nine) -> u32 ensures(result == 9, result > 5) { return source.next(); }
        "#,
        &[("result == 9", &["return 8"])],
    );
}

#[test]
fn a_variable_counts_as_the_operation_whose_result_it_has() {
    assert_unproven(
        r#"
            func in_steps(pos value: u32) -> u32 ensures(result < 49) {
                let first = value % 5;
                let second = first * 2;
                let third = second * 3;
                let fourth = third * 2;

                return fourth;
            }

            func on_each_path(pos value: u32, pos doubles: bool) -> u32 ensures(result < 25) {
                let first = value % 5;
                let mut second = first;

                if doubles { second = first * 2; }

                let third = second * 3;

                return third;
            }

            func too_low(pos value: u32) -> u32 ensures(result < 48) {
                let first = value % 5;
                let second = first * 2;
                let third = second * 3;
                let fourth = third * 2;

                return fourth;
            }
        "#,
        &[("result < 48", &["return fourth"])],
    );
}
