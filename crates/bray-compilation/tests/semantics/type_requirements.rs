use bray_diagnostics::{DiagnosticKind, SeverityKind};
use bray_messages::DiagnosticRenderer;

use crate::test_support::compilation;

const SPAN: &str = "struct Span requires(self.start <= self.end) { mut start: u32; mut end: u32; }
    func needs(pos low: u32, pos high: u32) requires(low <= high) executes(total) {}";

/// Returns the kind of each error in a module with `declarations`, with the line of its first label.
fn errors(declarations: &str) -> Vec<(DiagnosticKind, usize)> {
    errors_in(&format!("module app;\n{declarations}"))
}

/// Returns the kind of each error in a trusted module with `declarations`, with the line of its first label.
fn trusted_errors(declarations: &str) -> Vec<(DiagnosticKind, usize)> {
    errors_in(&format!("trusted module app;\n{declarations}"))
}

fn errors_in(source: &str) -> Vec<(DiagnosticKind, usize)> {
    let compilation = compilation(source);

    compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let span = diagnostic.primary_span().expect("an error points at the source");
            let start = usize::try_from(compilation.text_span(span).start().bytes()).expect("a source offset fits");

            (diagnostic.kind(), source[..start].matches('\n').count() + 1)
        })
        .collect()
}

/// Checks that the only errors in functions after [`SPAN`] are unproven type requirements in the given functions,
/// counted from 1.
fn assert_unproven(functions: &[&str], unproven: &[usize]) {
    let declarations = format!("{SPAN}\n{}", functions.join("\n"));

    let expected = unproven
        .iter()
        .map(|function| (DiagnosticKind::CheckingRequirementNotProven, function + 3))
        .collect::<Vec<_>>();

    assert_eq!(errors(&declarations), expected, "{declarations}");
}

#[test]
fn a_type_requirement_is_a_checked_condition_about_the_value() {
    let declarations = "struct Bad requires(self.start) { start: u32; }
        struct Unknown requires(self.finish > 1) { start: u32; }
        struct Asserted requires(assert(self.start > 1)) { start: u32; }
        union Shape requires(self.sides() > 0) { Square(pos side: u32); Empty; }
        impl Shape { const func sides() -> u32 executes(pure, total) { return 1; } }
        trait Ranged requires(self.low() <= self.high()) {
            const func low() -> u32 executes(pure, total);
            const func high() -> u32 executes(pure, total);
        }
        struct Pair<T> requires(self.count > 0) with(T: Copyable) { count: u32; value: T; }
        struct Several requires(self.low > 0, self.high > self.low) { low: u32; high: u32; }";

    assert_eq!(
        errors(declarations),
        [
            (DiagnosticKind::CheckingIncompatibleExpressionType, 2),
            (DiagnosticKind::BindingUnresolvedName, 3),
            (DiagnosticKind::CheckingContractAssertionNotCheckable, 4),
        ]
    );
}

#[test]
fn a_requirement_that_uses_the_whole_value_is_circular() {
    let declarations = "struct Ordered requires(self.ordered()) {
            low: u32;
            const func ordered() -> bool executes(pure, total) { return self.low > 1; }
        }";

    assert_eq!(errors(declarations), [(DiagnosticKind::CheckingRequirementNotProven, 2)]);
}

#[test]
fn code_that_uses_a_whole_value_relies_on_its_requirements() {
    assert_unproven(
        &[
            "func borrowed(pos range: &Span) { needs(range.start, range.end); }",
            "func owned(pos range: Span) { needs(range.start, range.end); }",
            "func returned() { let range = made(); needs(range.start, range.end); }",
            "func made() -> Span { return { start = 1, end = 2 }; }",
            "func nullable(pos range: &Span?) { match range { case ?held { needs(held.start, held.end); } case none {} } }",
            "func nested(pos outer: &Outer) { needs(outer.range.start, outer.range.end); }",
            "struct Outer { range: Span; }",
        ],
        &[],
    );
}

#[test]
fn code_that_creates_a_value_proves_its_requirements() {
    assert_unproven(
        &[
            "func ordered(pos low: u32, pos high: u32) -> Span requires(low <= high) { return { start = low, end = high }; }",
            "func unordered(pos low: u32, pos high: u32) -> Span { return { start = low, end = high }; }",
            "func either(pos a: u32, pos b: u32) -> Span { if a <= b { return { start = a, end = b }; } return { start = b, end = a }; }",
            "func nullable() -> Span? { return { start = 3, end = 2 }; }",
            "func paired() -> (Span, u32) { return ({ start = 3, end = 2 }, 1); }",
            "static ORIGIN: Span = { start = 0, end = 0 };",
            "static BROKEN: Span = { start = 1, end = 0 };",
            "const func constant() -> Span { return { start = 2, end = 1 }; }",
        ],
        &[2, 4, 5, 7, 8],
    );
}

