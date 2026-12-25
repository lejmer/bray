use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const BYTES: &str = r#"
    trusted module app;

    trusted predicate witnessed();

    using core.memory;

    struct Bytes { mut address: DataPointer<u8>; mut count: usize; }
    struct Slot { mut item: &Bytes; }

    struct Number { mut value: usize; }
    struct Holder { mut item: &Number; }
"#;

fn assert_accepted(source: &str) {
    let application = checked(source);
    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
}

fn checked(source: &str) -> Compilation {
    compilation(&format!("{BYTES}{source}"))
}

#[test]
fn a_call_stores_no_pointer_through_a_borrow_of_numbers() {
    // The borrow comes from the whole value, but code that gets it can store only numbers.
    for (target, argument, valid) in [
        ("&mut [u64]", "numbers(&mut words)", true),
        ("&mut Words", "&mut words", false),
    ] {
        let source = format!(
            r#"
            struct Words {{ mut values: [u64; 4]; mut next: DataPointer<u8>; }}

            func numbers(pos words: &mut Words) -> &mut [u64] borrows(words) {{ return &mut words.values[0..4]; }}

            func fill(pos target: {target}, source: DataPointer<u8>) {{}}

            func make(pos source: DataPointer<u8>) -> Words borrows()
            {{
                let mut words: Words = {{ values = [0; 4], next = core.memory.null<u8>() }};

                fill({argument}, source = source);

                return words;
            }}
            "#
        );

        if valid {
            assert_accepted(&source);
        } else {
            assert_goal_state_diagnostic_kind(
                checked(&source).check_diagnostics(),
                DiagnosticKind::CheckingUndeclaredResultBorrow,
            );
        }
    }
}

#[test]
fn a_call_that_promises_isolation_keeps_no_pointer_to_its_source_in_what_it_writes() {
    for (postcondition, valid) in [
        (
            "requires(isolated(storage = source.*, from = bytes)) ensures(isolated(storage = source.*, from = bytes))",
            true,
        ),
        ("", false),
    ] {
        let source = format!(
            r#"
            trusted func fill(pos bytes: &mut Bytes, source: DataPointer<u8>) writes(bytes.address[0..bytes.count])
                {postcondition} {{}}

            trusted func copy(pos source: DataPointer<u8>) -> Bytes borrows()
            {{
                let mut bytes: Bytes = {{ address = core.memory.null<u8>(), count = 0 }};

                fill(&mut bytes, source = source);

                return bytes;
            }}
            "#
        );

        if valid {
            assert_accepted(&source);
        } else {
            assert_goal_state_diagnostic_kind(
                checked(&source).check_diagnostics(),
                DiagnosticKind::CheckingUndeclaredResultBorrow,
            );
        }
    }
}

#[test]
fn a_body_cannot_store_what_its_isolation_postcondition_says_it_does_not() {
    assert_goal_state_diagnostic_kind(
        checked(
            "func keep(pos slot: &mut Slot, pos item: &Bytes) ensures(isolated(storage = item.*, from = slot))
            { slot.item = item; }",
        )
        .check_diagnostics(),
        DiagnosticKind::CheckingBrokenIsolation,
    );
}

#[test]
fn a_body_cannot_store_a_carried_borrow_where_its_isolation_postcondition_says_it_does_not() {
    let keep = |postcondition: &str| {
        format!("func keep(pos slot: &mut Slot, pos given: Slot) {postcondition} {{ slot.item = given.item; }}")
    };

    assert_accepted(&keep(""));

    for from in ["slot", "external"] {
        assert_goal_state_diagnostic_kind(
            checked(&keep(&format!("ensures(isolated(storage = given.item.*, from = {from}))"))).check_diagnostics(),
            DiagnosticKind::CheckingBrokenIsolation,
        );
    }
}

#[test]
fn an_isolation_postcondition_names_its_storage_and_what_it_is_isolated_from() {
    for postcondition in [
        "isolated(storage = item.*)",
        "isolated(storage = item.* + 1, from = slot)",
        "isolated(storage = item.*, from = slot, extra = slot)",
    ] {
        assert_goal_state_diagnostic_kind(
            checked(&format!(
                "func keep(pos slot: &mut Slot, pos item: &Bytes) ensures({postcondition}) {{}}"
            ))
            .check_diagnostics(),
            DiagnosticKind::CheckingAccessPathClauseUnsupported,
        );
    }
}

