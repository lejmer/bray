use bray_diagnostics::{DiagnosticKind, DiagnosticLabelKind, SeverityKind};
use bray_testing::assert_goal_state_diagnostic_kind;

use super::call_requirements::unproven_calls;
use super::execution_promises::assert_broken;
use super::test_support::compilation;

const DECLARATIONS: &str = r#"
    trusted module app;

    trusted predicate witnessed();

    using core.atomic;

    struct Cell { mut value: i64; }
    struct Pair { mut first: Cell; mut second: Cell; }
    struct Link { target: &mut Cell; }
    struct Quiet { id: i64; destruct() writes() {} }
    struct Loud { id: i64; destruct() {} }
    struct Holder { mut loud: Loud; }

    static COUNT: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);

    func anything(pos cell: &mut Cell) {}
    func sets(pos cell: &mut Cell) writes(cell) { cell.value = 2; }
    func shows(pos cell: &Cell) writes(external) {}
    func looks(pos cell: &Cell) writes() {}
    func unchanged(pos value: i64) -> i64 executes(pure, total) { return value; }
    const func places(pos cell: &mut Cell, pos value: i64) { cell.value = value; }
"#;

/// Returns the errors of a body with the source that each one points at, in source order.
fn errors(body: &str) -> Vec<(DiagnosticKind, String)> {
    let source = format!("{DECLARATIONS}{body}");
    let compilation = compilation(&source);
    let diagnostics = compilation.check_diagnostics();

    let mut errors = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let range = compilation
                .text_span(diagnostic.primary_span().expect("an error has a source"))
                .range();

            let text = range.slice_str(&source).expect("an error lies in the source");

            if matches!(
                diagnostic.kind(),
                DiagnosticKind::CheckingWriteSetExceeded | DiagnosticKind::CheckingConstantWritesOutside
            ) {
                bray_testing::assert_goal_state_diagnostic(diagnostic);
            }

            if diagnostic.kind() == DiagnosticKind::CheckingWriteSetExceeded {
                assert!(
                    diagnostic
                        .labels()
                        .iter()
                        .any(|label| label.kind() == DiagnosticLabelKind::WriteSetLimit),
                    "{diagnostic:?}"
                );
            }

            (range.start(), diagnostic.kind(), text.to_owned())
        })
        .collect::<Vec<_>>();

    errors.sort_by_key(|(start, ..)| *start);

    errors.into_iter().map(|(_, kind, text)| (kind, text)).collect()
}