#[test]
fn requirements_can_be_false_between_uses_of_the_whole_value() {
    assert_unproven(
        &[
            "func cleared(pos range: &mut Span) { range.end = 0; range.start = 0; }",
            "func half_cleared(pos range: &mut Span) { range.end = 0; }",
            "func shifted(pos range: &mut Span, pos low: bool) { if low { range.start = 0; } range.end = range.start; }",
            "func moved_start(pos range: &mut Span, pos low: bool) { if low { range.start = 5; } }",
            "func checked(pos range: &mut Span, pos end: u32) { if range.start <= end { range.end = end; } }",
            "func asserted(pos range: &mut Span, pos end: u32) { assert(range.start <= end); range.end = end; }",
            "func counted(pos range: &mut Span) { while range.start < range.end { range.start += 1; } }",
            "func shrunk(pos range: &mut Span) { while range.start < range.end { range.end -= 1; } }",
            "func early(pos range: &mut Span, pos stop: bool) { range.end = 0; if stop { return; } range.start = 0; }",
        ],
        &[2, 4, 9],
    );
}

#[test]
fn requirements_can_be_false_between_the_rounds_of_a_loop() {
    assert_unproven(
        &[
            "func ended(pos range: &mut Span, pos times: u32) { let mut index: u32 = 0; while index < times { range.end = index; range.start = index; index += 1; } }",
            "func ended_late(pos range: &mut Span, pos times: u32) { let mut index: u32 = 0; range.start = 5; while index < times { range.start = 9; index += 1; } range.end = 10; }",
            "func never_ended(pos range: &mut Span, pos times: u32) { let mut index: u32 = 0; range.start = 5; while index < times { range.start = 9; index += 1; } }",
            "func ended_low(pos range: &mut Span, pos times: u32) { let mut index: u32 = 0; while index < times { range.start = 9; index += 1; } range.end = 8; }",
        ],
        &[3, 4],
    );
}

#[test]
fn a_local_value_is_checked_where_the_body_uses_it_whole() {
    assert_unproven(
        &[
            "func take(pos range: Span) {}",
            "func repaired(pos given: Span) { let mut range = given; range.end = 0; range.start = 0; take(range); }",
            "func broken(pos given: Span) { let mut range = given; range.end = 0; take(range); }",
            "func lend(pos range: &mut Span) {}",
            "func lent_between(pos range: &mut Span) { range.end = 0; lend(range); range.start = 0; }",
            "func lent_later(pos given: Span) { let mut range = given; let other = &mut range; other.end = 0; lend(other); }",
            "func lent_repaired(pos given: Span) { let mut range = given; let other = &mut range; other.end = 0; other.start = 0; lend(other); }",
        ],
        &[3, 5, 6],
    );
}

#[test]
fn a_value_that_is_not_used_again_is_checked_where_the_body_is_done_with_it() {
    assert_unproven(
        &[
            "func unused(pos given: Span) { let mut range = given; range.end = 0; }",
            "func unused_repaired(pos given: Span) { let mut range = given; range.end = 0; range.start = 0; }",
            "func created(pos low: u32) { let range: Span = { start = low + 1, end = low }; }",
            "func changed_parameter(pos given: Span) { let mut range = given; range.start = 1; }",
            "func replaced(pos given: Span, pos other: Span) { let mut range = given; range.end = 0; range = other; take(range); }",
            "func take(pos range: Span) {}",
            "func panics(pos given: Span) { let mut range = given; range.end = 0; panic(\"stop\"); }",
        ],
        &[1, 3, 4, 5],
    );
}

#[test]
fn writes_through_references_are_checked_where_the_reference_is_done() {
    assert_unproven(
        &[
            "func chosen(pos a: &mut Span, pos b: &mut Span, pos first: bool) { let r = if first { yield a; } else { yield b; }; r.end = 0; r.start = 0; }",
            "func chosen_broken(pos a: &mut Span, pos b: &mut Span, pos first: bool) { let r = if first { yield a; } else { yield b; }; r.end = 0; }",
            "func element(pos ranges: &mut [Span; 4], pos i: usize) requires(i < 4) { let r = &mut ranges[i]; r.end = 0; r.start = 0; }",
            "func element_broken(pos ranges: &mut [Span; 4], pos i: usize) requires(i < 4) { let r = &mut ranges[i]; r.end = 0; }",
            "struct Holder { mut range: &mut Span; mut other: Span; }",
            "func held(pos holder: &mut Holder) { holder.range.end = 0; holder.range.start = 0; }",
            "func held_broken(pos holder: &mut Holder) { holder.range.end = 0; }",
            "func held_locally(pos range: &mut Span, pos other: Span) { let mut holder: Holder = { range = range, other = other }; holder.range.end = 0; }",
            "func owned_part(pos range: &mut Span, pos other: Span) { let mut holder: Holder = { range = range, other = other }; holder.other.end = 0; }",
            "func tuple(pos range: &mut Span) { let mut pair = (range, 1); pair.0.end = 0; }",
        ],
        &[2, 4, 7, 8, 9, 10],
    );
}

