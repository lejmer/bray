use crate::test_support::compilation;
use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind, SeverityKind};
use bray_messages::DiagnosticRenderer;

const DECLARATIONS: &str = r#"
    module app;

    struct Pair { mut first: u32; mut second: u32; }
    union Shape { Circle; Square; Triangle; }

    func high(pos value: u32) requires(value > 5) {}
    func equal(pos left: u32, pos right: u32) requires(left == right) {}
    func ends_or_high(pos value: u32) requires(value == 0 || value > 5) {}
    func is_square(pos shape: &Shape) requires(shape matches .Square) {}
"#;

/// Checks a body and compares the calls whose requirements it doesn't establish, in source order.
fn assert_unproven(body: &str, expected: &[&str]) {
    assert_eq!(unproven_calls(&format!("{DECLARATIONS}{body}"), &[]), expected, "{body}");
}

/// Returns the calls in a source whose requirements it doesn't establish, in source order. It has no errors besides them
/// and the ones that `others` lists.
pub(crate) fn unproven_calls(source: &str, others: &[DiagnosticKind]) -> Vec<String> {
    let application = compilation(source);
    let diagnostics = application.check_diagnostics();

    let mut unproven = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error && !others.contains(&diagnostic.kind()))
        .map(|diagnostic| {
            assert_eq!(
                diagnostic.kind(),
                DiagnosticKind::CheckingRequirementNotProven,
                "{source}: {diagnostics:#?}"
            );

            let range = application
                .text_span(diagnostic.primary_span().expect("the error names a call"))
                .range();

            (range.start().bytes(), range.end().bytes())
        })
        .collect::<Vec<_>>();

    unproven.sort_unstable();

    unproven
        .into_iter()
        .map(|(start, end)| source[start as usize..end as usize].to_owned())
        .collect()
}

#[test]
fn a_write_changes_only_the_part_it_reaches() {
    assert_unproven(
        r#"
            func fields(pos pair: &mut Pair, pos other: &mut Pair)
                requires(pair.second > 5)
            {
                pair.first = 9;
                other.first = 1;
                high(pair.first);
                high(pair.second);
                high(other.first);
            }

            func elements()
            {
                let mut values: [u32; 2] = [6, 0];
                values[1] = 9;
                high(values[0]);
                high(values[1]);
                values[0] = 1;
                high(values[0]);
            }
        "#,
        &["high(other.first)", "high(values[0])"],
    );
}

#[test]
fn an_assignment_evaluates_the_call_that_returns_its_destination() {
    assert_unproven(
        r#"
            func first(pos pair: &mut Pair) -> &mut u32 { return &mut pair.first; }

            func assigned(pos pair: &mut Pair) requires(pair.first > 5) { first(pair).* = 1; high(pair.first); }
            func added(pos other: &mut Pair) requires(other.first > 5) { first(other).* += 1; high(other.first); }
        "#,
        &["high(pair.first)", "high(other.first)"],
    );
}

#[test]
fn a_write_that_may_reach_several_places_leaves_none_of_them_known() {
    assert_unproven(
        r#"
            func element(pos index: usize)
            {
                let mut values: [u32; 2] = [6, 7];
                high(values[0]);
                if index < 2 { values[index] = 0; }
                high(values[1]);
            }

            func choose(pos left: &mut Pair, pos right: &mut Pair) -> &mut Pair { return right; }

            func behind_one_of_two_references()
            {
                let mut left: Pair = { first = 6, second = 6 };
                let mut right: Pair = { first = 6, second = 6 };
                let chosen: &mut Pair = choose(&mut left, &mut right);
                chosen.first = 8;
                high(chosen.first);
                high(left.first);
            }
        "#,
        &["high(values[1])", "high(left.first)"],
    );
}

#[test]
fn a_joined_value_keeps_what_holds_on_every_path() {
    assert_unproven(
        r#"
            func both(pos flag: bool, pos left: u32, pos right: u32)
                requires(left > 5, right > 5)
            {
                let mut value: u32 = left;
                let mut copy: u32 = left;
                if flag { value = right; copy = right; }
                high(value);
                equal(value, copy);
            }

            func one(pos flag: bool, pos left: u32, pos right: u32)
                requires(left > 5)
            {
                let mut value: u32 = left;
                let mut copy: u32 = left;
                if flag { value = right; }
                high(value);
                equal(value, copy);
            }

            func fields(pos flag: bool, pos left: Pair, pos right: Pair)
                requires(left.first > 5, left.second > 5, right.first > 5)
            {
                let mut pair = left;
                if flag { pair = right; }
                high(pair.first);
                high(pair.second);
            }
        "#,
        &["high(value)", "equal(value, copy)", "high(pair.second)"],
    );
}