fn assert_unproven(source: &str) {
    assert_goal_state_diagnostic_kind(
        checked(source).check_diagnostics(),
        DiagnosticKind::CheckingIsolationPromiseNotProven,
    );
}

/// Returns a function whose postcondition isolates `item` from `holder`.
fn keep(requirement: &str, body: &str) -> String {
    format!(
        "func replace(pos holder: &mut Holder, pos item: &Number, pos other: &Number)
            requires(isolated(storage = item.*, from = other))
            ensures(isolated(storage = item.*, from = holder)) {{ holder.item = other; }}

        func keep(pos holder: &mut Holder, pos item: &Number, pos other: &Number, flag: bool)
            {requirement}
            ensures(isolated(storage = item.*, from = holder)) {{ {body} }}"
    )
}

const FROM_HOLDER: &str = "requires(isolated(storage = item.*, from = holder))";
const FROM_OTHER: &str = "requires(isolated(storage = item.*, from = other))";
const FROM_BOTH: &str = "requires(isolated(storage = item.*, from = holder), isolated(storage = item.*, from = other))";

#[test]
fn an_isolation_postcondition_needs_evidence_about_what_was_stored_before_the_call() {
    for requirement in ["", FROM_OTHER] {
        assert_goal_state_diagnostic_kind(
            checked(&keep(requirement, "")).check_diagnostics(),
            DiagnosticKind::CheckingIsolationPromiseNotProven,
        );
    }

    assert_accepted(&keep(FROM_HOLDER, ""));
}

#[test]
fn a_stored_borrow_needs_evidence_that_it_leads_elsewhere() {
    assert_unproven(&keep(FROM_HOLDER, "holder.item = other;"));
    assert_accepted(&keep(FROM_OTHER, "holder.item = other;"));
}

#[test]
fn a_stored_borrow_says_nothing_about_the_other_borrows_around_it() {
    let keep = |body: &str| {
        format!(
            "struct Pair {{ mut first: &Number; mut second: &Number; }}

            func keep(pos pair: &mut Pair, pos item: &Number, pos other: &Number)
                {FROM_OTHER}
                ensures(isolated(storage = item.*, from = pair)) {{ {body} }}"
        )
    };

    assert_unproven(&keep("pair.first = other;"));
    assert_accepted(&keep("pair.first = other; pair.second = other;"));
}

#[test]
fn an_isolation_postcondition_holds_on_each_path_to_a_completion() {
    assert_unproven(&keep(FROM_OTHER, "if flag { holder.item = other; }"));
    assert_unproven(&keep(FROM_HOLDER, "if flag { holder.item = other; return; }"));
    assert_accepted(&keep(FROM_BOTH, "if flag { holder.item = other; }"));
    assert_accepted(&keep(FROM_BOTH, "while flag { holder.item = other; }"));
}

#[test]
fn a_call_that_promises_isolation_proves_it_for_its_caller() {
    assert_accepted(&keep(FROM_OTHER, "replace(holder, item, other);"));
    assert_unproven(&keep(FROM_OTHER, "if flag { replace(holder, item, other); }"));
}

#[test]
fn an_isolation_postcondition_holds_for_storage_that_only_one_input_leads_to() {
    // Nothing else can point into what an exclusive borrow leads to.
    assert_accepted(
        "func keep(pos holder: &mut Holder, pos item: &mut Number, pos other: &Number)
            ensures(isolated(storage = item.*, from = holder)) { holder.item = other; }",
    );

    // A raw pointer in it can address any storage.
    assert_unproven(
        "struct Raw { mut address: DataPointer<Number>; }

        func keep(pos raw: &mut Raw, pos item: &mut Number) ensures(isolated(storage = item.*, from = raw)) {}",
    );
}