#[test]
fn a_borrow_of_a_part_leaves_the_rest_of_the_value_as_it_was() {
    const HOLDER: &str = "struct Holder { mut range: Span; mut other: Span; } \
        trait Reset { mut func reset() executes(total); } \
        impl u32(Reset) { mut func reset() executes(total) { self = 0; } } \
        func set(pos value: &mut u32) executes(total) { value.* = 0; } \
        func set_view(pos value: &mut view Reset) executes(total) { value.reset(); }";

    for (parameters, borrow) in [
        ("pos range: &mut Span", "let r = range;"),
        ("pos holder: &mut Holder", "let r = &mut holder.range;"),
        (
            "pos holder: &mut Holder",
            "let whole = &mut holder.*; let r = &mut whole.range;",
        ),
        (
            "holder: Holder",
            "let mut own = holder; let whole = &mut own; let r = &mut whole.range;",
        ),
        ("pos ranges: &mut [Span; 4]", "let r = &mut ranges[1];"),
        ("pos ranges: &mut [Span; 4], pos i: usize", "let r = &mut ranges[i];"),
        ("pos holders: &mut [Holder; 4], pos i: usize", "let r = &mut holders[i].range;"),
        (
            "pos holders: &mut [Holder; 4], pos i: usize",
            "let whole = &mut holders[i]; let r = &mut whole.range;",
        ),
    ] {
        let requires = if parameters.contains("i: usize") {
            "requires(i < 4)"
        } else {
            ""
        };

        let function = |body| format!("func f({parameters}) {requires} executes(total) {{ {borrow} {body} }}");

        for (body, unproven) in [
            ("r.end = 0;", &[2][..]),
            ("r.end = 0; r.start = 0;", &[]),
            ("set(&mut r.end);", &[2]),
            ("set(&mut r.end); r.start = 0;", &[]),
            ("let end = &mut r.end; end.* = 0;", &[2]),
            (
                "let part = if r.end > 5 { yield &mut r.end; } else { yield &mut r.start; }; set(part);",
                &[2],
            ),
            // The type of a view doesn't tell which value it is a view of.
            ("set_view(&mut r.end);", &[2]),
            ("set_view(&mut r.end); r.start = 0;", &[]),
            ("if r.end > 5 { set(&mut r.start); needs(5, r.end); }", &[2]),
        ] {
            assert_unproven(&[HOLDER, &function(body)], unproven);
        }
    }
}

#[test]
fn a_value_inside_another_is_checked_with_it() {
    assert_unproven(
        &[
            "struct Outer { mut range: Span; mut other: u32; }",
            "func repaired(pos outer: &mut Outer) { outer.range.end = 0; outer.other = 1; outer.range.start = 0; }",
            "func broken(pos outer: &mut Outer) { outer.range.end = 0; outer.other = 1; }",
            "func make() -> Span executes(total) { return { start = 0, end = 0 }; }",
            "func replaced(pos outer: &mut Outer) { outer.range.end = 0; outer.range = make(); }",
            "func may_panic() -> Span { return { start = 0, end = 0 }; }",
            "func replaced_late(pos outer: &mut Outer) { outer.range.end = 0; outer.range = may_panic(); }",
            "struct Bounded requires(self.range.end < 100) { mut range: Span; }",
            "func deep(pos bounded: &Bounded) { needs(bounded.range.start, 100); }",
            "func set(pos range: &mut Span) { range.start = 0; range.end = 500; }",
            "func deep_broken(pos bounded: &mut Bounded) { set(&mut bounded.range); }",
        ],
        &[3, 7, 11],
    );
}

#[test]
fn a_part_that_others_can_change_needs_the_requirements_without_it() {
    assert_unproven(
        &[
            "func end_of(pos range: &mut Span) -> &mut u32 { return &mut range.end; }",
            "func touch(pos value: &mut u32) executes(total) {}",
            "func touched(pos range: &mut Span) { touch(&mut range.end); }",
            "func touched_repaired(pos range: &mut Span) executes(total) { touch(&mut range.end); range.start = 0; }",
            "func element(pos ranges: &mut [Span; 4], pos i: usize) requires(i < 4) { ranges[i].end = 0; }",
        ],
        &[1, 3, 5],
    );
}

