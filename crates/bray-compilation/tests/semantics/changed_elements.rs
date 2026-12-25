use bray_diagnostics::DiagnosticKind;

use crate::support::fixtures::source_errors;

const DECLARATIONS: &str = r#"
trusted module app;

struct Span requires(self.start <= self.end) { mut start: u32; mut end: u32; }
struct Pair { mut left: Span; mut right: Span; }
struct Owner requires(self.count <= 4) { mut count: u32; mut spans: [Span; 4]; }
struct Marker { mut value: u32; }

trusted predicate live(owner: &Marker);

trusted func need(pos marker: &Marker) requires(trusted live(owner = marker)) {}
trusted func mark(pos marker: &Marker) ensures(trusted live(owner = marker)) {}
trusted func renew(pos marker: &mut Marker) ensures(trusted live(owner = &marker.*)) {}

func positive(pos value: u32) requires(value > 0) {}
func look(pos span: &Span) {}
func look_at_all(pos spans: &[Span]) {}
func set(pos marker: &mut Marker) {}
func change(pos value: &mut u32) {}
"#;

/// Checks functions whose only errors are conditions that they don't establish, each named by the source at the error.
fn assert_unproven(functions: &str, kind: DiagnosticKind, expected: &[&str]) {
    let expected = expected.iter().map(|text| (kind, (*text).to_owned())).collect::<Vec<_>>();

    assert_eq!(source_errors(&format!("{DECLARATIONS}{functions}")), expected, "{functions}");
}

#[test]
fn a_write_at_an_index_changes_only_the_element_with_that_index() {
    assert_unproven(
        r#"
            func unchanged(pos xs: &mut [u32], index: usize, other: usize)
                requires(index < xs.length(), other < xs.length())
            {
                xs[index] = 5;

                positive(xs[index]);

                if other == index { positive(xs[other]); }
            }

            func apart(pos xs: &mut [u32], index: usize, other: usize)
                requires(index < xs.length(), other < xs.length(), index != other)
            {
                if xs[other] > 0 { xs[index] = 0; positive(xs[other]); }
            }

            func first(pos xs: &mut [u32], index: usize) requires(index < xs.length())
            {
                if xs[0] > 0 && index > 0 { xs[index] = 0; positive(xs[0]); }
            }

            func maybe_first(pos xs: &mut [u32], index: usize) requires(index < xs.length())
            {
                if xs[0] > 0 { xs[index] = 0; positive(xs[0]); }
            }

            func after_first(pos xs: &mut [u32], index: usize) requires(index < xs.length())
            {
                if xs[index] > 0 { xs[0] = 7; positive(xs[index]); }
            }

            func in_a_row(pos rows: &mut [[u32; 3]], index: usize, column: usize)
                requires(index < rows.length(), column < 3)
            {
                rows[index][column] = 5;

                positive(rows[index][column]);
                positive(rows[index][0]);
            }

            func local(index: usize) requires(index < 2)
            {
                let mut xs: [u32; 2] = [1, 2];

                xs[index] = 5;

                positive(xs[0]);
                positive(xs[index]);

                xs[index] = 0;

                positive(xs[1]);
            }

            func moving(pos xs: &mut [u32], start: usize) requires(start < xs.length(), xs.length() > 1)
            {
                let mut index: usize = start;

                xs[index] = 5;
                index = 1;

                positive(xs[start]);
                positive(xs[index]);
            }

            func rounds(pos xs: &mut [u32])
            {
                let mut index: usize = 0;

                while index < xs.length()
                {
                    xs[index] = 5;
                    positive(xs[index]);
                    index += 1;
                    if index < xs.length() { positive(xs[index]); }
                }
            }
        "#,
        DiagnosticKind::CheckingRequirementNotProven,
        &[
            "positive(xs[0])",
            "positive(rows[index][0])",
            "positive(xs[1])",
            "positive(xs[index])",
            "positive(xs[index])",
        ],
    );
}