#[test]
fn an_isolation_postcondition_holds_from_a_value_without_borrows() {
    assert_accepted(
        "func count(pos number: &mut usize, pos item: &Number)
            ensures(isolated(storage = item.*, from = number)) { number.* = item.value; }",
    );
}

#[test]
fn a_store_behind_a_reference_in_an_owned_input_ends_its_isolation() {
    for (ty, store) in [
        ("Lent", "lent.holder.item = other;"),
        ("(&mut Holder, usize)", "lent.0.item = other;"),
        ("(&mut Holder)?", "if let ?holder = lent { holder.item = other; }"),
    ] {
        let keep = |body: &str| {
            format!(
                "struct Lent {{ mut holder: &mut Holder; }}

                func keep(pos lent: {ty}, pos item: &Number, pos other: &Number)
                    requires(isolated(storage = item.*, from = lent))
                    ensures(isolated(storage = item.*, from = lent)) {{ {body} }}"
            )
        };

        assert_unproven(&keep(store));
        assert_accepted(&keep(""));
    }
}

#[test]
fn an_isolation_postcondition_is_about_the_places_that_the_caller_passed() {
    let keep = |body: &str| {
        format!(
            "func keep(pos mut holder: &mut Holder, pos mut item: &Number, pos given: &mut Holder, pos other: &Number)
                requires(isolated(storage = item.*, from = given), isolated(storage = other.*, from = holder))
                ensures(isolated(storage = item.*, from = holder)) {{ {body} }}"
        )
    };

    assert_unproven(&keep("holder = &mut given.*;"));
    assert_unproven(&keep("item = other;"));
}

#[test]
fn an_isolation_postcondition_from_a_part_of_an_input_sees_stores_that_terms_do_not_show() {
    let keep = |body: &str| {
        format!(
            "struct Table {{ mut first: DataPointer<Holder>; }}
            struct Cell {{ mut value: usize; link: core.memory.Guarded<&Number>; }}

            func set(pos slot: DataPointer<Holder>, pos value: Holder) {{}}
            func set_link(pos slot: &core.memory.Guarded<&Number>, pos value: Holder) {{}}
            {body}"
        )
    };

    let keep_first = |body: &str| {
        keep(&format!(
            "func keep(pos item: &Number, pos table: &Table, pos other: Holder)
                requires(isolated(storage = item.*, from = table.first))
                ensures(isolated(storage = item.*, from = table.first)) {{ {body} }}"
        ))
    };

    assert_unproven(&keep_first("set(table.first, other);"));
    assert_accepted(&keep_first(""));

    assert_unproven(&keep(
        "func keep(pos item: &Number, pos cell: &Cell, pos other: Holder)
            requires(isolated(storage = item.*, from = cell.link))
            ensures(isolated(storage = item.*, from = cell.link)) { set_link(&cell.link, other); }",
    ));
}

#[test]
fn an_isolation_postcondition_needs_the_storage_that_its_path_named_at_the_start() {
    let keep = |body: &str| {
        format!(
            "func keep(pos holder: &Holder, pos owner: &mut Holder, pos number: &mut usize)
                requires(isolated(storage = owner.item.*, from = holder))
                ensures(isolated(storage = owner.item.*, from = holder)) {{ {body} }}"
        )
    };

    assert_unproven(&keep("owner.item = holder.item;"));
    assert_accepted(&keep("number.* = 1;"));

    assert_unproven(
        "struct Raw { mut address: DataPointer<Number>; }
        struct Shelf { slot: core.memory.Guarded<box[Heap] Number>; }

        func put(pos slot: &core.memory.Guarded<box[Heap] Number>, pos value: box[Heap] Number) {}

        func fill(pos raw: &Raw, pos shelf: &Shelf, pos given: box[Heap] Number)
            requires(isolated(storage = shelf.*, from = raw))
            ensures(isolated(storage = shelf.*, from = raw)) { put(&shelf.slot, given); }",
    );
}