#[test]
fn a_joined_borrow_keeps_what_holds_behind_it_on_every_path() {
    assert_unproven(
        r#"
            func high_behind(pos value: &u32) requires(value > 5) {}

            func both(pos flag: bool, pos left: u32, pos right: &u32)
                requires(left > 5, right > 5)
            {
                let chosen = if flag { yield &left; } else { yield right; };

                high_behind(chosen);
            }

            func one(pos flag: bool, pos left: u32, pos right: &u32)
                requires(left > 5)
            {
                let joined = if flag { yield &left; } else { yield right; };

                high_behind(joined);
            }
        "#,
        &["high_behind(joined)"],
    );
}

#[test]
fn a_loop_keeps_what_holds_at_its_start_and_after_every_round() {
    assert_unproven(
        r#"
            func kept(pos flag: bool, pos start: u32, pos next: u32)
                requires(start == 0 || start > 5, next == 0 || next > 5)
            {
                let mut value: u32 = start;
                let mut index: u8 = 0;
                while index < 3 { if flag { value = next; } index += 1; }
                ends_or_high(value);
            }

            func in_step(pos count: u32, pos flag: bool)
            {
                let mut round: u32 = 0;
                let mut left: u32 = 0;
                let mut right: u32 = 0;
                while round < count
                {
                    round += 1;
                    if flag && left < 100 && right < 100 { left += 2; right += 2; }
                }
                equal(left, right);
            }

            func lost(pos count: u32, pos flag: bool)
            {
                let mut round: u32 = 0;
                let mut changes: u32 = 0;
                while round < count { round += 1; if flag { changes += 1; } }
                equal(round, changes);
            }

            func lost_after_the_first_round(pos count: u32)
            {
                let mut round: u32 = 0;
                let mut value: u32 = 9;
                while round < count { round += 1; high(value); value = 1; }
            }
        "#,
        &["equal(round, changes)", "high(value)"],
    );
}

#[test]
fn a_value_has_the_last_variant_that_is_left() {
    assert_unproven(
        r#"
            func one_left(pos shape: Shape)
            {
                if let Shape.Circle = &shape { return; }
                if let Shape.Triangle = &shape { return; }
                is_square(&shape);
            }

            func two_left(pos shape: Shape)
            {
                if let Shape.Circle = &shape { return; }
                is_square(&shape);
            }
        "#,
        &["is_square(&shape)"],
    );
}

#[test]
fn a_call_that_no_execution_reaches_needs_no_proof() {
    assert_unproven(
        r#"
            func caller(pos flag: bool)
            {
                let mut left: u32 = 20;
                let mut right: u32 = 20;
                if flag { left = 1; right = 1; }
                if left < 5 { if right >= 5 { high(0); } }
                if left >= 5 { if right >= 5 { high(1); } }
            }
        "#,
        &["high(1)"],
    );
}

#[test]
fn a_condition_about_what_a_shared_borrow_reaches_stays_true_while_other_code_runs() {
    assert_unproven(
        r#"
            trait Surface
            {
                const func size() -> u32 executes(pure, total);
                func draw();
                func count() -> u32 ensures(result == self.size());
                mut func resize();
            }

            struct Holder<T> { inner: &T; }

            func shown(pos value: &view Surface) requires(value.size() > 5)
            {
                let other = value;

                other.draw();
                high(value.size());
                high(other.count());
            }

            func generic<T>(pos holder: &Holder<T>) with(T: Surface) requires(holder.inner.size() > 5)
            {
                holder.inner.draw();
                high(holder.inner.size());
                high(holder.inner.count());
            }

            func changed(pos value: &mut view Surface) requires(value.size() > 5)
            {
                value.resize();
                high((value.size()));
            }
        "#,
        &["high((value.size()))"],
    );
}

#[test]
fn a_loop_keeps_how_its_integers_compare_to_their_first_values_and_to_each_other() {
    assert_unproven(
        r#"
            func at_most(pos value: u32, pos limit: u32) requires(value <= limit) {}

            func only_grows(pos start: u32)
            {
                let mut value = start;

                while value < 100 { value += 3; }

                at_most(start, value);
                at_most(value, start);
            }

            func counts_some(pos flags: &[bool]) -> usize ensures(result <= flags.length())
            {
                let mut count: usize = 0;
                let mut index: usize = 0;

                while index < flags.length()
                {
                    if flags[index] { count += 1; }

                    index += 1;
                }

                return count;
            }

            func one_behind(pos values: &[u32]) requires(values.length() > 1)
            {
                let mut before: usize = 0;
                let mut index: usize = 1;

                while index < values.length()
                {
                    let last = values[before];

                    before += 1;
                    index += 1;
                }
            }

            func drifts(pos count: u32)
            {
                let mut left: u32 = 0;
                let mut right: u32 = 0;

                while left < count
                {
                    at_most(right, left);

                    left += 1;
                    right += 2;
                }
            }
        "#,
        &["at_most(value, start)", "at_most(right, left)"],
    );
}

