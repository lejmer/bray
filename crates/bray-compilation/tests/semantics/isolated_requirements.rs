use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    trusted module app;

    using core.memory;

    trusted predicate witnessed();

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
        "@link(name = \"native\") @symbol(name = \"found\") extern trusted func found() -> &Bytes borrows();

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
fn memory_owned_through_a_box_is_isolated_like_the_storage_of_the_box() {
    let owned = |body: &str| {
        format!("func pass(pos slot: &mut Slot) {{ let item: box Bytes = box(Bytes {{ count = 1 }}); {body} }}")
    };

    assert_accepted(&owned("apart(&item.*, &slot.*);"));
    assert_not_isolated(&owned("let other: Slot = { item = &item.* }; apart(&item.*, &other);"));

    // A raw pointer or a reference can lead to the memory that a caller hands over in a box.
    assert_not_isolated("func pass(pos raw: &Raw, item: box Bytes) { apart_raw(&item.*, raw); }");

    assert_not_isolated(
        "func pass(pos address: DataPointer<Bytes>, item: box Bytes)
        {
            aside(address, &item.*);
        }

        func aside(pos address: DataPointer<Bytes>, pos item: &Bytes)
            requires(isolated(storage = address.*, from = item)) {}",
    );
}

#[test]
fn a_box_with_a_copy_of_the_content_does_not_keep_a_required_isolation() {
    let pass = |change: &str| {
        format!(
            "struct Holder {{ mut item: box usize; }}

            func replace(pos holder: &mut Holder, pos other: box usize) {{ holder.item = other; }}

            func apart_size_of(pos item: &usize, pos raw: &Raw)
                requires(isolated(storage = item.*, from = raw)) {{}}

            func pass(pos holder: &mut Holder, pos raw: &Raw, mut other: box usize)
                requires(isolated(storage = holder.*, from = raw))
            {{
                {change}

                apart_size_of(&holder.item.*, raw);
            }}"
        )
    };

    assert_accepted(&pass(""));

    for change in [
        "holder.item = other;",
        "let place = &mut holder.item; place.* = other;",
        "replace(holder, other);",
        "let address = core.memory.address_of_mut<box usize>(&mut holder.item); address.* = other;",
    ] {
        assert_not_isolated(&pass(&format!("other.* = holder.item.*; {change}")));
    }
}

#[test]
fn a_replaced_box_behind_another_reference_does_not_keep_an_isolation() {
    let holders = "struct Holder { mut item: box usize; }
        struct Outer { mut holder: &mut Holder; }

        func apart_inside(pos outer: &mut Outer, pos raw: &Raw)
            requires(isolated(storage = outer.holder.item.*, from = raw)) {}";

    let replace = "other.* = outer.holder.item.*; outer.holder.item = other;";

    let call = |change: &str| {
        format!(
            "{holders}

            func pass(pos outer: &mut Outer, pos raw: &Raw, mut other: box usize)
                requires(isolated(storage = outer.holder.item.*, from = raw))
            {{
                {change}

                apart_inside(outer, raw);
            }}"
        )
    };

    let promise = |change: &str| {
        format!(
            "{holders}

            func pass(pos outer: &mut Outer, pos raw: &Raw, mut other: box usize)
                requires(isolated(storage = outer.holder.item.*, from = raw))
                ensures(isolated(storage = outer.holder.item.*, from = raw))
            {{
                {change}
            }}"
        )
    };

    assert_accepted(&call(""));
    assert_not_isolated(&call(replace));

    assert_accepted(&promise(""));

    assert_goal_state_diagnostic_kind(
        checked(&promise(replace)).check_diagnostics(),
        DiagnosticKind::CheckingIsolationPromiseNotProven,
    );
}