/// Checks a body and compares what exceeds a write set, in source order.
fn assert_exceeded(body: &str, expected: &[&str]) {
    let expected = expected
        .iter()
        .map(|source| (DiagnosticKind::CheckingWriteSetExceeded, (*source).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(errors(body), expected, "{body}");
}

#[test]
fn a_body_changes_only_what_its_clause_names() {
    assert_exceeded(
        r#"
            func named(pos cell: &mut Cell, pos other: &mut Cell) writes(cell) { cell.value = other.value; }
            func unnamed(pos cell: &mut Cell, pos other: &mut Cell) writes(cell) { other.value = 1; }
            func nothing(pos cell: &mut Cell) writes() { cell.value = 1; }

            func own(pos start: i64) -> i64 writes()
            {
                let mut cell = Cell { value = start };

                sets(&mut cell);

                return cell.value;
            }

            func held(pos link: Link, pos other: &mut Cell) writes(link) { link.target.value = other.value; }
            func chosen(pos cell: &mut Cell, pos other: &mut Cell, pos first: bool) writes(cell)
            {
                let spot = if first { yield cell; } else { yield other; };

                spot.value = 4;
            }
        "#,
        &["other.value = 1", "cell.value = 1", "spot.value = 4"],
    );
}

#[test]
fn a_body_calls_only_what_stays_in_its_write_set() {
    assert_exceeded(
        r#"
            func given(pos cell: &mut Cell) writes(cell) { sets(cell); places(cell, unchanged(3)); }
            func other_input(pos cell: &mut Cell, pos other: &mut Cell) writes(cell) { sets(other); }
            func other_const(pos cell: &mut Cell, pos other: &mut Cell) writes(cell) { places(other, 3); }
            func unlimited(pos cell: &mut Cell) writes(cell) { anything(cell); }
            func outside(pos cell: &Cell) writes() { looks(cell); shows(cell); }
            func allowed(pos cell: &Cell) writes(external) { shows(cell); }
            func value(pos cell: &mut Cell, pos run: func(pos cell: &mut Cell)) writes(cell) { run(cell); }
            func pure_value(pos cell: &Cell, pos run: func(pos cell: &Cell) executes(pure)) writes() { run(cell); }
        "#,
        &[
            "sets(other)",
            "places(other, 3)",
            "anything(cell)",
            "shows(cell)",
            "run(cell)",
        ],
    );
}

#[test]
fn a_caller_keeps_what_it_knows_about_storage_outside_the_write_set() {
    let source = r#"
        module app;

        struct State { mut ready: bool; }
        struct Both { mut first: State; mut second: State; }

        func need(pos ready: bool) requires(ready) {}
        func anything() {}
        func unchanging(pos state: &mut State) writes() {}
        func one(pos state: &mut State, pos other: &mut State) writes(other) {}
        func outside(pos state: &mut State) writes(external) {}

        func keeps(pos state: &mut State, pos other: &mut State)
            requires(state.ready, other.ready)
        {
            unchanging(state);
            outside(state);
            one(state, other);
            need(state.ready);
            need(other.ready);
        }

        func part(pos both: &mut Both)
            requires(both.first.ready, both.second.ready)
        {
            one(&mut both.first, &mut both.second);
            need(both.first.ready);
            need(both.second.ready);
        }
    "#;

    assert_eq!(unproven_calls(source, &[]), ["need(other.ready)", "need(both.second.ready)"]);
}

#[test]
fn a_pure_body_may_call_confined_code_that_writes_its_own_values() {
    assert_broken(
        r#"
            struct Ends { mut low: i64; mut high: i64; }

            func swap(pos ends: &mut Ends) writes(ends) executes(confined, total)
            {
                let low = ends.low;

                ends.low = ends.high;
                ends.high = low;
            }

            func reversed(pos ends: &Ends) -> i64 executes(pure, total)
            {
                let mut copy = Ends { low = ends.low, high = ends.high };

                swap(&mut copy);

                return copy.low;
            }

            func given(pos ends: &mut Ends) executes(pure) { swap(ends); }

            func loose(pos ends: &mut Ends) writes(ends) {}
            func not_confined() executes(pure)
            {
                let mut ends = Ends { low = 1, high = 2 };

                loose(&mut ends);
            }
        "#,
        &[("pure", "swap(ends)"), ("pure", "loose(&mut ends)")],
    );
}

#[test]
fn a_const_declaration_states_a_smaller_write_set() {
    assert_exceeded(
        r#"
            const func one(pos cell: &mut Cell, pos other: &mut Cell) writes(cell) { cell.value = 1; other.value = 1; }
        "#,
        &["other.value = 1"],
    );

    assert_eq!(
        errors("const func outside(pos cell: &mut Cell) writes(cell, external) {}"),
        [(DiagnosticKind::CheckingConstantWritesOutside, "external".to_owned())]
    );

    let source = format!(
        "{DECLARATIONS}const func one(pos cell: &mut Cell, pos other: &mut Cell) writes(cell) {{ other.value = 1; }}
        const func outside(pos cell: &mut Cell) writes(cell, external) {{}}"
    );

    let application = compilation(&source);

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingWriteSetExceeded,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingConstantWritesOutside,
    );
}

#[test]
fn a_fulfillment_keeps_the_write_set_of_its_trait() {
    assert_exceeded(
        r#"
            trait Change { mut func change(pos other: &mut Cell) writes(self); }

            impl CellChange = Cell(Change) { mut func change(pos other: &mut Cell) { self.value = 1; } }
            impl PairChange = Pair(Change) { mut func change(pos other: &mut Cell) { other.value = 1; } }
            impl QuietChange = Quiet(Change) { mut func change(pos other: &mut Cell) writes(other) { other.value = 2; } }

            func generic<T>(pos value: &mut T, pos other: &mut Cell) with(T: Change) writes(value) { value.change(other); }
            func narrower<T>(pos value: &mut T, pos other: &mut Cell) with(T: Change) writes(other) { value.change(other); }
        "#,
        &["other.value = 1", "other.value = 2", "value.change(other)"],
    );
}

#[test]
fn an_atomic_operation_changes_its_storage() {
    assert_exceeded(
        r#"
            func named(pos count: &core.atomic.Atomic<usize>) writes(count) { core.atomic.fetch_add<usize, 0>(count, 1); }
            func reads(pos count: &core.atomic.Atomic<usize>) -> usize writes() { return core.atomic.load<usize, 0>(count); }
            func unnamed(pos count: &core.atomic.Atomic<usize>) writes() { core.atomic.store<usize, 0>(count, 3); }
            func shared() writes() { core.atomic.store<usize, 0>(&COUNT, 4); }
        "#,
        &[
            "core.atomic.store<usize, 0>(count, 3)",
            "core.atomic.store<usize, 0>(&COUNT, 4)",
        ],
    );
}

#[test]
fn the_end_of_a_value_is_part_of_the_write_set() {
    assert_exceeded(
        r#"
            func quiet(pos value: Quiet) writes() {}
            func loud(pos value: Loud) writes() {}
            func replaces(pos holder: &mut Holder) writes(holder) { holder.loud = Loud { id = 1 }; }
        "#,
        &["{}", "holder.loud = Loud { id = 1 }"],
    );
}

#[test]
fn a_write_through_a_raw_pointer_counts_for_where_the_pointer_came_from() {
    let function = |name: &str, inputs: &str, clause: &str, pointer: &str, value: u32| {
        format!(
            r#"
                trusted func {name}({inputs}) {clause} uses(raw_memory, unchecked_init)
                {{
                    let pointer = {pointer};

                    writable(pointer);
                    trusted core.memory.write<u32>(pointer, {value});
                }}
            "#
        )
    };

    let mut source = r#"
        using core.memory;
        using core.target;

        struct Slot { mut address: DataPointer<u32>; mut value: u32; }

        trusted func writable(pos pointer: DataPointer<u32>) executes(pure, total)
            ensures(
                trusted core.memory.valid_write<u32>(pointer = pointer, count = 1),
                trusted core.memory.aligned_for<u32>(pointer = pointer),
            )
        {
        }

        func given() -> DataPointer<u32> writes(external) { return core.memory.null<u32>(); }
    "#
    .to_owned();

    for (value, (name, inputs, clause, pointer)) in (0..).zip([
        ("named", "pos input: DataPointer<u32>", "writes(input)", "input"),
        ("unnamed", "pos input: DataPointer<u32>", "writes()", "input"),
        ("field", "pos slot: &Slot", "writes(slot)", "slot.address"),
        (
            "other_field",
            "pos slot: &Slot, pos other: &mut Slot",
            "writes(other)",
            "slot.address",
        ),
        (
            "borrowed",
            "pos slot: &mut Slot",
            "writes(slot)",
            "core.memory.address_of_mut(&mut slot.value)",
        ),
        (
            "unnamed_borrow",
            "pos slot: &mut Slot",
            "writes()",
            "core.memory.address_of_mut(&mut slot.value)",
        ),
        ("from_outside", "", "writes(external)", "given()"),
    ]) {
        source.push_str(&function(name, inputs, clause, pointer, value));
    }

    // A `const` function changes what a raw pointer leads to as well.
    source.push_str(
        r#"
            trusted const func change(pos pointer: DataPointer<u32>) {}
            func passes_named(pos input: DataPointer<u32>) writes(input) { change(input); }
            func passes_unnamed(pos input: DataPointer<u32>) writes() { change(input); }

            struct Wrapped { address: DataPointer<u32>; }
            trusted const func change_inside(pos wrapped: Wrapped) {}
            func wraps_named(pos input: DataPointer<u32>) writes(input) { change_inside({ address = input }); }
            func wraps_unnamed(pos input: DataPointer<u32>) writes() { change_inside({ address = input }); }

            trusted const func change_behind(pos slot: &mut Slot) {}

            func lends_unnamed(pos input: DataPointer<u32>) writes()
            {
                let mut slot: Slot = { address = input, value = 0 };

                change_behind(&mut slot);
            }

            func lends_named(pos input: DataPointer<u32>, pos other: &Slot) writes(input)
            {
                let mut slot: Slot = { address = input, value = other.value };

                change_behind(&mut slot);
            }

            // Behind a shared borrow, a `const` function changes nothing.
            const func inspects(pos slot: &Slot) {}
            func shares(pos input: DataPointer<u32>) writes()
            {
                let slot: Slot = { address = input, value = 0 };

                inspects(&slot);
            }

            func iterates(pos inputs: &[DataPointer<u32>]) writes()
            {
                for input in inputs.*
                {
                    let kept = input.*;
                }
            }

            trusted const func change_stored(pos pointer: DataPointer<DataPointer<u32>>) {}

            func stores(pos input: DataPointer<u32>) writes()
            {
                let mut stored = input;
                let pointer = core.memory.address_of_mut(&mut stored);

                change_stored(pointer);
            }

            trusted func block(pos memory: DataPointer<u8>) -> DataPointer<DataPointer<u32>>
                writes() executes(pure, total) uses(layout_reinterpret)
                ensures(
                    trusted core.memory.valid_write<DataPointer<u32>>(pointer = result, count = 1),
                    trusted core.memory.aligned_for<DataPointer<u32>>(pointer = result),
                )
            {
                return trusted core.memory.reinterpret<DataPointer<u32>, u8>(memory);
            }

            trusted func allocates(pos input: DataPointer<u32>) writes() uses(manual_alloc, raw_memory, unchecked_init)
            {
                let memory = block(trusted core.memory.allocate(bytes = 8, align = 8));

                trusted core.memory.write<DataPointer<u32>>(memory, input);
                change_stored(memory);
            }
        "#,
    );

    assert_exceeded(
        &source,
        &[
            "core.memory.write<u32>(pointer, 1)",
            "core.memory.write<u32>(pointer, 3)",
            "core.memory.write<u32>(pointer, 5)",
            "change(input)",
            "change_inside({ address = input })",
            "change_behind(&mut slot)",
            "change_stored(pointer)",
            "change_stored(memory)",
        ],
    );
}

#[test]
fn a_writes_clause_names_inputs_and_their_fields_in_a_declaration() {
    let unsupported = DiagnosticKind::CheckingAccessPathClauseUnsupported;

    for (body, kind) in [
        (
            "func check(pos cell: &mut Cell) writes(missing) {}",
            DiagnosticKind::BindingUnresolvedName,
        ),
        (
            "func check(pos cell: &mut Cell) writes(self) {}",
            DiagnosticKind::BindingUnresolvedName,
        ),
        (
            "func check(pos cell: &mut Cell) writes(cell.missing) {}",
            DiagnosticKind::BindingUnresolvedName,
        ),
        ("func check(pos cell: &mut Cell) writes(external.value) {}", unsupported),
        (
            "func check(pos action: func(pos cell: &mut Cell) writes(missing)) {}",
            DiagnosticKind::BindingUnresolvedName,
        ),
    ] {
        assert!(
            errors(body).iter().any(|(found, _)| *found == kind),
            "{body}: {:?}",
            errors(body)
        );
    }
}

#[test]
fn a_body_changes_only_the_fields_that_its_clause_names() {
    assert_exceeded(
        r#"
            func direct(pos pair: &mut Pair) writes(pair.first) { pair.first.value = 1; pair.second.value = 1; }
            func deeper(pos pair: &mut Pair) writes(pair.first.value) { pair.first.value = 1; pair.first = { value = 2 }; }

            func borrowed(pos pair: &mut Pair) writes(pair.first)
            {
                let first = &mut pair.first;
                let second = &mut pair.second;

                first.value = 1;
                second.value = 1;
            }

            func called(pos pair: &mut Pair) writes(pair.first)
            {
                sets(&mut pair.first);
                first_of(pair).value = 1;
                sets(&mut pair.second);
            }

            func unlimited(pos pair: &mut Pair) writes(pair.first) { anything_in(pair); }

            func first_of(pos pair: &mut Pair) -> &mut Cell borrows(&mut pair.first) writes() { return &mut pair.first; }
            func anything_in(pos pair: &mut Pair) {}
        "#,
        &[
            "pair.second.value = 1",
            "pair.first = { value = 2 }",
            "second.value = 1",
            "sets(&mut pair.second)",
            "anything_in(pair)",
        ],
    );
}

#[test]
fn a_call_that_changes_a_field_leaves_the_rest_of_the_input_as_it_is() {
    assert_eq!(
        unproven_calls(
            &format!(
                r#"{DECLARATIONS}
                func high(pos value: i64) requires(value > 5) {{}}
                func first(pos pair: &mut Pair) writes(pair.first) {{ pair.first.value = 1; }}
                func whole(pos pair: &mut Pair) writes(pair) {{}}

                func caller(pos pair: &mut Pair) requires(pair.first.value > 5, pair.second.value > 5)
                {{
                    first(pair);
                    high(pair.second.value);
                    high(pair.first.value);
                    whole(pair);
                    high(pair.second.value);
                }}
            "#
            ),
            &[]
        ),
        ["high(pair.first.value)", "high(pair.second.value)"],
    );
}

#[test]
fn a_call_that_changes_what_a_stored_borrow_reaches_keeps_the_borrow() {
    assert_eq!(
        unproven_calls(
            &format!(
                r#"{DECLARATIONS}
                func one(pos value: i64) requires(value == 1) {{}}

                func fill(pos link: &mut Link) writes(link.target.value) ensures(link.target.value == 1)
                {{
                    link.target.value = 1;
                }}

                func replace(pos link: &mut Link) ensures(link.target.value == 1) {{ link.target.value = 1; }}

                func filled()
                {{
                    let mut cell: Cell = {{ value = 0 }};
                    let mut other: Cell = {{ value = 0 }};

                    {{
                        let mut link: Link = {{ target = &mut cell }};
                        fill(&mut link);
                    }}

                    one(cell.value);
                    one(other.value);
                }}

                func replaced()
                {{
                    let mut cell: Cell = {{ value = 0 }};

                    {{
                        let mut link: Link = {{ target = &mut cell }};
                        replace(&mut link);
                    }}

                    one(cell.value);
                }}
            "#
            ),
            &[]
        ),
        ["one(other.value)", "one(cell.value)"],
    );
}

#[test]
fn code_that_gets_a_returned_raw_pointer_changes_only_what_the_pointer_borrows() {
    for (clause, valid) in [
        ("borrows(buffer.pointer[buffer.count..buffer.capacity])", true),
        ("borrows(buffer.pointer)", true),
        ("borrows(buffer)", false),
        ("", false),
    ] {
        let application = compilation(&format!(
            r#"
                trusted module app;

                using core.memory;

                struct Buffer
                    requires(self.count <= self.capacity)
                {{
                    pointer: DataPointer<u8>;
                    mut capacity: usize;
                    mut count: usize;
                }}

                @link(name = "native")
                @symbol(name = "spare")
                extern trusted func spare(pos buffer: &mut Buffer) -> DataPointer<u8>
                    {clause}
                    writes()
                    uses(raw_memory);

                @link(name = "native")
                @symbol(name = "fill")
                extern trusted func fill(pos destination: DataPointer<u8>) uses(raw_memory);

                trusted func run(pos buffer: &mut Buffer)
                    requires(buffer.capacity == 8)
                    ensures(buffer.capacity == 8)
                    uses(raw_memory)
                {{
                    let destination = trusted spare(buffer);
                    trusted fill(destination);
                }}
            "#
        ));

        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{clause}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingPostconditionNotProven);
        }
    }
}