#[test]
fn a_write_after_a_loop_changes_what_the_loop_established() {
    assert_unproven(
        r#"
            func other_element(pos xs: &mut [u32])
                requires(xs.length() > 2)
            {
                let mut index: usize = 0;
                xs[index] = 5;

                while index < 1 { index += 1; xs[index] = 5; }

                xs[2] = 0;
                positive(xs[index]);
            }

            func same_element(pos xs: &mut [u32])
                requires(xs.length() > 2)
            {
                let mut index: usize = 0;
                xs[index] = 5;

                while index < 1 { index += 1; xs[index] = 5; }

                xs[1] = 0;
                positive(xs[index]);
            }
        "#,
        DiagnosticKind::CheckingRequirementNotProven,
        &["positive(xs[index])"],
    );
}

#[test]
fn a_write_through_a_borrow_of_an_element_changes_only_that_element() {
    assert_unproven(
        r#"
            func lent(pos xs: &mut [u32], index: usize, other: usize)
                requires(index < xs.length(), other < xs.length(), index != other)
            {
                if xs[other] > 0 { change(&mut xs[index]); positive(xs[other]); }
            }

            func kept(pos xs: &mut [u32], index: usize, other: usize)
                requires(index < xs.length(), other < xs.length(), index != other)
            {
                if xs[other] > 0
                {
                    let slot = &mut xs[index];

                    slot.* = 0;
                    change(slot);
                    positive(xs[other]);
                }
            }

            func maybe_same(pos xs: &mut [u32], index: usize, other: usize)
                requires(index < xs.length(), other < xs.length())
            {
                if xs[other] > 0 { change(&mut xs[index]); positive(xs[other]); }
            }
        "#,
        DiagnosticKind::CheckingRequirementNotProven,
        &["positive(xs[other])"],
    );
}

const FILLS: &str = r#"
    struct Cell { mut value: u32; }

    func fill(pos cell: &mut Cell) writes(cell) ensures(cell.value > 0) { cell.value = 1; }
    func raise(pos value: &mut u32) ensures(value.* > 0) { value.* = 1; }
    func filled(pos cell: &Cell) requires(cell.value > 0) {}
"#;

#[test]
fn a_call_that_borrows_an_element_promises_something_about_that_element() {
    for body in [
        "func f(pos xs: &mut [Cell; 3], i: usize) requires(i < 3) { fill(&mut xs[i]); positive(xs[i].value); }",
        "func f(pos xs: &mut [Cell; 3], i: usize) requires(i < 3) { fill(&mut xs[i]); filled(&xs[i]); }",
        "func f(pos xs: &mut [Cell], i: usize) requires(i < xs.length()) { fill(&mut xs[i]); positive(xs[i].value); }",
        "func f(pos xs: &mut [u32; 3], i: usize) requires(i < 3) { raise(&mut xs[i]); positive(xs[i]); }",
        "func f(i: usize) requires(i < 3) { let mut xs: [u32; 3] = [0, 0, 0]; raise(&mut xs[i]); positive(xs[i]); }",
        "func f(pos xs: &mut [u32; 3], i: usize) requires(i < 3) { let x = &mut xs[i]; raise(x); positive(xs[i]); }",
        r#"
            func f(pos xs: &mut [Cell; 3], i: usize, j: usize)
                requires(i < 3, j < 3, i != j)
            {
                fill(&mut xs[i]);
                xs[j].value = 0;
                positive(xs[i].value);
            }
        "#,
    ] {
        assert_unproven(&format!("{FILLS}{body}"), DiagnosticKind::CheckingRequirementNotProven, &[]);
    }
}