#[test]
fn a_reference_gets_another_value_only_when_a_part_that_is_still_borrowed_can_change() {
    let declarations =
        "struct Counted requires(self.start <= self.end) { mut start: u32; mut end: u32; mut count: u32; }";

    let function = |body| {
        format!(
            "func f(pos first: &mut Counted, pos second: &mut Counted) executes(total) {{ let mut r = first; {body} }}"
        )
    };

    for (body, unproven) in [
        ("let end = &mut r.end; r = second; end.* = 0;", &[2][..]),
        ("let end = &mut r.end; end.* = 0; r.start = 0; r = second;", &[]),
        ("let count = &mut r.count; r = second; count.* = 0;", &[]),
        ("let whole = &mut r.*; r = second; whole.count = 0;", &[]),
    ] {
        assert_unproven(&[declarations, &function(body)], unproven);
    }
}

#[test]
fn a_destructor_or_finalizer_relies_on_the_requirements() {
    let declarations = "struct Job requires(self.done <= self.total) {
            mut done: u32;
            mut total: u32;
            finalize() executes(total) { needs(self.done, self.total); self.total = 0; self.done = 0; }
            destruct() executes(total) { needs(self.done, self.total); self.total = 0; }
        }
        struct Unfinished requires(self.done <= self.total) {
            mut done: u32;
            mut total: u32;
            finalize() executes(total) { self.total = 0; }
        }
        struct Closed requires(self.depth == 0) { mut depth: u32; destruct() { needs(self.depth, 0); } }
        func balanced(pos given: Closed) { let mut closed = given; closed.depth = 1; closed.depth = 0; }
        func unbalanced(pos given: Closed) { let mut closed = given; closed.depth = 1; }";

    assert_eq!(
        errors(&format!("{SPAN}\n{declarations}")),
        [
            (DiagnosticKind::CheckingRequirementNotProven, 13),
            (DiagnosticKind::CheckingRequirementNotProven, 17),
        ]
    );
}

#[test]
fn what_a_destructor_or_finalizer_requires_follows_from_the_type() {
    let declarations = "struct Window requires(self.size > 0) {
            size: u32;
            destruct() requires(self.size > 0) executes(total) {}
        }
        struct Bare {
            size: u32;
            destruct() requires(self.size > 0) executes(total) {}
        }
        struct Pending requires(self.size > 1) {
            mut size: u32;
            finalize() requires(self.size > 0) executes(total) {}
        }
        func ended(pos given: Bare) {}";

    assert_eq!(errors(declarations), [(DiagnosticKind::CheckingRequirementNotProven, 8)]);
}