#[test]
fn a_method_can_require_isolation_of_memory_that_its_receiver_owns() {
    let start = |inputs: &str, requirement: &str, body: &str| {
        format!(
            "struct Buffer {{ mut value: box Bytes; mut spare: box Bytes; }}

            impl Buffer
            {{
                mut func fill(pos source: &Slot) requires(isolated(storage = self.value.*, from = source)) {{}}

                func compare(pos source: &Slot) requires(isolated(storage = self.value.*, from = source)) {{}}

                mut func replace(value: box Bytes) {{ self.value = value; }}
            }}

            func start({inputs}) {requirement} {{ {body} }}"
        )
    };

    let local = "let mut buffer: Buffer = { value = box(Bytes { count = 1 }), spare = box(Bytes { count = 1 }) };";

    assert_accepted(&start("pos source: &Slot", "", &format!("{local} buffer.fill(source);")));
    assert_accepted(&start("pos buffer: &mut Buffer, pos source: &Slot", "", "buffer.fill(source);"));

    assert_not_isolated(&start(
        "",
        "",
        &format!("{local} let source: Slot = {{ item = &buffer.value.* }}; buffer.compare(&source);"),
    ));

    // A raw pointer can lead into the memory, so the caller has to say that it doesn't.
    let raw = "struct Raws { mut address: DataPointer<Bytes>; }
        impl Buffer { mut func fill_raw(pos raw: &Raws) requires(isolated(storage = self.value.*, from = raw)) {} }";

    let raw = |requirement: &str, body: &str| {
        let inputs = "pos buffer: &mut Buffer, pos raw: &Raws, mut other: box Bytes";

        format!("{raw}{}", start(inputs, requirement, body))
    };

    for storage in ["buffer.*", "buffer.value.*"] {
        let requirement = format!("requires(isolated(storage = {storage}, from = raw))");

        assert_accepted(&raw(&requirement, "buffer.fill_raw(raw);"));

        for change in [
            "buffer.value = other;",
            "buffer.replace(value = other);",
            "let place = &mut buffer.value; place.* = other;",
        ] {
            assert_not_isolated(&raw(&requirement, &format!("{change} buffer.fill_raw(raw);")));
        }
    }

    assert_not_isolated(&raw("", "buffer.fill_raw(raw);"));

    // Another part of the owner says nothing about the memory.
    assert_not_isolated(&raw(
        "requires(isolated(storage = buffer.spare.*, from = raw))",
        "buffer.fill_raw(raw);",
    ));
}

#[test]
fn a_change_of_other_storage_keeps_a_required_isolation() {
    assert_accepted(
        "struct Lent { mut target: &mut Bytes; }

        func pass(pos lent: Lent, pos raw: &Raw, pos number: &mut usize)
            requires(isolated(storage = lent.target.*, from = raw))
        {
            number.* = 2;

            apart_raw(&lent.target.*, raw);
        }",
    );
}

#[test]
fn a_borrow_of_a_moved_box_reaches_what_the_box_contained_before() {
    let pass = |borrowed: &str| {
        format!(
            "struct Positive requires(self.count > 0) {{ count: usize; }}

            func use_it(pos positive: &Positive) {{}}

            func pass(pos given: box Bytes)
            {{
                let positive: Positive = {{ count = 1 }};
                let spare: box Bytes = box(Bytes {{ count = 1 }});
                let local = given;
                let other: Slot = {{ item = {borrowed} }};

                use_it(&positive);
                apart(&local.*, &other);
            }}"
        )
    };

    assert_accepted(&pass("&spare.*"));
    assert_not_isolated(&pass("&local.*"));
}

#[test]
fn memory_that_an_input_owns_through_a_box_keeps_a_required_isolation() {
    let pass = |requirement: &str, change: &str| {
        format!(
            "struct Holder {{ mut item: box Bytes; }}

            func pass(pos holder: &mut Holder, pos raw: &Raw, mut other: box Bytes) {requirement}
            {{
                {change}

                apart_raw(&holder.item.*, raw);
            }}"
        )
    };

    let whole = "requires(isolated(storage = holder.*, from = raw))";
    let memory = "requires(isolated(storage = holder.item.*, from = raw))";

    for requirement in [whole, memory] {
        assert_accepted(&pass(requirement, ""));

        // The requirement says nothing about memory that the holder owns only later, also when its content is the same.
        assert_not_isolated(&pass(requirement, "holder.item = other;"));

        assert_not_isolated(&pass(requirement, "other.*.count = holder.item.*.count; holder.item = other;"));
    }

    assert_not_isolated(&pass("", ""));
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
        "@link(name = \"native\") @symbol(name = \"publish\") extern trusted func publish(pos pointer: DataPointer<Bytes>) writes(external);

        func pass()
        {
            let item: Bytes = { count = 1 };

            publish(core.memory.address_of<Bytes>(&item));
            only_here(&item);
        }",
    );
}

