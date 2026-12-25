use crate::test_support::{
    compilation, source_callable_body_key, source_function_body_key, source_trait_callable_fulfillment_body_key,
    source_type_callable_member_body_key,
};
use bray_bound_tree::SemanticSelection;
use bray_diagnostics::DiagnosticKind;

use bray_symbols::TypeData;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn successive_returned_views_retain_their_own_borrow_capabilities() {
    let compilation = compilation(
        r#"module app;

        using core.memory;

        struct Holder
        {
            pointer: DataPointer<u8>;
            mut value: u8;
        }
        func holder_value(pos holder: &Holder) -> &u8 { return &holder.value; }
        func equal(pos value: &u8, pos expected: u8) -> bool { return value == expected; }
        func probe()
        {
            let mut holder: Holder = { pointer = core.memory.null<u8>(), value = 1 };
            assert(equal(holder_value(&holder), 1));
            holder.value = 2;
            assert(equal(holder_value(&holder), 2));
        }
        "#,
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "probe");

    assert!(lowered.diagnostics().is_empty(), "{:?}", lowered.diagnostics());

    assert!(lowered.value().is_some());
}

#[test]
fn mutable_receiver_authority_reaches_mutable_projected_fields() {
    let compilation = compilation(concat!(
        "module app;\n",
        "trait Writer\n",
        "{\n",
        "    mut func write(pos value: i32);\n",
        "}\n",
        "struct Wrapper<Sink>\n",
        "{\n",
        "    mut sink: Sink;\n",
        "}\n",
        "impl Wrapper<Sink>\n",
        "{\n",
        "    mut func forward()\n",
        "        with(Sink: Writer)\n",
        "    {\n",
        "        self.sink.write(1);\n",
        "    }\n",
        "}\n",
    ));

    let key = source_type_callable_member_body_key(&compilation, "forward");

    let selections = compilation
        .semantic_selections(key.clone())
        .unwrap_or_else(|error| panic!("method selection must publish: {error:?}"));

    assert!(selections.diagnostics().is_empty(), "{:?}", selections.diagnostics());

    assert!(selections.value().entries().iter().any(|entry| {
        matches!(
            entry.selection(),
            SemanticSelection::Call(call) if call.resolution().trait_dispatch().is_some()
        )
    }));
}

#[test]
fn implicit_call_reborrows_preserve_local_borrow_values() {
    for body in [
        r#"increment(counter);
    increment(counter);"#,
        r#"let local: &mut Counter = counter;

    increment(local);
    increment(local);"#,
        r#"let local: &mut Counter = counter;
    let mut n: usize = 2;

    while n != 0
    {
        increment(local);
        n -= 1;
    }"#,
        r#"let local: &mut Counter = unchanged(counter);

    increment(local);
    increment(local);"#,
        r#"increment(unchanged(counter));
    increment(unchanged(counter));"#,
        r#"let slot: Slot = Slot
    {
        value = counter
    };

    increment(slot.value);
    increment(slot.value);"#,
        r#"let local: &mut Counter = counter;

    increment(counter = local);
    increment(counter = local);"#,
        r#"let local: &mut Counter = counter;
    let operation: func(pos counter: &mut Counter) = increment;

    operation(local);
    operation(local);"#,
        r#"let mut local: &mut Counter = counter;

    increment(&mut local.*);
    increment(&mut local.*);"#,
        r#"let mut local: &mut Counter = counter;
    let outer: &mut &mut Counter = &mut local;

    nested(outer);
    nested(outer);"#,
        r#"let local: &mut Counter = counter;

    generic(local);
    generic(local);"#,
        r#"let mut fresh: Counter = Counter
    {
        value = 0
    };

    take(&mut fresh);
    increment(&mut fresh);"#,
    ] {
        let source = format!(
            r#"module app;

struct Counter
{{
    mut value: usize;
}}

func increment(pos counter: &mut Counter)
{{
    counter.value += 1;
}}

struct Slot
{{
    value: &mut Counter;
}}

func unchanged(pos counter: &mut Counter) -> &mut Counter
{{
    return counter;
}}

func nested(pos counter: &mut &mut Counter)
{{
}}

func generic<T>(pos value: &mut T)
{{
}}

func take<T>(pos value: T) with(disposable<T>())
{{
}}

func run(pos counter: &mut Counter)
{{
    {body}
}}
"#
        );

        let compilation = compilation(&source);
        let key = source_function_body_key(&compilation, "run");

        let flow = compilation.lowered_unit(key.clone()).expect("call reborrow flow");

        assert!(!flow.diagnostics().has_errors(), "{body}: {:?}", flow.diagnostics());

        let lowered = compilation.lowered_unit(key).expect("call reborrow lowering");

        assert!(!lowered.diagnostics().has_errors(), "{body}: {:?}", lowered.diagnostics());

        let mir = crate::test_support::lowered_mir(&lowered);

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        for operation in mir.operations() {
            let bray_ir::MirOperationKind::Borrow { place, .. } = operation.kind() else {
                continue;
            };

            let result = mir
                .value(operation.result().expect("fixture `result` call must succeed"))
                .expect("fixture `value` call must succeed");

            let ty = values.type_data(result.ty());

            assert!(
                matches!(ty, TypeData::Borrow { target, .. } if *target == place.ty()),
                "borrow must preserve the reached layer: {body}: {operation:?}",
            );
        }
    }
}