/// Declares a marker that a trusted predicate speaks of, and an owner whose type requires it of every value.
const OWNER: &str = "struct Marker {}
    trusted predicate live(marker: &Marker);
    @link(name = \"native\")
    @symbol(name = \"create\")
    extern trusted func create() -> Marker ensures(trusted live(&result));
    @link(name = \"native\")
    @symbol(name = \"observe\")
    extern trusted func observe(pos marker: &Marker) requires(trusted live(marker));
    struct Owner requires(trusted live(&self.marker)) {
        marker: Marker;
        trusted destruct() requires(trusted live(&self.marker)) {}
    }
    struct Holder { owner: &Owner; }";

#[test]
fn code_relies_on_and_proves_trusted_requirements() {
    let functions = [
        "func relies(pos owner: &Owner) { trusted observe(&owner.marker); }",
        "func behind(pos holder: &Holder) { trusted observe(&holder.owner.marker); }",
        "func made() -> Owner { return { marker = create() }; }",
        "func unmade() -> Owner { return { marker = Marker {} }; }",
        "func ended() { let owner: Owner? = make(); }",
        "func make() -> Owner? { return none; }",
    ];

    assert_eq!(
        trusted_errors(&format!("{OWNER}\n{}", functions.join("\n"))),
        [(DiagnosticKind::CheckingTrustedObligationNotProven, 18)]
    );
}

#[test]
fn trusted_code_vouches_for_its_promises_and_ordinary_parts_can_hold_instead() {
    let declarations =
        "struct Waiter requires(!self.active || trusted live(&self.marker)) { marker: Marker; mut active: bool; }
        trusted func made() -> Owner ensures(trusted live(&result.marker)) {
            let owner: Owner = { marker = Marker {} };
            return owner;
        }
        func waiting() -> Waiter { return { marker = Marker {}, active = false }; }
        func done(pos waiter: &mut Waiter) { waiter.active = false; }
        func restarted(pos waiter: &mut Waiter) { waiter.active = true; }";

    assert_eq!(
        trusted_errors(&format!("{OWNER}\n{declarations}")),
        [(DiagnosticKind::CheckingTrustedObligationNotProven, 22)]
    );
}

#[test]
fn a_destructor_requires_only_trusted_conditions_that_the_type_requires() {
    let declarations = "struct Loose {
            marker: Marker;
            trusted destruct() requires(trusted live(&self.marker)) executes(total) {}
        }";

    assert_eq!(
        trusted_errors(&format!("{OWNER}\n{declarations}")),
        [(DiagnosticKind::CheckingRequirementNotProven, 17)]
    );
}

#[test]
fn a_destructor_or_finalizer_without_anything_else_to_prove_still_proves_what_it_requires() {
    let declarations = "struct Trusted {
            marker: Marker;
            trusted destruct() requires(trusted live(&self.marker)) {}
        }
        struct Ordinary {
            size: u32;
            destruct() requires(self.size > 0) {}
        }
        struct Finalized {
            size: u32;
            finalize() requires(self.size > 0) {}
        }";

    assert_eq!(
        trusted_errors(&format!("{OWNER}\n{declarations}")),
        [
            (DiagnosticKind::CheckingRequirementNotProven, 17),
            (DiagnosticKind::CheckingRequirementNotProven, 21),
            (DiagnosticKind::CheckingRequirementNotProven, 25),
        ]
    );
}

#[test]
fn a_requirement_can_speak_about_the_type_alone() {
    let declarations = "struct Table<const N: usize> requires(N > 0) { mut values: [u32; N]; }
        func positive<const N: usize>() requires(N > 0) {}
        func relied<const N: usize>(pos table: &Table<N>) { positive<N>(); }
        func made<const N: usize>(pos values: [u32; N]) -> Table<N> { return { values = values }; }
        func proven<const N: usize>(pos values: [u32; N]) -> Table<N> requires(N > 0) { return { values = values }; }";

    assert_eq!(errors(declarations), [(DiagnosticKind::CheckingRequirementNotProven, 5)]);
}

#[test]
fn an_unproven_requirement_names_the_condition_and_the_type() {
    let source = format!("module app;\n{SPAN}\nfunc unordered() -> Span {{ return {{ start = 2, end = 1 }}; }}");
    let compilation = compilation(&source);

    let diagnostic = compilation
        .check_diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingRequirementNotProven)
        .expect("the requirement isn't proven")
        .clone();

    assert_eq!(
        DiagnosticRenderer::english().render(&diagnostic).message(),
        "cannot establish type requirement `(self.start <= self.end)`"
    );

    let origin = compilation.text_span(diagnostic.related_locations()[0].span()).range();

    // Like a call requirement, it points at the declaration that states it.
    let declared = origin.slice_str(&source).expect("the origin lies in the source");

    assert!(
        declared.starts_with("struct Span requires(self.start <= self.end)"),
        "{declared}"
    );
}

#[test]
fn trusted_code_vouches_for_a_value_that_it_returns_where_it_makes_it() {
    let declarations =
        "trusted func made() -> Owner ensures(trusted live(&result.marker)) { return { marker = Marker {} }; }";

    assert_eq!(trusted_errors(&format!("{OWNER}\n{declarations}")), []);
}

#[test]
fn trusted_code_vouches_for_a_copied_value_that_it_returns_inside_a_nullable() {
    let declarations = "struct Ticket requires(trusted live(&self.marker)) { marker: Marker; }
        const func ticket_marker(pos ticket: &(Ticket?)) -> &Marker requires(ticket matches ?_) executes(pure, total) {
            match ticket { case ?taken { return &taken.marker; } case none { panic(\"missing ticket\"); } }
        }
        trusted func made() -> Ticket? ensures(result matches none || trusted live(ticket_marker(&result))) {
            let ticket: Ticket = { marker = Marker {} };
            return ticket;
        }";

    assert_eq!(trusted_errors(&format!("{OWNER}\n{declarations}")), []);
}

#[test]
fn a_copied_pointer_keeps_what_trusted_code_established_about_it_where_paths_meet() {
    // The destructor gives the construction cleanup paths, which meet the paths that a panic takes.
    let declarations = "using core.memory;
        struct Core { value: u32; }
        struct Counted requires(trusted live(&self.marker)) {
            marker: Marker;
            core: core.memory.SharedOwner<Core>;
            trusted destruct() {}
        }
        trusted func counted(pos pointer: DataPointer<Core>) -> Counted ensures(trusted live(&result.marker)) {
            let vouch = trusted lambda(pos address: DataPointer<Core>)
                ensures(trusted core.memory.shared_ownership<Core>(pointer = address))
                executes(pure, total) {};

            vouch(pointer);

            return { marker = Marker {}, core = { address = pointer } };
        }";

    assert_eq!(trusted_errors(&format!("{OWNER}\n{declarations}")), []);
}

#[test]
fn a_destructor_reaches_only_the_pointers_that_its_value_still_holds() {
    let declarations = |body: &str| {
        format!(
            "using core.memory;
            struct Core {{ value: u32; }}
            struct Construction {{
                mut pointer: DataPointer<Core>;
                trusted destruct() {{}}
            }}
            struct Counted {{
                core: core.memory.SharedOwner<Core>;
                finalize() {{}}
                trusted destruct() {{}}
            }}
            trusted func counted(pos pointer: DataPointer<Core>, pos other: DataPointer<Core>) -> Counted {{
                let vouch = trusted lambda(pos address: DataPointer<Core>)
                    ensures(trusted core.memory.shared_ownership<Core>(pointer = address))
                    executes(pure, total) {{}};

                vouch(pointer);

                let mut construction: Construction = {{ pointer = pointer }};

                {body}

                return {{ core = {{ address = pointer }} }};
            }}"
        )
    };

    // Making the value can panic, and the cleanup then runs the destructor while the new pointer exists.
    assert_eq!(trusted_errors(&declarations("construction.pointer = other;")), []);

    assert_eq!(
        trusted_errors(&declarations("")),
        [(DiagnosticKind::CheckingTrustedObligationNotProven, 24)]
    );
}

/// A type that owns the memory it points at.
const BLOCK: &str = "using core.memory;
    struct Block
        requires(
            trusted core.memory.owned_allocation(pointer = self.pointer, bytes = self.bytes, align = 1),
            trusted core.memory.valid_write<u8>(pointer = self.pointer, count = self.bytes),
        )
    {
        pointer: DataPointer<u8>;
        bytes: usize;
        mut tag: u32;
    }
    func write_bytes(pointer: DataPointer<u8>, count: usize)
        requires(trusted core.memory.valid_write<u8>(pointer = pointer, count = count)) {}
    func bump(pos tag: &mut u32) {}
    func reset(pos block: &mut Block) {}";

#[test]
fn a_changed_value_keeps_what_it_owns_and_what_it_says_about_memory() {
    let functions = [
        "func retagged(pos block: &mut Block) { block.tag = 1; }",
        "func retagged_behind(pos block: &mut Block) { let tag = &mut block.tag; tag.* = 2; }",
        "func bumped(pos block: &mut Block) {
            let pointer = block.pointer;
            let count = block.bytes;
            bump(&mut block.tag);
            trusted write_bytes(pointer = pointer, count = count);
        }",
    ];

    assert_eq!(errors(&format!("{BLOCK}\n{}", functions.join("\n"))), []);
}

#[test]
fn a_value_built_from_copied_fields_owns_nothing() {
    let functions = [
        "func forged(pos block: &mut Block) -> Block {
            return { pointer = block.pointer, bytes = block.bytes, tag = 0 };
        }",
        "func replaced(pos block: &mut Block) {
            let copy: Block = { pointer = block.pointer, bytes = block.bytes, tag = 0 };
            block.tag = 3;
            block.* = copy;
        }",
    ];

    let found = errors(&format!("{BLOCK}\n{}", functions.join("\n")));

    assert_eq!(
        found,
        [
            (DiagnosticKind::CheckingTrustedObligationNotProven, 18),
            (DiagnosticKind::CheckingTrustedObligationNotProven, 21),
            (DiagnosticKind::CheckingTrustedObligationNotProven, 23),
        ]
    );
}

#[test]
fn a_call_that_can_replace_an_input_ends_what_its_type_said() {
    let function = "func replaced(pos block: &mut Block) {
        let pointer = block.pointer;
        let count = block.bytes;
        reset(block);
        trusted write_bytes(pointer = pointer, count = count);
    }";

    assert_eq!(
        errors(&format!("{BLOCK}\n{function}")),
        [(DiagnosticKind::CheckingTrustedObligationNotProven, 21)]
    );
}