#[test]
fn a_promise_about_one_element_says_nothing_about_another() {
    for body in [
        "fill(&mut xs[i]); positive(xs[j].value);",
        "fill(&mut xs[i]); xs[j].value = 0; positive(xs[i].value);",
        "let mut k = i; fill(&mut xs[k]); k = j; positive(xs[k].value);",
        "let mut cell = &mut xs[i]; fill(cell); cell = &mut xs[j]; cell.value = 0; positive(xs[i].value);",
        "let mut k: usize = 0; while k < 3 { if k > 0 { positive(xs[k].value); } fill(&mut xs[k]); k += 1; }",
    ] {
        let function =
            format!("{FILLS}func f(pos xs: &mut [Cell; 3], i: usize, j: usize) requires(i < 3, j < 3) {{ {body} }}");

        let start = body.find("positive").expect("each body asks for a positive value");
        let length = body[start..].find(';').expect("a call ends");

        assert_unproven(
            &function,
            DiagnosticKind::CheckingRequirementNotProven,
            &[&body[start..start + length]],
        );
    }
}

/// The borrow still reaches the element that it was made for, whatever the variable of the index says later.
#[test]
fn an_index_that_changes_after_the_borrow_does_not_say_what_the_borrow_reaches() {
    assert_unproven(
        r#"
            func reassigned(pos xs: &mut [u32], index: usize, other: usize)
                requires(index < xs.length(), other < xs.length(), index != other)
            {
                if xs[index] > 0
                {
                    let mut place: usize = index;
                    let slot = &mut xs[place];

                    place = other;
                    slot.* = 0;
                    positive(xs[index]);
                }
            }

            func parameter(pos xs: &mut [u32], mut place: usize, index: usize, other: usize)
                requires(index < xs.length(), other < xs.length(), index != other, place == index)
            {
                if xs[index] > 0
                {
                    let slot = &mut xs[place];

                    place = other;
                    slot.* = 0;
                    positive(xs[index]);
                }
            }
        "#,
        DiagnosticKind::CheckingRequirementNotProven,
        &["positive(xs[index])", "positive(xs[index])"],
    );

    // The borrow of an earlier round is still in use.
    assert_unproven(
        r#"
            func last_round(pos xs: &mut [u32; 4], pos other: &mut u32)
            {
                let mut slot: &mut u32 = &mut other.*;
                let mut round: usize = 0;

                while round < 4
                {
                    let place = round;

                    if xs[0] > 0 { change(slot); }

                    slot = &mut xs[place];
                    round += 1;
                }
            }
        "#,
        DiagnosticKind::CheckingConflictingBorrow,
        &["xs[0]"],
    );
}

#[test]
fn a_reference_stored_at_an_index_leads_to_what_it_borrows() {
    assert_unproven(
        r#"
            func replaced(index: usize) requires(index < 2)
            {
                let mut left: u32 = 1;
                let mut middle: u32 = 2;
                let mut right: u32 = 3;
                let mut held: [&mut u32; 2] = [&mut left, &mut middle];

                held[index] = &mut right;
                held[0].* = 0;

                positive(right);
            }

            func still_held(index: usize) requires(index < 2)
            {
                let mut left: u32 = 1;
                let mut middle: u32 = 2;
                let mut right: u32 = 3;
                let mut held: [&mut u32; 2] = [&mut left, &mut middle];

                held[index] = &mut right;
                held[0].* = 0;

                positive(left);
            }
        "#,
        DiagnosticKind::CheckingRequirementNotProven,
        &["positive(right)", "positive(left)"],
    );
}