#[test]
fn storage_that_others_can_change_passes_on_no_required_isolation() {
    // A type parameter can stand for a type with guarded storage behind a shared borrow, which another thread can change.
    for (types, slot, valid) in [
        ("", "&mut Slot", true),
        ("", "&mut Owner", false),
        ("<T>", "&mut T", false),
    ] {
        let source = format!(
            "struct Guard {{ link: core.memory.Guarded<&Bytes>; }}
            struct Owner {{ mut guard: &Guard; }}

            func apart_there{types}(pos item: &Bytes, pos slot: {slot}) requires(isolated(storage = item.*, from = slot)) {{}}

            func pass{types}(pos item: &Bytes, pos slot: {slot}) requires(isolated(storage = item.*, from = slot))
            {{ apart_there{types}(item, slot); }}"
        );

        if valid {
            assert_accepted(&source);
        } else {
            assert_not_isolated(&source);
        }
    }
}

#[test]
fn a_required_isolation_names_storage_behind_a_reference_in_an_input() {
    let link = |requirement: &str, body: &str| {
        format!(
            "func link(pos slot: &Slot, pos other: &Slot) requires(isolated(storage = slot.item.*, from = other)) {{}}

            func pass(pos slot: &Slot, pos other: &Slot) {requirement} {{ {body} }}"
        )
    };

    assert_accepted(&link(
        "requires(isolated(storage = slot.item.*, from = other))",
        "link(slot, other);",
    ));

    assert_not_isolated(&link(
        "requires(isolated(storage = slot.*, from = other))",
        "link(slot, other);",
    ));

    assert_not_isolated(&link(
        "",
        "let item: Bytes = { count = 1 };
        let first: Slot = { item = &item };
        let second: Slot = { item = &item };

        link(&first, &second);",
    ));
}

