use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    trusted module app;

    using core.memory;

    struct Bytes { mut count: usize; }
    struct Slot { mut item: &Bytes; }
    struct Raw { mut address: DataPointer<Bytes>; }

    func apart(pos item: &Bytes, pos slot: &Slot)
        requires(isolated(storage = item.*, from = slot))
    {
    }

    func apart_raw(pos item: &Bytes, pos raw: &Raw)
        requires(isolated(storage = item.*, from = raw))
    {
    }

    func apart_number(pos item: &Bytes, pos number: &usize)
        requires(isolated(storage = item.*, from = number))
    {
    }

    func apart_size(pos item: &Bytes, pos size: usize)
        requires(isolated(storage = item.*, from = size))
    {
    }

    func only_here(pos item: &Bytes)
        requires(isolated(storage = item.*, from = external))
    {
    }
"#;

fn checked(source: &str) -> Compilation {
    compilation(&format!("{DECLARATIONS}{source}"))
}

fn assert_accepted(source: &str) {
    let application = checked(source);
    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
}

fn assert_not_isolated(source: &str) {
    assert_goal_state_diagnostic_kind(checked(source).check_diagnostics(), DiagnosticKind::CheckingIsolationNotProven);
}

#[test]
fn storage_of_the_body_is_isolated_until_something_borrows_it() {
    assert_accepted(
        "func separate(pos slot: &Slot) { let item: Bytes = { count = 1 }; let reference = &item; apart(reference, slot); }",
    );

    assert_not_isolated(
        "func stored() { let item: Bytes = { count = 1 }; let slot: Slot = { item = &item }; apart(&item, &slot); }",
    );

    assert_accepted(
        "func replaced(pos other: &Bytes)
        {
            let item: Bytes = { count = 1 };
            let slot: Slot = { item = other };

            apart(&item, &slot);
        }",
    );
}

#[test]
fn an_input_is_isolated_only_when_its_type_or_the_declaration_says_it() {
    let pass = |item: &str, slot: &str, clauses: &str| {
        format!("func pass(pos item: {item}, pos slot: {slot}) {clauses} {{ apart(&item.*, slot); }}")
    };

    assert_not_isolated(&pass("&Bytes", "&Slot", ""));
    assert_accepted(&pass("&mut Bytes", "&Slot", ""));
    assert_accepted(&pass("&Bytes", "&Slot", "requires(isolated(storage = item.*, from = slot))"));
    assert_not_isolated(&pass("&Bytes", "&Slot", "requires(isolated(storage = slot.*, from = item))"));

    // What a call promises to store says nothing about what was there before.
    assert_not_isolated(&pass("&Bytes", "&Slot", "ensures(isolated(storage = item.*, from = slot))"));

    // The reference can lead to the count of the item.
    assert_not_isolated("func number(pos item: &Bytes, number: &usize) { apart_number(item, number); }");
    assert_accepted("func number(pos item: &mut Bytes, number: &usize) { apart_number(&item.*, number); }");
    assert_accepted("func size(pos item: &Bytes, size: usize) { apart_size(item, size); }");
}

#[test]
fn a_requirement_ends_when_the_body_may_have_stored_a_borrow() {
    assert_not_isolated(
        "func changed(pos item: &Bytes, pos slot: &mut Slot, other: &Bytes)
            requires(isolated(storage = item.*, from = slot))
        {
            slot.item = other;

            apart(item, &slot.*);
        }",
    );
}

#[test]
fn a_value_without_a_known_origin_can_lead_anywhere() {
    let application = checked(
        "extern trusted func found() -> &Bytes borrows();

        func pass(pos slot: &Slot) { apart(trusted found(), slot); }",
    );

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), DiagnosticKind::CheckingIsolationNotProven);
}

#[test]
fn an_exclusive_borrow_says_nothing_about_raw_pointers() {
    assert_not_isolated("func pass(pos item: &mut Bytes, pos raw: &Raw) { apart_raw(&item.*, raw); }");

    assert_accepted("func own(pos raw: &Raw) { let item: Bytes = { count = 1 }; apart_raw(&item, raw); }");
}

#[test]
fn storage_is_isolated_from_the_outside_until_it_is_stored_there() {
    assert_accepted("func own() { let item: Bytes = { count = 1 }; only_here(&item); }");
    assert_not_isolated("func pass(pos item: &Bytes) { only_here(item); }");

    assert_accepted(
        "func pass(pos item: &Bytes) requires(isolated(storage = item.*, from = external)) { only_here(item); }",
    );
}

#[test]
fn an_implementation_requires_no_isolation_that_its_trait_does_not() {
    let source = |clause: &str| {
        format!(
            r#"
            trait Keeps
            {{
                func keep(pos item: &Bytes, pos slot: &Slot) {clause};
            }}

            struct Keeper {{}}

            impl KeeperKeeps = Keeper(Keeps)
            {{
                func keep(pos item: &Bytes, pos slot: &Slot)
                    requires(isolated(storage = item.*, from = slot))
                {{
                }}
            }}
            "#
        )
    };

    assert_accepted(&source("requires(isolated(storage = item.*, from = slot))"));

    assert_goal_state_diagnostic_kind(
        checked(&source("")).check_diagnostics(),
        DiagnosticKind::CheckingIncompatibleTraitFulfillment,
    );
}