#[test]
fn an_element_at_an_index_can_break_its_requirements_between_two_writes() {
    assert_unproven(
        r#"
            func both(pos xs: &mut [Span], index: usize) requires(index < xs.length())
            {
                xs[index].end = 0;
                xs[index].start = 0;
                look(&xs[index]);
            }

            func in_a_row(pos rows: &mut [[Span; 3]], index: usize, column: usize)
                requires(index < rows.length(), column < 3)
            {
                rows[index][column].end = 0;
                rows[index][column].start = 0;
            }

            func inside(pos owner: &mut Owner)
            {
                let mut index: usize = 0;

                while index < 4
                {
                    owner.spans[index].end = 0;
                    owner.spans[index].start = 0;
                    index += 1;
                }

                owner.count = 4;
            }

            func part(pos xs: &mut [Pair], index: usize) requires(index < xs.length())
            {
                xs[index].left.end = 0;
                xs[index].left.start = 0;
                look(&xs[0].left);
            }

            func local(index: usize) requires(index < 2)
            {
                let mut xs: [Span; 2] = [{ start = 1, end = 2 }, { start = 1, end = 2 }];

                xs[index].end = 0;
                xs[index].start = 0;
                look(&xs[1]);
            }

            func replaced(pos xs: &mut [Span], index: usize, whole: Span) requires(index < xs.length())
            {
                xs[index].start = 9;
                xs[index] = whole;
            }
        "#,
        DiagnosticKind::CheckingRequirementNotProven,
        &[],
    );
}

#[test]
fn an_element_that_stays_broken_or_may_be_used_is_an_error() {
    assert_unproven(
        r#"
            func one(pos xs: &mut [Span], index: usize) requires(index < xs.length()) { xs[index].end = 0; }

            func two(pos xs: &mut [Span], index: usize, other: usize)
                requires(index < xs.length(), other < xs.length())
            {
                xs[index].start = 0;
                xs[other].end = 0;
            }

            func constant_after(pos xs: &mut [Span; 4], index: usize) requires(index < 4)
            {
                xs[index].end = 0;
                xs[2].start = 0;
            }

            func constant_before(pos xs: &mut [Span; 4], index: usize) requires(index < 4)
            {
                xs[1].end = 0;
                xs[index].start = 0;
            }

            func moving(pos xs: &mut [Span], start: usize) requires(start < xs.length())
            {
                let mut index: usize = start;

                xs[index].end = 0;
                index = 0;
                xs[index].start = 1;
            }

            func used_first(pos xs: &mut [Span], index: usize) requires(index < xs.length())
            {
                xs[index].end = 0;
                look(&xs[0]);
                xs[index].start = 0;
            }

            func used_other(pos xs: &mut [Span], index: usize, other: usize)
                requires(index < xs.length(), other < xs.length())
            {
                xs[index].end = 0;
                look(&xs[other]);
                xs[index].start = 0;
            }

            func used_whole(pos xs: &mut [Span], index: usize) requires(index < xs.length())
            {
                xs[index].end = 0;
                look_at_all(&xs.*);
                xs[index].start = 0;
            }

            func used_part(pos xs: &mut [Pair], index: usize) requires(index < xs.length())
            {
                xs[index].left.end = 0;
                look(&xs[0].left);
                xs[index].left.start = 0;
            }

            func local(index: usize) requires(index < 2)
            {
                let mut xs: [Span; 2] = [{ start = 1, end = 2 }, { start = 1, end = 2 }];

                xs[index].end = 0;
                look(&xs[1]);
                xs[index].start = 0;
            }
        "#,
        DiagnosticKind::CheckingRequirementNotProven,
        &[
            "xs[index].end = 0",
            "xs[other].end = 0",
            "xs[index].end = 0",
            "xs[1].end = 0",
            // The two writes in `moving` can change different elements, so each of them can leave one broken.
            "xs[index].end = 0",
            "xs[index].start = 1",
            "xs[index].end = 0",
            "xs[index].end = 0",
            "xs[index].end = 0",
            "xs[index].left.end = 0",
            "xs[index].end = 0",
        ],
    );
}