#[test]
fn an_address_that_other_code_got_can_come_back_in_a_value() {
    let source = |body: &str| {
        format!(
            "using core.atomic;

            @link(name = \"native\")
            @symbol(name = \"publish\")
            extern trusted func publish(pos pointer: DataPointer<Bytes>) writes(external);
            @link(name = \"native\")
            @symbol(name = \"fetch\")
            extern trusted func fetch() -> Raw borrows();

            func apart_atomic(pos item: &Bytes, pos slot: &core.atomic.Atomic<DataPointer<Bytes>>)
                requires(isolated(storage = item.*, from = slot)) {{}}

            func pass(pos slot: &core.atomic.Atomic<DataPointer<Bytes>>, pos given: &Raw)
            {{
                let item: Bytes = {{ count = 1 }};

                {body}
            }}"
        )
    };

    let store = "core.atomic.store<DataPointer<Bytes>, 0>(slot, core.memory.address_of<Bytes>(&item));";
    let publish = "publish(core.memory.address_of<Bytes>(&item));";

    assert_not_isolated(&source(&format!("{store} apart_atomic(&item, slot);")));
    assert_not_isolated(&source(&format!("{publish} let raw = fetch(); apart_raw(&item, &raw);")));

    assert_accepted(&source("apart_atomic(&item, slot);"));
    assert_accepted(&source("let raw = fetch(); apart_raw(&item, &raw);"));
    assert_accepted(&source(&format!("{publish} apart_raw(&item, given);")));
}

#[test]
fn an_address_stored_in_storage_from_elsewhere_can_lead_outside() {
    assert_not_isolated(
        "@link(name = \"native\") @symbol(name = \"shared\") extern trusted func shared() -> &mut Raw borrows();

        func pass(pos item: &Bytes, pos pointer: DataPointer<Bytes>)
            requires(isolated(storage = item.*, from = external))
        {
            shared().address = pointer;
            only_here(item);
        }",
    );
}

#[test]
fn a_promise_about_a_part_of_an_input_says_nothing_about_the_rest() {
    let source = |storage: &str| {
        format!(
            "struct Entry {{ mut item: &Bytes; mut count: usize; }}
            struct Log {{ mut last: &Entry; }}

            @link(name = \"native\")
            @symbol(name = \"watch\")
            extern trusted func watch(pos entry: &Entry, pos log: &mut Log)
                ensures(isolated(storage = {storage}, from = log));

            func apart_entry(pos entry: &Entry, pos log: &Log)
                requires(isolated(storage = entry.*, from = log)) {{}}

            func pass(pos other: &Entry)
            {{
                let item: Bytes = {{ count = 1 }};
                let entry: Entry = {{ item = &item, count = 1 }};
                let mut log: Log = {{ last = other }};

                watch(&entry, &mut log);
                apart_entry(&entry, &log);
            }}"
        )
    };

    assert_accepted(&source("entry.*"));
    assert_not_isolated(&source("entry.item.*"));
}

#[test]
fn a_slice_is_isolated_like_the_sequence_that_it_is_a_part_of() {
    let pass = |input: &str, body: &str| {
        format!(
            "func apart_slice(pos bytes: &[u8], pos slot: &Slot) requires(isolated(storage = bytes.*, from = slot)) {{}}

            func pass({input}pos slot: &Slot) {{ {body} }}"
        )
    };

    assert_accepted(&pass("", "let bytes: [u8; 4] = [0; 4]; apart_slice(&bytes[..2], slot);"));
    assert_accepted(&pass("pos bytes: &mut [u8; 4], ", "apart_slice(&bytes[..2], slot);"));
    assert_not_isolated(&pass("pos bytes: &[u8; 4], ", "apart_slice(&bytes[..2], slot);"));
}

#[test]
fn an_isolation_behind_a_reference_ends_when_the_body_replaces_that_reference() {
    let replace = |body: &str| {
        format!(
            "func link(pos slot: &Slot, pos other: &Slot) requires(isolated(storage = slot.item.*, from = other)) {{}}

            func replace(pos slot: &mut Slot, pos other: &Slot, pos given: Slot)
                requires(isolated(storage = slot.item.*, from = other))
            {{ {body} link(&slot.*, other); }}"
        )
    };

    assert_accepted(&replace(""));
    assert_not_isolated(&replace("slot.item = given.item;"));

    assert_not_isolated(
        "struct Outer { mut slot: &mut Slot; }

        func link(pos outer: &Outer, pos other: &Slot) requires(isolated(storage = outer.slot.item.*, from = other)) {}

        func replace(pos outer: &mut Outer, pos other: &Slot, pos given: Slot)
            requires(isolated(storage = outer.slot.item.*, from = other))
        { outer.slot.item = given.item; link(&outer.*, other); }",
    );
}

#[test]
fn a_destructor_can_give_an_address_away() {
    let publish = |body: &str| {
        format!(
            "using core.atomic;

            struct Publisher
            {{
                slot: &core.atomic.Atomic<DataPointer<Bytes>>;
                pointer: DataPointer<Bytes>;

                destruct() {{ core.atomic.store<DataPointer<Bytes>, 0>(self.slot, self.pointer); }}
            }}

            func apart_atomic(pos item: &Bytes, pos slot: &core.atomic.Atomic<DataPointer<Bytes>>)
                requires(isolated(storage = item.*, from = slot)) {{}}

            func pass(pos slot: &core.atomic.Atomic<DataPointer<Bytes>>)
            {{
                let item: Bytes = {{ count = 1 }};

                {body}

                apart_atomic(&item, slot);
            }}"
        )
    };

    assert_not_isolated(&publish(
        "{ let publisher: Publisher = { slot = slot, pointer = core.memory.address_of<Bytes>(&item) }; }",
    ));

    assert_accepted(&publish(
        "{ let publisher: Publisher = { slot = slot, pointer = core.memory.null<Bytes>() }; }",
    ));
}

#[test]
fn where_a_raw_pointer_from_a_caller_leads_is_only_known_from_a_requirement() {
    let pass = |inputs: &str, requirement: &str, call: &str| {
        format!(
            "struct Boxed {{ mut item: box Bytes; }}

            func aside(pos address: DataPointer<Bytes>, pos item: &Bytes)
                requires(isolated(storage = address.*, from = item)) {{}}

            func aside_boxed(pos address: DataPointer<Bytes>, pos boxed: &Boxed)
                requires(isolated(storage = address.*, from = boxed)) {{}}

            func aside_box(pos address: DataPointer<Bytes>, pos item: box Bytes)
                requires(isolated(storage = address.*, from = item)) {{}}

            func aside_owned(pos item: &Bytes, pos boxed: Boxed)
                requires(isolated(storage = item.*, from = boxed)) {{}}

            @link(name = \"native\")
            @symbol(name = \"at\")
            extern trusted func at(pos address: DataPointer<Bytes>) -> &Bytes;
            @link(name = \"native\")
            @symbol(name = \"behind\")
            extern trusted func behind(pos address: DataPointer<Bytes>) -> &Bytes borrows(address.*);
            @link(name = \"native\")
            @symbol(name = \"find\")
            extern trusted func find() -> &Bytes;

            static TABLE: Bytes = {{ count = 1 }};
            func table() -> &Bytes borrows(TABLE) {{ return &TABLE; }}
            func pick(pos item: &Bytes) -> &Bytes {{ return item; }}

            func pass(pos address: DataPointer<Bytes>, {inputs}) {requirement} {{ {call} }}"
        )
    };

    for (inputs, from, call) in [
        ("pos item: &Bytes", "item", "aside(address, item);"),
        ("pos boxed: &Boxed", "boxed", "aside_boxed(address, boxed);"),
        ("pos item: box Bytes", "item", "aside_box(address, item);"),
    ] {
        let requirement = format!("requires(isolated(storage = address.*, from = {from}))");

        assert_not_isolated(&pass(inputs, "", call));
        assert_accepted(&pass(inputs, &requirement, call));
    }

    for (inputs, call) in [
        ("pos item: &mut Bytes", "aside(address, &item.*);"),
        // The pointer can lead to memory that a value from the caller owns.
        ("pos boxed: Boxed", "aside_boxed(address, &boxed);"),
        ("pos item: box Bytes", "aside(address, &item.*);"),
        ("pos boxed: Boxed", "aside_owned(at(address), boxed);"),
        ("pos boxed: Boxed", "aside_owned(behind(address), boxed);"),
        ("pos boxed: Boxed", "aside_owned(find(), boxed);"),
        // Another value keeps the reference in between.
        (
            "pos boxed: Boxed",
            "let slot: Slot = { item = find() }; aside_owned(slot.item, boxed);",
        ),
        ("pos boxed: Boxed", "let pair = (find(), 1); aside_owned(pair.0, boxed);"),
        ("pos boxed: Boxed", "let items = [find()]; aside_owned(items[0], boxed);"),
        (
            "pos boxed: Boxed",
            "let slot: Slot = { item = behind(address) }; aside_owned(slot.item, boxed);",
        ),
        (
            "pos item: &Bytes, pos flag: bool, pos boxed: Boxed",
            "let found = if flag { yield behind(address); } else { yield item; }; aside_owned(found, boxed);",
        ),
    ] {
        assert_not_isolated(&pass(inputs, "", call));
    }

    for (inputs, call) in [
        ("pos count: usize", "let item: Bytes = { count = 1 }; aside(address, &item);"),
        ("pos item: &Bytes, pos boxed: Boxed", "aside_owned(item, boxed);"),
        (
            "pos item: &Bytes, pos boxed: Boxed",
            "let other = behind(address); aside_owned(item, boxed);",
        ),
        (
            "pos item: &Bytes, pos boxed: Boxed",
            "let picked = pick(item); aside_owned(picked, boxed); let other = table();",
        ),
    ] {
        assert_accepted(&pass(inputs, "", call));
    }
}