#[test]
fn implicit_call_reborrows_preserve_owned_transfers_and_escaped_loans() {
    let moved = DiagnosticKind::CheckingUseOfMovedStorage;
    let conflict = DiagnosticKind::CheckingConflictingBorrow;

    for (body, expected) in [
        (
            r#"let local: &mut Counter = counter;
    let moved: &mut Counter = local;

    increment(local);"#,
            moved,
        ),
        (
            r#"let local: &mut Counter = counter;

    take(local);
    increment(local);"#,
            moved,
        ),
        (
            r#"take(counter);
    increment(counter);"#,
            moved,
        ),
        (
            r#"let local: &mut Counter = counter;
    let escaped: &mut Counter = unchanged(local);

    increment(local);
    increment(escaped);"#,
            conflict,
        ),
    ] {
        let source = format!(
            r#"module app;

struct Counter
{{
    mut value: usize;
}}

func increment(pos counter: &mut Counter)
{{
    counter.value += 1;
}}

func take<T>(pos value: T) with(disposable<T>())
{{
}}

func unchanged(pos counter: &mut Counter) -> &mut Counter
{{
    return counter;
}}

func run(pos counter: &mut Counter)
{{
    {body}
}}
"#
        );

        let compilation = compilation(&source);

        assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), expected);
    }
}

#[test]
fn implicit_call_reborrows_reject_overlapping_arguments() {
    for body in [
        "pair(counter, counter);",
        r#"let local: &mut Counter = counter;

    pair(local, local);"#,
        r#"let mut local: &mut Counter = counter;

    pair(local, local);"#,
        r#"let mut slot: Slot = Slot
    {
        value = counter
    };

    pair(slot.value, slot.value);"#,
    ] {
        let source = format!(
            r#"module app;

struct Counter
{{
    mut value: usize;
}}

struct Slot
{{
    mut value: &mut Counter;
}}

func pair(pos first: &mut Counter, pos second: &mut Counter)
{{
}}

func run(pos counter: &mut Counter)
{{
    {body}
}}
"#
        );

        let compilation = compilation(&source);

        assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingConflictingBorrow);
    }
}

#[test]
fn string_comparison_borrows_its_left_operand_while_the_right_one_runs() {
    let source = |comparison: &str| {
        format!(
            r#"module app;

struct Name
{{
    mut text: string;
}}

func change(pos name: &mut Name) -> string
{{
    name.text = "after";

    return "before";
}}

func run(pos name: &mut Name) -> bool
{{
    return {comparison};
}}
"#
        )
    };

    for comparison in ["name.text == change(name)", "name.text != change(name)"] {
        let compilation = compilation(&source(comparison));

        assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingConflictingBorrow);
    }

    let compilation = compilation(&source("change(name) == name.text"));

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn implicit_call_reborrows_preserve_field_authority_and_disjointness() {
    for (body, expected) in [
        (
            r#"func run(pos slots: &mut Slots)
{
    pair(slots.first, slots.second);
    pair(slots.first, slots.second);
}"#,
            None,
        ),
        (
            r#"func run(pos slots: &mut Slots)
{
    slots.first.fixed = 1;
}"#,
            Some(DiagnosticKind::CheckingMissingMutationAuthority),
        ),
        (
            r#"func run(pos slots: &Slots)
{
    pair(slots.first, slots.second);
}"#,
            Some(DiagnosticKind::CheckingMissingMutationAuthority),
        ),
    ] {
        let source = format!(
            r#"module app;

struct Counter
{{
    mut value: usize;
    fixed: usize;
}}

struct Slots
{{
    first: &mut Counter;
    second: &mut Counter;
}}

func pair(pos first: &mut Counter, pos second: &mut Counter)
{{
    first.value += 1;
    second.value += 1;
}}

{body}
"#
        );

        let compilation = compilation(&source);
        let key = source_function_body_key(&compilation, "run");

        let flow = compilation.lowered_unit(key.clone()).expect("field reborrow flow");

        if let Some(expected) = expected {
            assert!(flow.diagnostics().has_errors(), "{body}");
            assert_goal_state_diagnostic_kind(flow.diagnostics(), expected);
        } else {
            assert!(!flow.diagnostics().has_errors(), "{body}: {:?}", flow.diagnostics());

            let lowered = compilation.lowered_unit(key).expect("disjoint field reborrows lower");

            assert!(!lowered.diagnostics().has_errors(), "{body}: {:?}", lowered.diagnostics());
        }
    }
}