#[test]
fn a_value_inside_a_nullable_keeps_what_its_type_requires_after_a_call_changes_it() {
    // The call promises nothing trusted itself, and a call with an ordinary requirement makes the flow checker its
    // proofs. The buffer that the call gets by `&mut` still satisfies its type afterwards.
    let source = "trusted module app;
    using core.memory;
    struct Buffer<T>
        requires(
            trusted core.memory.valid_write<T>(pointer = self.pointer.address, count = self.capacity),
            trusted core.memory.initialized_range_as<T>(pointer = self.pointer.address, count = self.initialized),
        )
    {
        pointer: core.memory.OwnedPointer<T>;
        capacity: usize;
        initialized: usize;
    }
    @link(name = \"native\")
    @symbol(name = \"slice_mut\")
    extern trusted func slice_mut<T>(pos buffer: &mut Buffer<T>) -> &mut [T]
        ensures(result.length() == buffer.initialized);
    struct Entry { tag: u32; }
    struct Host { mut events: Buffer<Entry>?; }
    func observe(pos entry: &Entry, pos active: bool) -> u32 requires(active) { return entry.tag; }
    trusted func lookup(pos host: &mut Host, pos active: bool) -> u32
    {
        if !active
        {
            return 0;
        }

        if let ?mut buffer = host.events
        {
            let rows = slice_mut<Entry>(&mut buffer);

            if rows.length() > 0
            {
                return observe(&rows[0], active);
            }
        }

        return 0;
    }";

    assert_eq!(errors_in(source), []);
}

#[test]
fn a_requirement_that_names_no_part_of_the_value_holds_after_a_write() {
    let source = "trusted module app;
    trusted predicate ready();
    trusted predicate hosted();
    struct Provider requires(trusted hosted(), trusted ready()) { mut observing: bool; mut observed: u64?; }
    @link(name = \"native\")
    @symbol(name = \"pin\")
    extern trusted func pin(pos provider: &Provider) -> u32;
    struct Product { mut provider: Provider?; }
    struct Products { mut first: Product; }
    @link(name = \"native\")
    @symbol(name = \"find\")
    extern trusted func find(pos products: &mut Products) -> (&mut Product)?;
    func found(pos products: &mut Products) -> u32
    {
        if let ?product = find(products)
        {
            if let ?mut provider = product.provider
            {
                provider.observing = true;

                return pin(&provider);
            }
        }

        return 0;
    }
    struct Rows { pointer: DataPointer<Product>; count: usize; }
    @link(name = \"native\")
    @symbol(name = \"find_row\")
    extern trusted func find_row(pos rows: &mut Rows) -> (&mut Product)? borrows(rows.pointer[0..rows.count]);
    func stored(pos rows: &mut Rows) -> u32
    {
        if let ?product = find_row(rows)
        {
            if let ?mut provider = product.provider
            {
                provider.observing = true;

                return pin(&provider);
            }
        }

        return 0;
    }
    struct Residency { epoch: u64; }
    @link(name = \"native\")
    @symbol(name = \"residency\")
    extern trusted func residency(pos provider: &Provider) -> &Residency;
    struct Host { mut rows: Rows?; }
    func probed(pos host: &mut Host, pos epoch: u64) -> u32 requires(trusted hosted())
    {
        if let ?mut rows = host.rows
        {
            if let ?product = find_row(&mut rows)
            {
                if let ?mut provider = product.provider
                {
                    if !provider.observing && (epoch == 0 || (residency(&provider)).epoch == epoch)
                    {
                        provider.observing = true;
                        provider.observed = none;

                        return pin(&provider);
                    }
                }
            }
        }

        return 0;
    }
    func direct(pos provider: &mut Provider) -> u32
    {
        provider.observing = true;

        return pin(&provider.*);
    }
    func inside(pos product: &mut Product) -> u32
    {
        if let ?mut provider = product.provider
        {
            provider.observing = true;

            return pin(&provider);
        }

        return 0;
    }
    func later(pos product: &mut Product) -> u32
    {
        let rewrite = lambda(pos provider: &mut Provider) { provider.observing = false; };

        if let ?mut provider = product.provider
        {
            rewrite(&mut provider);

            return pin(&provider);
        }

        return 0;
    }";

    assert_eq!(errors_in(source), []);
}

#[test]
fn a_loop_that_lends_a_value_by_shared_borrow_keeps_what_its_type_requires() {
    // The guard ends in each round, which can change the atomic part of the owner. A value that breaks what its type
    // requires is an error where the body makes it, and only there.
    let source = "trusted module app;
    using core.atomic;
    struct Marker {}
    trusted predicate live(marker: &Marker);
    struct Owner requires(trusted live(&self.marker)) {
        marker: Marker;
        count: core.atomic.Atomic<u32>;
        trusted construct() -> Self ensures(trusted live(&result.marker)) {
            return { marker = Marker {}, count = core.atomic.initialize<u32>(0) };
        }
    }
    struct Guard { owner: &Owner; destruct() {} }
    func try_lock(pos owner: &Owner) -> Guard? { return none; }
    func needs(pos owner: &Owner) requires(trusted live(&owner.marker)) {}
    func made() { let owner: Owner = Owner(); let mut busy = false; while !busy { busy = try_lock(&owner) matches none; } trusted needs(&owner); }
    func given(pos owner: Owner) { let mut busy = false; while !busy { busy = try_lock(&owner) matches none; } trusted needs(&owner); }
    func forged() {
        let owner: Owner = { marker = Marker {}, count = core.atomic.initialize<u32>(0) };
        let mut busy = false;
        while !busy { busy = try_lock(&owner) matches none; }
    }";

    assert_eq!(errors_in(source), [(DiagnosticKind::CheckingTrustedObligationNotProven, 18)]);
}

#[test]
fn a_value_is_checked_where_its_scope_ends() {
    // A value ends where its scope ends, so the body checks what it made or changed there. A call that gets a value by
    // shared borrow can change its atomic part, but it can't replace the value, so what the value's type requires holds.
    let source = "trusted module app;
    using core.atomic;
    struct Marker {}
    trusted predicate live(marker: &Marker);
    struct Owner requires(trusted live(&self.marker)) {
        marker: Marker;
        count: core.atomic.Atomic<u32>;
        trusted construct() -> Self ensures(trusted live(&result.marker)) {
            return { marker = Marker {}, count = core.atomic.initialize<u32>(0) };
        }
    }
    struct Waiter requires(!self.active || trusted live(&self.marker)) { marker: Marker; mut active: bool; }
    func make() -> Owner { return Owner(); }
    func found() -> Owner? { return make(); }
    func observe(pos owner: &Owner) {}
    func block() { { let owner = Owner(); observe(&owner); } observe(&make()); }
    func arm() { match consume found() { case ?owner { observe(&owner); } case none { panic(\"none\"); } } }
    func looped(pos rounds: u32) { let mut left = rounds; while left > 0 { let owner = Owner(); observe(&owner); left -= 1; } }
    func paused() { { let mut waiter: Waiter = { marker = Marker {}, active = true }; waiter.active = false; } observe(&make()); }
    func restarted() { { let mut waiter: Waiter = { marker = Marker {}, active = false }; waiter.active = true; } observe(&make()); }
    func branch(pos c: bool) { if c { let mut waiter: Waiter = { marker = Marker {}, active = false }; waiter.active = true; } }";

    assert_eq!(
        errors_in(source),
        [
            (DiagnosticKind::CheckingTrustedObligationNotProven, 20),
            (DiagnosticKind::CheckingTrustedObligationNotProven, 21)
        ]
    );
}

#[test]
fn a_loop_over_a_range_can_change_values_with_requirements() {
    assert_unproven(
        &[
            "func widened(pos range: &mut Span, pos limit: u32) { for step in 0..limit { if range.end < 90 { range.end += 1; } } }",
            "func moved(pos range: &mut Span, pos limit: u32) { for step in 0..limit { range.end = step; } }",
        ],
        &[2],
    );
}

#[test]
fn a_call_leaves_a_value_valid_that_it_gets_whole() {
    let declarations = "struct Outer { mut span: Span; mut count: u32; }
        @link(name = \"native\")
        @symbol(name = \"lower\")
        extern func lower(pos end: &mut u32) writes(end);
        @link(name = \"native\")
        @symbol(name = \"shrink\")
        extern func shrink(pos span: &mut Span) writes(span.end);
        @link(name = \"native\")
        @symbol(name = \"shrink_later\")
        extern async func shrink_later(pos span: &mut Span) writes(span.end);
        @link(name = \"native\")
        @symbol(name = \"shrink_inner\")
        extern func shrink_inner(pos outer: &mut Outer) writes(outer.span.end);
        impl Span { mut func close() writes(self.end) { self.end = self.start; } }";

    let valid = [
        "func f(pos span: &mut Span) { shrink(span); needs(span.start, span.end); }",
        "func f(pos span: &mut Span) { shrink(span); shrink(span); }",
        "func f(pos span: &mut Span) { span.close(); needs(span.start, span.end); }",
        "async func f(pos span: &mut Span) { await shrink_later(span); needs(span.start, span.end); }",
        "func f(pos outer: &mut Outer) { shrink(&mut outer.span); needs(outer.span.start, outer.span.end); }",
        "func f(pos start: u32) { let mut span: Span = { start = start, end = start }; shrink(&mut span); needs(span.start, span.end); }",
        "func f(pos span: &mut Span) { for _ in 0..3 { shrink(span); } needs(span.start, span.end); }",
    ];

    for function in valid {
        assert_eq!(errors(&format!("{SPAN}\n{declarations}\n{function}")), [], "{function}");
    }

    // The callee doesn't know the rest of the value, or the caller changes it afterwards.
    let invalid = [
        "func f(pos span: &mut Span) { lower(&mut span.end); }",
        "func f(pos span: &mut Span) { shrink(span); span.start = 7; }",
        "func f(pos span: &mut Span) { span.start = 7; shrink(span); }",
        "func f(pos span: &mut Span) { shrink(span); needs(span.start + 1, span.end); }",
    ];

    for function in invalid {
        let errors = errors(&format!("{SPAN}\n{declarations}\n{function}"));

        assert_eq!(
            errors.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
            [DiagnosticKind::CheckingRequirementNotProven],
            "{function}"
        );
    }
}