#[test]
fn a_loop_keeps_what_its_calls_promise_about_the_fields_that_they_change() {
    assert_unproven(
        r#"
            struct Store { mut count: usize; mut capacity: usize; }

            func empty(pos capacity: usize) -> Store ensures(result.count == 0, result.capacity == capacity)
            {
                return { count = 0, capacity = capacity };
            }

            func push(pos store: &mut Store)
                requires(store.count < store.capacity)
                ensures(store.count == old.store.count + 1, store.capacity == old.store.capacity)
            {
                store.count += 1;
            }

            func fills(pos size: usize)
            {
                let mut store = empty(size);

                while store.count < size { push(&mut store); }
            }

            func fills_borrowed(pos store: &mut Store, pos flags: &[bool])
                requires(store.count == 0, store.capacity == flags.length())
            {
                let mut index: usize = 0;

                while index < flags.length()
                {
                    if flags[index] { push(store); }

                    index += 1;
                }
            }

            func overfills(pos size: usize)
            {
                let mut full = empty(size);
                let mut index: usize = 0;

                while index <= size
                {
                    push(&mut full);
                    index += 1;
                }
            }

            func fills_too_fast(pos size: usize)
            {
                let mut fast = empty(size);
                let mut index: usize = 0;

                while index < size
                {
                    if fast.count < fast.capacity { push(&mut fast); }

                    push(&mut fast);
                    index += 1;
                }
            }
        "#,
        &["push(&mut full)", "push(&mut fast)"],
    );
}

#[test]
fn only_what_a_declaration_says_is_known_after_a_call() {
    assert_unproven(
        r#"
            func promised() -> u32 ensures(result > 5) { return 9; }
            func silent() -> u32 { return 9; }
            func is_high(pos value: u32) -> bool ensures(!result || value > 5) { return value > 5; }

            func caller(pos value: u32)
            {
                high(promised());
                high(silent());
                if is_high(value) { high(value); }
            }
        "#,
        &["high(silent())"],
    );
}

#[test]
fn a_default_value_can_change_what_an_earlier_argument_reaches() {
    assert_unproven(
        r#"
            func replace(pos pair: &mut Pair) -> u32 { pair.first = 1; return 0; }
            func changing(pos pair: &mut Pair, old: u32 = replace(pair)) requires(pair.first > 5) {}
            func reading(pos pair: &mut Pair, old: u32 = pair.first) requires(pair.first > 5) {}

            func caller(pos pair: &mut Pair) requires(pair.first > 5)
            {
                reading(pair, old = 1);
                changing(pair);
            }

            func explicit(pos pair: &mut Pair) requires(pair.first > 5) { changing(pair, old = 1); }
            func unchanged(pos pair: &mut Pair) requires(pair.first > 5) { reading(pair); }
        "#,
        &["changing(pair)"],
    );
}

#[test]
fn a_condition_holds_behind_every_reference_on_the_way() {
    assert_unproven(
        r#"
            struct Viewer { mut pair: &Pair; mut count: u32; }
            struct Editor { pair: &mut Pair; count: u32; }

            func change(pos pair: &mut Pair) {}

            func reads(pos outer: &Viewer) requires(outer.pair.first > 5) { high(outer.pair.first); }

            func writes_beside(pos outer: &mut Viewer) requires(outer.pair.first > 5)
            {
                outer.count = 1;
                high(outer.pair.first);
            }

            func changes(pos outer: &mut Editor) requires(outer.pair.first > 5)
            {
                high(outer.pair.first);
                outer.pair.first = 1;
                high((outer.pair.first));
            }

            func changes_beside(pos outer: &mut Editor) requires(outer.pair.first > 5)
            {
                outer.pair.second = 1;
                high(outer.pair.first);
            }

            func changes_a_local()
            {
                let mut pair: Pair = { first = 9, second = 9 };

                {
                    let mut editor: Editor = { pair = &mut pair, count = 9 };
                    let outer = &mut editor;

                    outer.pair.first = 1;
                }

                high(pair.first);
            }

            func passes_on(pos outer: &mut Editor) requires(outer.pair.second > 5)
            {
                change(outer.pair);
                high(outer.pair.second);
            }
        "#,
        &[
            "high((outer.pair.first))",
            "high(pair.first)",
            "high(outer.pair.second)",
        ],
    );
}