#[test]
fn evidence_about_an_element_belongs_to_the_index_that_the_body_calculated() {
    assert_unproven(
        r#"
            func twice(pos xs: &[Marker], index: usize) requires(index < xs.length())
            {
                mark(&xs[index]);
                trusted need(&xs[index]);
            }

            func calculated(pos xs: &[Marker], index: usize) requires(index < 100, index + 1 < xs.length())
            {
                mark(&xs[index + 1]);
                trusted need(&xs[index + 1]);
            }

            func equal(pos xs: &[Marker], index: usize, other: usize) requires(index < xs.length(), other == index)
            {
                mark(&xs[index]);
                trusted need(&xs[other]);
            }

            func rounds(pos xs: &[Marker])
            {
                let mut index: usize = 0;

                while index < xs.length()
                {
                    mark(&xs[index]);
                    trusted need(&xs[index]);
                    index += 1;
                }
            }

            func replaced_apart(pos xs: &mut [Marker], index: usize, other: usize)
                requires(index < xs.length(), other < xs.length(), index != other)
            {
                mark(&xs[index]);
                xs[other] = { value = 1 };
                trusted need(&xs[index]);
            }

            func replaced(pos xs: &mut [Marker], index: usize, other: usize)
                requires(index < xs.length(), other < xs.length())
            {
                mark(&xs[index]);
                xs[other] = { value = 1 };
                trusted need(&xs[index]);
            }

            func lent_apart(pos xs: &mut [Marker], index: usize, second: usize)
                requires(index < xs.length(), second < xs.length(), index != second)
            {
                mark(&xs[index]);
                set(&mut xs[second]);
                trusted need(&xs[index]);
            }

            func renewed(pos xs: &mut [Marker], index: usize) requires(index < xs.length())
            {
                renew(&mut xs[index]);
                trusted need(&xs[index]);
            }

            func renewed_other(pos xs: &mut [Marker], index: usize, second: usize)
                requires(index < xs.length(), second < xs.length())
            {
                renew(&mut xs[second]);
                trusted need(&xs[index]);
            }

            func lent(pos xs: &mut [Marker], index: usize, second: usize)
                requires(index < xs.length(), second < xs.length())
            {
                mark(&xs[index]);
                set(&mut xs[second]);
                trusted need(&xs[index]);
            }

            func moving(pos xs: &[Marker], start: usize) requires(start < 100, start + 1 < xs.length())
            {
                let mut place: usize = start;

                mark(&xs[place]);
                place += 1;
                trusted need(&xs[place]);
            }

            func next(pos xs: &[Marker]) requires(xs.length() > 0)
            {
                let mut round: usize = 0;

                mark(&xs[round]);

                while round < xs.length()
                {
                    trusted need(&xs[round]);
                    round += 1;
                }
            }
        "#,
        DiagnosticKind::CheckingTrustedObligationNotProven,
        &[
            "need(&xs[index])",
            "need(&xs[index])",
            "need(&xs[index])",
            "need(&xs[place])",
            "need(&xs[round])",
        ],
    );
}

#[test]
fn a_value_behind_a_view_is_checked_where_the_body_makes_the_view() {
    assert_unproven(
        r#"
            trait Shape { func width() -> u32; }

            impl Span(Shape) { func width() -> u32 { return 1; } }

            func show(pos shapes: &[&view Shape; 1]) {}
            func take(pos shape: box view Shape) {}

            func known()
            {
                let span: Span = { start = 1, end = 2 };
                let shapes: [&view Shape; 1] = [&span];

                show(&shapes);
            }

            func owned()
            {
                let shape: box view Shape = box(Span { start = 1, end = 2 });

                take(shape);
            }

            func broken()
            {
                let mut span: Span = { start = 1, end = 2 };

                span.start = 3;

                let shapes: [&view Shape; 1] = [&span];

                show(&shapes);
            }

            func broken_box()
            {
                let mut span: Span = { start = 1, end = 2 };

                span.start = 3;

                let shape: box view Shape = box(span);

                take(shape);
            }
        "#,
        DiagnosticKind::CheckingRequirementNotProven,
        &["span.start = 3", "span.start = 3"],
    );
}