#[test]
fn a_callable_value_keeps_what_its_calls_require() {
    let source =
        |clause: &str| format!("func give() {{ let call: func(pos item: &Bytes, pos slot: &Slot) {clause} = apart; }}");

    assert_accepted(&source("requires(isolated(storage = item.*, from = slot))"));

    assert_goal_state_diagnostic_kind(
        checked(&source("")).check_diagnostics(),
        DiagnosticKind::CheckingIncompatibleExpressionType,
    );
}

#[test]
fn a_postcondition_does_not_count_on_what_was_isolated_before() {
    let source = |item: &str, clause: &str| {
        format!(
            "const func is_apart(pos item: &Bytes, pos slot: &Slot) -> bool
                requires(isolated(storage = item.*, from = slot))
            {{
                return true;
            }}

            func replace(pos item: {item}, pos slot: &mut Slot, other: &Bytes)
                {clause}
                ensures(is_apart(&item.*, &slot.*))
            {{
                slot.item = other;
            }}"
        )
    };

    assert_not_isolated(&source("&Bytes", "requires(isolated(storage = item.*, from = slot))"));
    assert_not_isolated(&source("&mut Bytes", ""));
}

#[test]
fn storage_of_the_body_never_leads_to_an_input() {
    assert_accepted("func pass(pos item: &Bytes) { let number: usize = 1; apart_number(item, &number); }");

    // What the storage of the body holds can still lead there.
    assert_not_isolated("func pass(pos item: &Bytes) { let slot: Slot = { item = item }; apart(item, &slot); }");
}

#[test]
fn only_the_borrowed_part_of_a_value_is_reached() {
    let borrow = |part: &str| {
        format!(
            "struct Pair {{ left: Bytes; right: Bytes; }}

            func pass()
            {{
                let pair: Pair = {{ left = {{ count = 1 }}, right = {{ count = 2 }} }};
                let slot: Slot = {{ item = &pair.left }};

                apart(&pair.{part}, &slot);
            }}"
        )
    };

    assert_accepted(&borrow("right"));
    assert_not_isolated(&borrow("left"));
}

#[test]
fn the_storage_of_a_parameter_is_new_in_each_call() {
    assert_accepted(
        "func own(pos item: Bytes, pos slot: &Slot) requires(isolated(storage = item, from = slot)) {}

        func pass(pos slot: &Slot) { let item: Bytes = { count = 1 }; own(item, slot); }",
    );
}

#[test]
fn storage_owned_through_a_box_is_not_known_to_be_isolated() {
    assert_not_isolated(
        "func pass(pos slot: &Slot) { let item: box[Heap] Bytes = box[Heap](Bytes { count = 1 }); apart(&item.*, slot); }",
    );
}

#[test]
fn a_store_through_a_raw_pointer_ends_a_required_isolation() {
    let is_isolated = |body: &str| {
        let application = checked(&format!(
            "struct Table {{ mut first: DataPointer<Raw>; }}

            func apart_table(pos item: &Bytes, pos table: &Table)
                requires(isolated(storage = item.*, from = table)) {{}}

            trusted func store(pos item: &Bytes, pos table: &Table, other: DataPointer<Bytes>) uses(raw_memory)
                requires(isolated(storage = item.*, from = table))
            {{ {body} }}"
        ));

        // What the store itself requires doesn't matter here.
        application
            .check_diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.kind() != DiagnosticKind::CheckingIsolationNotProven)
    };

    assert!(is_isolated("apart_table(item, table); trusted table.first.*.address = other;"));
    assert!(!is_isolated("trusted table.first.*.address = other; apart_table(item, table);"));
}

#[test]
fn a_reference_in_an_input_leads_to_other_storage_than_the_input() {
    let pass = |owner: &str, requirement: &str| {
        format!("func pass(pos owner: {owner}, pos slot: &Slot) {requirement} {{ apart(owner.item, slot); }}")
    };

    for (owner, whole) in [
        ("&mut Slot", "owner.*"),
        ("&Slot", "owner.*"),
        ("Slot", "owner"),
    ] {
        assert_not_isolated(&pass(owner, ""));
        assert_not_isolated(&pass(owner, &format!("requires(isolated(storage = {whole}, from = slot))")));
        assert_accepted(&pass(owner, "requires(isolated(storage = owner.item.*, from = slot))"));
    }
}

#[test]
fn a_changed_reference_ends_what_is_required_of_the_storage_behind_it() {
    assert_not_isolated(
        "func pass(pos owner: &mut Slot, pos slot: &Slot)
            requires(isolated(storage = owner.item.*, from = slot))
        {
            owner.item = slot.item;

            apart(owner.item, slot);
        }",
    );
}

#[test]
fn a_raw_pointer_given_to_outside_code_ends_the_isolation_of_storage_of_the_body() {
    assert_not_isolated(
        "extern trusted func publish(pos pointer: DataPointer<Bytes>) writes(external);

        func pass()
        {
            let item: Bytes = { count = 1 };

            publish(core.memory.address_of<Bytes>(&item));
            only_here(&item);
        }",
    );
}

#[test]
fn a_generic_input_passes_on_a_required_isolation() {
    assert_accepted(
        "func apart_any<T>(pos item: &Bytes, pos slot: &mut T) requires(isolated(storage = item.*, from = slot)) {}

        func pass<T>(pos item: &Bytes, pos slot: &mut T) requires(isolated(storage = item.*, from = slot))
        { apart_any<T>(item, slot); }",
    );
}