#[test]
fn an_implementation_member_asks_no_more_than_its_trait_member() {
    let source = r#"
        module app;

        trait Source
        {
            func take(pos value: u32) -> u32 requires(value > 5);
        }

        struct Restating {}

        impl Restating(Source)
        {
            func take(pos value: u32) -> u32 requires(value > 5) { return value; }
        }

        struct Weaker {}

        impl Weaker(Source)
        {
            func take(pos value: u32) -> u32 requires(value > 0) { return value; }
        }

        struct Silent {}

        impl Silent(Source)
        {
            func take(pos value: u32) -> u32 { return value; }
        }

        struct Asserting {}

        impl Asserting(Source)
        {
            func take(pos value: u32) -> u32 requires(assert(value > 9)) { return value; }
        }

        trait Sink
        {
            func put(pos value: u32);
        }

        struct WithinType {}

        impl WithinType(Sink)
        {
            func put(pos value: u32) requires(value >= 0, value <= 4294967295) {}
        }

        struct BeyondType {}

        impl BeyondType(Sink)
        {
            func put(pos value: u32) requires(value >= 1) {}
        }

        struct Stricter {}

        impl Stricter(Source)
        {
            func take(pos value: u32) -> u32 requires(value > 9) { return value; }
        }

        func through<T>(pos source: &T) -> u32 with(T: Source) { return source.take(6); }
        func silent(pos source: &Silent) -> u32 { return source.take(3); }
    "#;

    let compilation = compilation(source);

    let errors = compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let span = compilation
                .text_span(diagnostic.primary_span().expect("an error has a source"))
                .range();

            let notes = diagnostic.notes().iter().map(|note| note.kind()).collect::<Vec<_>>();

            (
                diagnostic.kind(),
                span.slice_str(source).expect("an error lies in the source"),
                notes,
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(
        errors,
        [
            (
                DiagnosticKind::CheckingIncompatibleTraitFulfillment,
                "func put(pos value: u32) requires(value >= 1) {}",
                vec![DiagnosticNoteKind::FollowTraitRequirement]
            ),
            (
                DiagnosticKind::CheckingIncompatibleTraitFulfillment,
                "func take(pos value: u32) -> u32 requires(value > 9) { return value; }",
                vec![DiagnosticNoteKind::FollowTraitRequirement]
            ),
            (
                DiagnosticKind::CheckingRequirementNotProven,
                "source.take(3)",
                vec![DiagnosticNoteKind::RequirementEvidenceRequired]
            ),
        ]
    );
}

#[test]
fn an_operator_implementation_can_assert_what_its_trait_member_does_not_require() {
    let source = r#"
        module app;

        struct Scale
        {
            factor: r64;
        }

        struct Vector
        {
            x: r64;
        }

        impl Vector(Divide<Scale>)
        {
            type Output = Vector;

            func divide(pos rhs: &Scale) -> Vector requires(assert(rhs.factor != 0.0))
            {
                return { x = self.x / rhs.factor };
            }
        }

        func halve(pos vector: Vector) -> Vector
        {
            let half: Scale = { factor = 2.0 };

            return vector / half;
        }
    "#;

    let compilation = compilation(source);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn an_unproven_requirement_names_a_borrowed_argument_by_its_place() {
    let source = format!(
        "{DECLARATIONS}{}",
        r#"
            func check(pos pair: &Pair) requires(pair.first > 5) {}
            func change(pos pair: &mut Pair) requires(pair.first > 5) {}
            func whole(pos value: &u32) requires(value.* > 5) {}

            func shared() { let pair = Pair { first = 1, second = 2 }; check(&pair); }
            func mutable() { let mut pair = Pair { first = 1, second = 2 }; change(&mut pair); }
            func target() { let value: u32 = 1; whole(&value); }
            func passed(pair: &Pair) { check(pair); }
        "#
    );

    let messages = compilation(&source)
        .check_diagnostics()
        .iter()
        .map(|diagnostic| DiagnosticRenderer::english().render(diagnostic).message().to_owned())
        .collect::<Vec<_>>();

    assert_eq!(
        messages,
        [
            "cannot establish call requirement `(pair.first > 5)`",
            "cannot establish call requirement `(pair.first > 5)`",
            "cannot establish call requirement `(value > 5)`",
            "cannot establish call requirement `(pair.first > 5)`",
        ]
    );
}

#[test]
fn awaiting_a_call_checks_what_it_requires_of_the_thread() {
    let source = r#"
        module app;

        async func pause() {}

        async func pinned()
            requires(same_thread_execution())
        {
            await pause();
        }

        async func awaits()
        {
            await pinned();
        }

        async func starts()
        {
            let task = pinned().start();
        }
    "#;

    let application = compilation(source);
    let diagnostics = application.check_diagnostics();

    let errors = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let range = application
                .text_span(diagnostic.primary_span().expect("the error names a call"))
                .range();

            (
                diagnostic.kind(),
                &source[range.start().bytes() as usize..range.end().bytes() as usize],
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(
        errors,
        [(DiagnosticKind::CheckingExecutionRequirementNotProven, "pinned()")],
        "{diagnostics:#?}"
    );
}