#[test]
fn a_box_that_the_body_replaces_is_no_longer_known_to_be_isolated() {
    for (owner, path) in [("&mut Boxed", "owner.*"), ("Lent", "owner.boxed.*")] {
        let keep = |body: &str| {
            format!(
                "struct Raw {{ mut address: DataPointer<Number>; }}
                struct Boxed {{ mut number: box[Heap] Number; }}
                struct Lent {{ mut boxed: &mut Boxed; }}

                func keep(pos raw: &Raw, pos owner: {owner}, pos given: box[Heap] Number)
                    requires(isolated(storage = {path}, from = raw))
                    ensures(isolated(storage = {path}, from = raw)) {{ {body} }}"
            )
        };

        let target = path.trim_end_matches(".*");

        assert_unproven(&keep(&format!("{target}.number = given;")));
        assert_accepted(&keep(""));
    }
}

#[test]
fn an_exclusive_borrow_says_nothing_about_storage_behind_a_raw_pointer() {
    for (input, path) in [
        ("DataPointer<Number>", "source.*"),
        ("&Buffer", "source.address.*"),
    ] {
        assert_unproven(&format!(
            "struct Buffer {{ mut address: DataPointer<Number>; }}

            func keep(pos source: {input}, pos number: &mut Number)
                ensures(isolated(storage = {path}, from = number)) {{}}"
        ));
    }
}

#[test]
fn an_input_is_never_isolated_from_the_storage_that_it_leads_to() {
    for (ty, storage, from) in [
        ("&mut Number", "item.*", "item"),
        ("&mut Holder", "item.*", "item"),
        ("&mut Holder", "item.item", "item"),
        ("&mut Holder", "item.item.*", "item"),
        ("&mut Holder", "item.item.*", "item.item"),
    ] {
        assert_unproven(&format!(
            "func keep(pos item: {ty}) ensures(isolated(storage = {storage}, from = {from})) {{}}"
        ));
    }
}