#[test]
fn mutable_borrow_receivers_reborrow_for_mutable_methods() {
    let compilation = compilation(concat!(
        "module app;\n",
        "trait Writer\n",
        "{\n",
        "    mut func write(pos value: i32);\n",
        "}\n",
        "func forward<Sink>(pos sink: &mut Sink)\n",
        "    with(Sink: Writer)\n",
        "{\n",
        "    sink.write(1);\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let selections = compilation
        .semantic_selections(key.clone())
        .unwrap_or_else(|error| panic!("borrowed receiver selection must publish: {error:?}"));

    assert!(selections.diagnostics().is_empty(), "{:?}", selections.diagnostics());

    let lowered = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("borrowed receiver call must lower: {error:?}"));

    assert!(lowered.diagnostics().is_empty(), "{:?}", lowered.diagnostics());
}

#[test]
fn mutable_trait_fulfillment_receivers_authorize_field_assignment() {
    let compilation = compilation(concat!(
        "module app;\n",
        "trait Swappable\n",
        "{\n",
        "    mut func swap();\n",
        "}\n",
        "struct Pair\n",
        "{\n",
        "    mut left: i32;\n",
        "    mut right: i32;\n",
        "}\n",
        "impl PairSwappable = Pair(Swappable)\n",
        "{\n",
        "    mut func swap()\n",
        "    {\n",
        "        let left: i32 = self.left;\n",
        "\n",
        "        self.left = self.right;\n",
        "        self.right = left;\n",
        "    }\n",
        "}\n",
    ));

    let key = source_trait_callable_fulfillment_body_key(&compilation, "swap");

    let flow = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("fulfillment storage flow must publish: {error:?}"));

    assert!(
        flow.diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.kind() != DiagnosticKind::CheckingMissingMutationAuthority),
        "{flow:?}"
    );
}

#[test]
fn explicit_receiver_loans_are_reused_and_still_cover_argument_evaluation() {
    for (argument, valid) in [("1", true), ("touch(&mut counter)", false)] {
        let source = format!(
            r#"
            module app;
            trait Writer {{ mut func write(pos value: i32); }}
            struct Counter {{ mut value: i32; }}
            impl Counter(Writer) {{ mut func write(pos value: i32) {{ self.value = value; }} }}
            func touch(pos counter: &mut Counter) -> i32 {{ counter.value = 3; return 2; }}
            func caller() {{
                let mut counter = Counter {{ value = 0 }};
                (&mut counter)(Writer).write({argument});
                (&mut counter)(Writer).write(4);
            }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, &source);

        if valid {
            let lowered = crate::test_support::source_function_lowering(&application, "caller");

            assert!(lowered.value().is_some(), "{lowered:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingConflictingBorrow);
        }
    }
}

#[test]
fn a_borrow_stored_behind_a_reference_protects_its_place() {
    let application = compilation(
        r#"
        module app;
        struct Cell { mut value: bool; }
        struct Slot { mut cell: &Cell; }
        func test(pos slot: &mut Slot, pos other: &mut Cell) -> bool {
            slot.cell = &other.*;
            let stored: &Cell = slot.cell;
            other.value = false;
            return stored.value;
        }
    "#,
    );

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), DiagnosticKind::CheckingConflictingBorrow);
}

#[test]
fn a_mutable_borrow_behind_a_reference_is_never_in_use_twice() {
    for (body, allowed) in [
        (
            "let first = slot.cell; let second = slot.cell; first.value = true; second.value = false;",
            false,
        ),
        ("let first = slot.cell; slot.cell.value = false; first.value = true;", false),
        (
            "let first = slot.cell; first.value = true; let second = slot.cell; second.value = false;",
            true,
        ),
    ] {
        let application = compilation(&format!(
            r#"
            module app;
            struct Cell {{ mut value: bool; }}
            struct Slot {{ mut cell: &mut Cell; }}
            func test(pos slot: &mut Slot) {{ {body} }}
            func hand_on(pos slot: &mut Slot) -> &mut Cell executes(pure, total) {{ return slot.cell; }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        if allowed {
            assert!(!diagnostics.has_errors(), "{body}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingConflictingBorrow);
        }
    }
}

#[test]
fn a_shared_borrow_never_becomes_a_mutable_one() {
    for (operand, ty, allowed) in [
        ("shared.*", "Item", false),
        ("shared", "&Item", true),
        ("mutable.*", "Item", true),
        ("slot.item.*", "Item", false),
        ("slot.item", "&Item", true),
    ] {
        let application = compilation(&format!(
            r#"
            module app;

            struct Item {{ mut id: i32; }}
            struct Slot<T> {{ mut item: T; }}

            func caller(pos item: &Item, pos changed: &mut Item, pos slot: &mut Slot<&Item>)
            {{
                let mut shared: &Item = item;
                let mutable: &mut Item = changed;
                let taken: &mut {ty} = &mut {operand};
            }}"#
        ));

        let diagnostics = application.check_diagnostics();

        if allowed {
            assert!(!diagnostics.has_errors(), "{operand}, {ty}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingMissingMutationAuthority);
        }
    }
}