const STATICS: &str = r#"
    struct Stats { hits: core.atomic.Atomic<usize>; misses: core.atomic.Atomic<usize>; }

    static OTHER: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);
    static STATS: Stats = { hits = core.atomic.initialize<usize>(0), misses = core.atomic.initialize<usize>(0) };
    static LENT: &core.atomic.Atomic<usize> = &COUNT;

    func bump(pos cell: &core.atomic.Atomic<usize>) writes(cell) { core.atomic.store<usize, 0>(cell, 1); }
    func one() writes(COUNT) { bump(&COUNT); }
"#;

#[test]
fn a_body_changes_only_the_parts_of_statics_that_its_clause_names() {
    for (clause, call, valid) in [
        ("COUNT", "bump(&COUNT)", true),
        ("app.COUNT", "bump(&COUNT)", true),
        ("(COUNT)", "bump(&COUNT)", true),
        ("OTHER", "bump(&COUNT)", false),
        ("external", "bump(&COUNT)", false),
        ("STATS", "bump(&STATS.hits)", true),
        ("app.STATS.hits", "bump(&STATS.hits)", true),
        ("STATS.hits", "bump(&STATS.misses)", false),
        ("OTHER", "bump(LENT)", false),
        ("LENT", "bump(LENT)", true),
        ("COUNT", "one()", true),
        ("COUNT, OTHER", "one()", true),
        ("OTHER", "one()", false),
        ("external", "one()", false),
        ("COUNT", "shows(&{ value = 1 })", false),
        ("COUNT", "anything(&mut { value = 1 })", false),
    ] {
        let body = format!("{STATICS} func check() writes({clause}) {{ {call}; }}");

        let expected: &[&str] = if valid {
            &[]
        } else {
            &[call]
        };

        assert_exceeded(&body, expected);
    }
}

#[test]
fn a_const_function_names_no_static_in_its_write_set() {
    assert_eq!(
        errors("const func outside(pos cell: &mut Cell) writes(cell, COUNT) {}"),
        [(DiagnosticKind::CheckingConstantWritesOutside, "COUNT".to_owned())]
    );
}

#[test]
fn a_write_set_with_an_unknown_or_wrong_static_name_is_rejected() {
    for (entry, kind, name) in [
        ("app.MISSING", DiagnosticKind::BindingUnresolvedName, "MISSING"),
        ("STATS.missing", DiagnosticKind::BindingUnresolvedName, "missing"),
        ("LIMIT", DiagnosticKind::BindingWrongNameKind, "LIMIT"),
        ("TABLE", DiagnosticKind::BindingGenericArgumentCountMismatch, "TABLE"),
    ] {
        let body = format!(
            r#"
            {STATICS}
            const LIMIT: usize = 3;
            static TABLE<const SIZE: usize>: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(SIZE);
            func check() writes({entry}) {{}}
            "#
        );

        assert_eq!(errors(&body), [(kind, name.to_owned())], "{entry}");
    }
}