#[test]
fn a_raw_pointer_given_to_outside_code_ends_the_isolation_from_outside() {
    let keep = |body: &str| {
        format!(
            "@link(name = \"native\") @symbol(name = \"publish\") extern trusted func publish(pos pointer: DataPointer<Number>) writes(external);
            @link(name = \"native\")
            @symbol(name = \"count\")
            extern trusted func count(pos count: usize) writes(external);

            func keep(pos item: &Number)
                requires(isolated(storage = item.*, from = external))
                ensures(isolated(storage = item.*, from = external)) {{ {body} }}"
        )
    };

    assert_unproven(&keep("publish(core.memory.address_of<Number>(item));"));
    assert_accepted(&keep("count(1);"));
}

#[test]
fn a_guarded_value_keeps_a_required_isolation_only_behind_an_exclusive_borrow() {
    let keep = |holder: &str, body: &str| {
        format!(
            "struct Guard {{ link: core.memory.Guarded<&Number>; }}
            struct Owner {{ mut guard: &Guard; }}
            struct Shelf {{ slot: core.memory.Guarded<box[Heap] Number>; }}
            struct Rack {{ mut shelf: &Shelf; }}

            func change(pos holder: {holder}) {{}}

            func keep(pos item: &Number, pos holder: {holder}, pos number: &mut usize)
                requires(isolated(storage = item.*, from = holder))
                ensures(isolated(storage = item.*, from = holder)) {{ {body} }}"
        )
    };

    assert_accepted(&keep("&mut Guard", "number.* = 1;"));
    assert_unproven(&keep("&mut Guard", "change(holder);"));

    // Other code can hold the same guarded storage, so any call may change it.
    assert_unproven(&keep("&mut Owner", ""));

    // The same goes for the storage that a promise names.
    assert_unproven(
        "struct Raw { mut address: DataPointer<Number>; }
        struct Shelf { slot: core.memory.Guarded<box[Heap] Number>; }
        struct Rack { mut shelf: &Shelf; }

        func keep(pos raw: &Raw, pos rack: &mut Rack, pos action: func())
            requires(isolated(storage = rack.shelf.*, from = raw))
            ensures(isolated(storage = rack.shelf.*, from = raw)) { action(); }",
    );
}

#[test]
fn a_method_of_a_trait_view_can_store_what_it_gets_behind_the_view() {
    assert_unproven(
        "trait Accept { mut func accept(pos given: Holder); }

        impl Holder(Accept) { mut func accept(pos given: Holder) { self.item = given.item; } }

        func keep(pos holder: &mut Holder, pos item: &Number, pos given: Holder)
            requires(isolated(storage = item.*, from = holder))
            ensures(isolated(storage = item.*, from = holder))
        {
            let acceptor: &mut view Accept = &mut holder.*;

            acceptor.accept(given);
        }",
    );
}

#[test]
fn a_store_of_a_number_keeps_the_isolation_from_an_input_taken_by_value() {
    assert_accepted(
        "struct Lent { mut holder: &mut Holder; }

        func keep(pos lent: Lent, pos item: &Number, pos count: &mut usize)
            requires(isolated(storage = item.*, from = lent))
            ensures(isolated(storage = item.*, from = lent)) { count.* = 1; }",
    );
}

#[test]
fn a_value_filled_with_isolated_borrows_is_isolated() {
    for (ty, body) in [
        ("[&Number; 2]", "holder.* = [other; 2];"),
        ("[&Number; 2]", "holder.* = [other, other];"),
        ("(&Number, &Number)", "holder.0 = other; holder.1 = other;"),
    ] {
        let keep = |requirement: &str| {
            format!(
                "func keep(pos holder: &mut {ty}, pos item: &Number, pos other: &Number) {requirement}
                    ensures(isolated(storage = item.*, from = holder)) {{ {body} }}"
            )
        };

        assert_accepted(&keep(FROM_OTHER));
        assert_unproven(&keep(FROM_HOLDER));
    }
}

#[test]
fn an_isolation_from_one_element_says_nothing_about_another() {
    assert_unproven(
        "func keep(pos items: &[&Number; 2], pos holder: &Holder)
            requires(isolated(storage = items[0].*, from = holder))
            ensures(isolated(storage = items[1].*, from = holder)) {}",
    );
}

#[test]
fn an_isolation_postcondition_about_a_lent_receiver_is_about_the_storage_that_the_caller_lends() {
    let keep = |requirement: &str, body: &str| {
        format!(
            "impl Number
            {{
                func keep(pos holder: &mut Holder) {requirement}
                    ensures(isolated(storage = self, from = holder)) {{ {body} }}
            }}"
        )
    };

    assert_unproven(&keep("", ""));
    assert_accepted(&keep("requires(isolated(storage = self, from = holder))", ""));

    assert_goal_state_diagnostic_kind(
        checked(&keep(
            "requires(isolated(storage = self, from = holder))",
            "holder.item = &self;",
        ))
        .check_diagnostics(),
        DiagnosticKind::CheckingBrokenIsolation,
    );
}

#[test]
fn a_borrow_from_elsewhere_that_the_body_stores_outside_ends_the_isolation_from_there() {
    let keep = |body: &str| {
        format!(
            "@link(name = \"native\") @symbol(name = \"shared\") extern trusted func shared() -> &mut Holder borrows();
            @link(name = \"native\")
            @symbol(name = \"publish\")
            extern trusted func publish(pos given: Holder) writes(external);
            @link(name = \"native\")
            @symbol(name = \"look\")
            extern trusted func look(pos item: &Number) writes(external);

            func keep(pos item: &Number, pos given: Holder)
                requires(isolated(storage = item.*, from = external))
                ensures(isolated(storage = item.*, from = external)) {{ {body} }}"
        )
    };

    assert_unproven(&keep("shared().item = given.item;"));
    assert_unproven(&keep("publish(given);"));

    // A function can't keep a borrow that it is only lent.
    assert_accepted(&keep("look(item);"));
}

#[test]
fn code_outside_the_program_can_change_raw_memory_that_it_owns() {
    let keep = |body: &str| {
        format!(
            "struct Table {{ mut first: DataPointer<Holder>; }}

            @link(name = \"native\")
            @symbol(name = \"link_all\")
            extern trusted func link_all() writes(external);
            @link(name = \"native\")
            @symbol(name = \"count_all\")
            extern trusted func count_all() -> usize executes(pure);

            func keep(pos item: &Number, pos table: &Table)
                requires(isolated(storage = item.*, from = table))
                ensures(isolated(storage = item.*, from = table)) {{ {body} }}"
        )
    };

    assert_unproven(&keep("link_all();"));
    assert_accepted(&keep("count_all();"));
}

#[test]
fn storing_a_number_does_not_change_where_a_raw_pointer_leads() {
    let keep = |body: &str| {
        format!(
            "struct Raw {{ mut address: DataPointer<Number>; }}

            func keep(pos raw: &mut Raw, pos holder: &Holder, pos count: &mut usize, pos other: DataPointer<Number>)
                requires(isolated(storage = raw.address.*, from = holder))
                ensures(isolated(storage = raw.address.*, from = holder)) {{ {body} }}"
        )
    };

    assert_accepted(&keep("count.* = 1;"));
    assert_unproven(&keep("raw.address = other;"));
}

#[test]
fn a_change_of_a_field_beside_a_raw_pointer_leaves_the_isolation() {
    assert_accepted(
        "struct Raw { mut address: DataPointer<Number>; mut count: usize; }

        func keep(pos raw: &mut Raw, pos holder: &Holder)
            requires(isolated(storage = raw.*, from = holder))
            ensures(isolated(storage = raw.*, from = holder)) { raw.count = 1; }",
    );
}

#[test]
fn a_trusted_declaration_vouches_for_the_isolation_that_it_marks() {
    let keep = |modifier: &str, condition: &str| {
        format!(
            r#"
            struct Table {{ mut value: Holder; }}

            {modifier} func keep(pos slot: &mut Table, pos item: &Number, pos given: Holder)
                ensures({condition}(storage = item.*, from = slot))
            {{
                slot.value = given;
            }}

            func apart(pos item: &Number, pos slot: &Table) requires(isolated(storage = item.*, from = slot)) {{}}

            func client(pos slot: &mut Table, pos item: &Number, pos given: Holder)
            {{
                keep(slot, item, given);
                apart(item, &slot.*);
            }}
            "#
        )
    };

    assert_accepted(&keep("trusted", "trusted isolated"));
    assert_unproven(&keep("trusted", "isolated"));
}

#[test]
fn a_trusted_lambda_and_an_implementation_can_vouch_for_isolation() {
    assert_accepted(
        r#"
        trait Reset
        {
            trusted mut func reset(pos item: &Number, pos given: Holder)
                ensures(isolated(storage = item.*, from = self));
        }

        impl Holder(Reset)
        {
            trusted mut func reset(pos item: &Number, pos given: Holder)
                ensures(trusted isolated(storage = item.*, from = self))
            {
            }
        }

        func make()
        {
            let keep = trusted lambda(pos holder: &mut Holder, pos item: &Number)
                ensures(trusted isolated(storage = item.*, from = holder)) {};
        }
        "#,
    );
}

#[test]
fn a_vouched_isolation_does_not_allow_a_store_that_the_body_shows() {
    assert_goal_state_diagnostic_kind(
        checked(
            "trusted func keep(pos holder: &mut Holder, pos item: &Number)
                ensures(trusted isolated(storage = item.*, from = holder)) { holder.item = item; }",
        )
        .check_diagnostics(),
        DiagnosticKind::CheckingBrokenIsolation,
    );
}

#[test]
fn only_a_postcondition_of_a_trusted_declaration_can_vouch_for_isolation() {
    for (modifier, clause) in [("", "ensures"), ("trusted", "requires")] {
        assert_goal_state_diagnostic_kind(
            checked(&format!(
                "{modifier} func keep(pos holder: &mut Holder, pos item: &Number)
                    {clause}(trusted isolated(storage = item.*, from = holder)) {{}}"
            ))
            .check_diagnostics(),
            DiagnosticKind::CheckingMisplacedTrustedIsolation,
        );
    }

    // The error is there also when the group has no other clause.
    assert_goal_state_diagnostic_kind(
        checked(
            "func keep(pos holder: &mut Holder, pos item: &Number, flag: bool)
                when(flag) { ensures(trusted isolated(storage = item.*, from = holder)) } {}",
        )
        .check_diagnostics(),
        DiagnosticKind::CheckingMisplacedTrustedIsolation,
    );
}
