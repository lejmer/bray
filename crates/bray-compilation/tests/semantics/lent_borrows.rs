use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

const DECLARATIONS: &str = r#"
    trusted module app;

    trusted predicate witnessed();

    struct Item { mut id: i32; }
    struct Slot<T> { mut item: T; }

    func take<T>(pos slot: &mut Slot<T>) -> T { panic("not called"); }
    func take_item(pos slot: &mut Slot<&Item>) -> &Item { panic("not called"); }
    func get<T>(pos slot: &Slot<T>) -> &T { return &slot.item; }
    func keep<T>(pos slot: &mut Slot<T>, pos item: T) with(disposable<T>()) {}

    trait Source
    {
        type Output;

        mut func next() -> Output;
        mut func current() -> &Item;
    }

    impl Slot<&Item>(Source)
    {
        type Output = (&Item);

        mut func next() -> &Item { panic("not called"); }
        mut func current() -> &Item { panic("not called"); }
    }
"#;

fn assert_borrows(source: &str, valid: bool) {
    let application = compilation(&format!("{DECLARATIONS}{source}"));
    let diagnostics = application.check_diagnostics();

    if valid {
        assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
    } else {
        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingConflictingBorrow);
    }
}

#[test]
fn a_result_keeps_a_lent_borrow_only_where_its_declared_type_has_a_place_for_one() {
    for (first, second, valid) in [
        ("take<&Item>(&mut slot.*)", "take<&Item>(&mut slot.*)", true),
        ("take_item(&mut slot.*)", "take_item(&mut slot.*)", false),
        ("take_item(&mut slot.*)", "take<&Item>(&mut slot.*)", false),
    ] {
        assert_borrows(
            &format!(
                r#"
                func caller(pos slot: &mut Slot<&Item>) -> i32
                {{
                    let first: &Item = {first};
                    let second: &Item = {second};

                    return first.id;
                }}
            "#
            ),
            valid,
        );
    }
}

#[test]
fn a_type_parameter_is_no_place_for_a_lent_borrow_in_a_generic_caller() {
    assert_borrows(
        r#"
            func caller<T>(pos slot: &mut Slot<T>) -> T with(disposable<T>())
            {
                let first: T = take<T>(&mut slot.*);
                let second: T = take<T>(&mut slot.*);

                return first;
            }
        "#,
        true,
    );
}

#[test]
fn a_fulfillment_keeps_what_its_trait_declares() {
    for (member, valid) in [("next", true), ("current", false)] {
        assert_borrows(
            &format!(
                r#"
                func caller(pos slot: &mut Slot<&Item>) -> i32
                {{
                    let first: &Item = slot(Source).{member}();
                    let second: &Item = slot(Source).{member}();

                    return first.id;
                }}
            "#
            ),
            valid,
        );
    }
}

#[test]
fn a_result_keeps_the_borrows_that_lie_inside_its_inputs() {
    for changed in ["item.id = 2;", ""] {
        assert_borrows(
            &format!(
                r#"
                func caller() -> i32
                {{
                    let mut item: Item = {{ id = 1 }};
                    let mut slot: Slot<&Item> = {{ item = &item }};
                    let first: &Item = take<&Item>(&mut slot);

                    {changed}

                    return first.id;
                }}
            "#
            ),
            changed.is_empty(),
        );
    }
}

#[test]
fn a_result_that_borrows_the_input_protects_it() {
    assert_borrows(
        r#"
            func read(pos value: &i32) -> i32 { return 1; }
            func caller(pos slot: &mut Slot<i32>) -> i32
            {
                let first = get<i32>(&slot.*);

                slot.item = 2;

                return read(first);
            }
        "#,
        false,
    );
}

#[test]
fn a_callee_stores_what_it_gets_by_value() {
    assert_borrows(
        r#"
            func caller(pos slot: &mut Slot<&Item>, pos item: &mut Item) -> i32
            {
                keep<&Item>(&mut slot.*, &item.*);

                item.id = 2;

                return slot.item.id;
            }
        "#,
        false,
    );
}

#[test]
fn an_awaited_result_keeps_only_what_the_completion_can_hold() {
    for (result, callee, valid) in [
        ("T", "later<&Item>", true),
        ("&T", "later_item<&Item>", false),
    ] {
        assert_borrows(
            &format!(
                r#"
                async func later<T>(pos slot: &mut Slot<T>) -> T {{ panic("not called"); }}
                async func later_item<T>(pos slot: &mut Slot<T>) -> &T {{ panic("not called"); }}
                async func caller(pos slot: &mut Slot<&Item>) -> i32
                {{
                    // The completion is declared as `{result}`.
                    let first = await {callee}(&mut slot.*);
                    let second = await later<&Item>(&mut slot.*);

                    return first.id;
                }}
            "#
            ),
            valid,
        );
    }
}

#[test]
fn a_future_keeps_every_argument_until_it_completes() {
    assert_borrows(
        r#"
            async func later<T>(pos slot: &mut Slot<T>) -> T { panic("not called"); }
            async func caller(pos slot: &mut Slot<&Item>) -> i32
            {
                let pending = later<&Item>(&mut slot.*);
                let second: &Item = take<&Item>(&mut slot.*);
                let first = await pending;

                return first.id;
            }
        "#,
        false,
    );
}

#[test]
fn a_callable_value_may_return_what_it_is_lent() {
    assert_borrows(
        r#"
            func caller<T>(pos slot: &mut Slot<T>, pos call: func(pos slot: &mut Slot<T>) -> T) -> T
            {
                let first: T = call(&mut slot.*);
                let second: T = call(&mut slot.*);

                return first;
            }
        "#,
        false,
    );
}

#[test]
fn the_completion_of_a_returned_future_keeps_what_the_future_was_lent() {
    for changed in ["item.id = 2;", ""] {
        assert_borrows(
            &format!(
                r#"
                async func pass<T>(pos value: T) -> T {{ return value; }}
                func prepare(pos item: &Item) -> Future<&Item> {{ return pass<&Item>(item); }}
                async func caller() -> i32
                {{
                    let mut item: Item = {{ id = 1 }};
                    let first = await prepare(&item);

                    {changed}

                    return first.id;
                }}
            "#
            ),
            changed.is_empty(),
        );
    }
}

/// Asserts the only error of a program, and the source of the input that it names.
fn assert_rejected(source: &str, kind: DiagnosticKind, input: Option<&str>) {
    let source = format!("{DECLARATIONS}{source}");
    let application = compilation(&source);
    let diagnostics = application.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, kind);

    if let Some(input) = input {
        let diagnostic = diagnostics.by_kind(kind).next().expect("the error was just found");
        let range = application.text_span(diagnostic.related_locations()[0].span()).range();

        assert_eq!(
            source.get(range.start().bytes() as usize..range.end().bytes() as usize),
            Some(input)
        );
    }
}

#[test]
fn a_result_keeps_only_the_inputs_that_a_clause_names() {
    for (clause, changed, valid) in [
        ("", "first", false),
        ("", "second", false),
        ("borrows(first)", "first", false),
        ("borrows(first)", "second", true),
        ("borrows(first, second) borrows(first)", "second", true),
    ] {
        assert_borrows(
            &format!(
                r#"
                func choose(pos first: &Item, pos second: &Item) -> &Item {clause} {{ return first; }}
                func caller() -> i32
                {{
                    let mut first: Item = {{ id = 1 }};
                    let mut second: Item = {{ id = 2 }};
                    let chosen = choose(&first, &second);

                    {changed}.id = 3;

                    return chosen.id;
                }}
            "#
            ),
            valid,
        );
    }
}

#[test]
fn a_body_returns_only_lent_borrows_that_its_declaration_keeps() {
    for (declaration, input) in [
        (
            "func choose(pos first: &Item, pos second: &Item) -> &Item borrows(first) { return second; }",
            "pos second: &Item",
        ),
        (
            "async func choose(pos first: &Item, pos second: &Item) -> &Item borrows(first) { return second; }",
            "pos second: &Item",
        ),
        (
            "func inner(pos slot: &Slot<&Item>) -> &(&Item) borrows() { return &slot.item; }",
            "pos slot: &Slot<&Item>",
        ),
        (
            "struct Own { item: Item; func get() -> &Item borrows() { return &self.item; } }",
            "func get()",
        ),
        (
            r#"
                struct Own { mut item: Item; }
                trait Next { type Output; mut func next() -> Output; }
                impl Own(Next) { type Output = (&Item); mut func next() -> &Item { return &self.item; } }
            "#,
            "mut func next()",
        ),
    ] {
        assert_rejected(declaration, DiagnosticKind::CheckingUndeclaredResultBorrow, Some(input));
    }
}

#[test]
fn a_body_returns_what_lies_inside_its_inputs() {
    for declaration in [
        "func inner(pos slot: &mut Slot<&Item>) -> &Item borrows(slot.item) { return slot.item; }",
        "func deeper(pos slot: &Slot<&Item>) -> &i32 borrows(&slot.item.id) { return &slot.item.id; }",
        "func owned(pos slot: Slot<&Item>) -> &Item borrows(slot.item) { return slot.item; }",
        r#"
            struct Own { mut item: (&Item); }
            trait Next { type Output; mut func next() -> Output; }
            impl Own(Next) { type Output = (&Item); mut func next() -> &Item { return self.item; } }
        "#,
        // Generic code that calls this hands over a value of `T`, so the borrow lies inside the input.
        r#"
            struct First {}
            trait Pick<T> { func pick(pos a: T, pos b: T) -> T; }
            impl First(Pick<&Item>) { func pick(pos a: &Item, pos b: &Item) -> &Item { return a; } }
        "#,
    ] {
        assert_borrows(declaration, true);
    }

    // An empty clause says that the result depends on nothing, also not on what lies inside the inputs.
    for declaration in [
        "func inner(pos slot: &mut Slot<&Item>) -> &Item borrows() { return slot.item; }",
        "func deeper(pos slot: &Slot<&Item>) -> &i32 borrows() { return &slot.item.id; }",
        "func owned(pos slot: Slot<&Item>) -> &Item borrows() { return slot.item; }",
    ] {
        assert_rejected(declaration, DiagnosticKind::CheckingUndeclaredResultBorrow, None);
    }
}

#[test]
fn a_body_stores_a_lent_borrow_where_a_type_that_it_can_change_has_a_place_for_it() {
    for body in [
        "func store(pos slot: &mut Slot<&Item>, pos item: &Item) { slot.item = item; }",
        "func store(pos slot: &mut Slot<&Item>, pos item: &Item) { keep<&Item>(slot, item); }",
        "func store(pos slot: Slot<(&mut Slot<&Item>)>, pos item: &Item) { slot.item.item = item; }",
        "func store(pos slot: &mut Slot<&Item>, pos item: &mut Item) { slot.item = &item.*; }",
        "async func store(pos slot: &mut Slot<&Item>, pos item: &Item) { slot.item = item; }",
        "func store(pos slot: &mut Slot<&Item>, pos other: Slot<&Item>) { slot.item = other.item; }",
        "func store(mut pos slot: Slot<&Item>, pos item: &Item) -> i32 { slot.item = item; return slot.item.id; }",
        "func store<T>(pos slot: &mut Slot<T>, pos item: T) with(disposable<T>()) { slot.item = item; }",
        "func store<T>(pos slot: &mut Slot<&T>, pos item: &T) { slot.item = item; }",
    ] {
        assert_borrows(body, true);
    }

    // A fulfillment stores only where its trait has a place, and the trait's `Self` has none.
    let fulfillment = "trait Keeper { mut func add(pos item: &Item); }
        impl Slot<&Item>(Keeper) { mut func add(pos item: &Item) { self.item = item; } }";

    assert_goal_state_diagnostic_kind(
        compilation(&format!("{DECLARATIONS}{fulfillment}")).check_diagnostics(),
        DiagnosticKind::CheckingStoredLentBorrow,
    );

    assert_rejected(fulfillment, DiagnosticKind::CheckingStoredLentBorrow, Some("pos item: &Item"));
}

#[test]
fn a_caller_sees_what_a_call_can_store_a_lent_borrow_in() {
    const STORE: &str = "func add(pos slot: &mut Slot<&Item>, pos item: &Item) {}
        func add_other(pos slot: &mut Slot<&Item>, pos other: &mut Slot<&Item>, pos item: &Item) writes(other) {}
        func look(pos slot: &Slot<&Item>, pos item: &Item) -> i32 { return item.id; }
        struct Registry { mut slot: Slot<&Item>; }
        impl Item { func register(pos registry: &mut Registry) {} }";

    for (call, valid) in [
        ("add(&mut slot.*, &item.*);", false),
        ("add_other(&mut slot.*, &mut other.*, &item.*);", true),
        ("look(&slot.*, &item.*);", true),
    ] {
        assert_borrows(
            &format!(
                r#"
                {STORE}

                func caller(pos slot: &mut Slot<&Item>, pos other: &mut Slot<&Item>, pos item: &mut Item) -> i32
                {{
                    {call}
                    item.id = 2;

                    return slot.item.id;
                }}
            "#
            ),
            valid,
        );
    }

    assert_borrows(
        &format!(
            r#"
            {STORE}

            func caller(pos registry: &mut Registry, pos item: &mut Item) -> i32
            {{
                item.register(&mut registry.*);
                item.id = 2;

                return registry.slot.item.id;
            }}
        "#
        ),
        false,
    );
}

#[test]
fn a_call_can_store_a_borrow_of_one_part_of_a_value_in_another() {
    const PAIR: &str = "struct Pair { mut left: Slot<((&mut Item)?)>; mut right: Item; }";

    for (changed, valid) in [("pair.right.id = 2;", false), ("", true)] {
        assert_borrows(
            &format!(
                r#"
                {PAIR}

                func caller(mut pos pair: Pair) -> bool
                {{
                    keep<((&mut Item)?)>(&mut pair.left, &mut pair.right);
                    {changed}

                    return pair.left.item matches ?_;
                }}
            "#
            ),
            valid,
        );
    }

    assert_rejected(
        &format!("{PAIR} func store(pos pair: &mut Pair) {{ keep<((&mut Item)?)>(&mut pair.left, &mut pair.right); }}"),
        DiagnosticKind::CheckingStoredLentBorrow,
        None,
    );
}

#[test]
fn a_borrow_of_body_storage_is_not_stored_where_it_outlives_the_body() {
    assert_rejected(
        "func store(pos slot: &mut Slot<&Item>) { let item: Item = { id = 1 }; slot.item = &item; }",
        DiagnosticKind::CheckingEscapingStorageDependency,
        None,
    );
}

#[test]
fn a_borrows_clause_names_inputs_and_their_fields() {
    for (clause, kind) in [
        ("borrows(missing)", DiagnosticKind::BindingUnresolvedName),
        ("borrows(self)", DiagnosticKind::BindingUnresolvedName),
        ("borrows(item.missing)", DiagnosticKind::BindingUnresolvedName),
        ("borrows(item.id.missing)", DiagnosticKind::BindingUnresolvedName),
        ("borrows(item.id.*)", DiagnosticKind::CheckingTargetSelectionNeedsIndirection),
        ("borrows(item.id[0])", DiagnosticKind::CheckingAccessPathClauseUnsupported),
    ] {
        assert_rejected(
            &format!("func count(pos item: &Item) -> i32 {clause} {{ return 1; }}"),
            kind,
            None,
        );
    }
}

const SHELF: &str = r#"
    struct Shelf { mut items: [Item; 4]; mut count: usize; mut flag: bool; }
    struct Rack { mut shelf: &mut Shelf; mut label: Item; }
"#;

#[test]
fn a_clause_entry_names_targets_tuple_elements_elements_and_ranges() {
    for declaration in [
        "func lend(pos item: &Item) -> &i32 borrows(&item.*.id) { return &item.id; }",
        "func lend(pos item: &Item) -> &Item borrows(&item.*) { return item; }",
        "func lend(pos pair: &(Item, Item)) -> &Item borrows(&pair.0) { return &pair.0; }",
        "func lend(pos shelf: &Shelf, pos index: usize) -> &Item borrows(&shelf.items[index]) { return &shelf.items[index]; }",
        "func lend(pos shelf: &Shelf) -> &Item borrows(&shelf.items[0]) { return &shelf.items[0]; }",
        "func lend(pos shelf: &Shelf) -> &[Item] borrows(&shelf.items[0..2]) { return &shelf.items[0..2]; }",
        "func lend(pos shelf: &Shelf) -> &[Item] borrows(&shelf.items[shelf.count..]) { return &shelf.items[2..]; }",
        "func lend(pos rack: &Rack) -> &Item borrows(&rack.shelf.items[0]) { return &rack.shelf.items[0]; }",
        "func lend(pos rack: &Rack) -> &Item borrows(&rack.shelf.*.items[0]) { return &rack.shelf.items[0]; }",
    ] {
        assert_borrows(&format!("{SHELF}{declaration}"), true);
    }

    for (clause, kind) in [
        (
            "borrows(shelf.items[shelf.flag])",
            DiagnosticKind::CheckingAccessPathClauseUnsupported,
        ),
        (
            "borrows(shelf.items[1 + 2])",
            DiagnosticKind::CheckingAccessPathClauseUnsupported,
        ),
        ("borrows(shelf.items[0..missing])", DiagnosticKind::BindingUnresolvedName),
        ("borrows(shelf.count[0])", DiagnosticKind::CheckingAccessPathClauseUnsupported),
        (
            "borrows(shelf.items[0].*)",
            DiagnosticKind::CheckingTargetSelectionNeedsIndirection,
        ),
    ] {
        assert_rejected(
            &format!("{SHELF} func count(pos shelf: &Shelf) -> i32 {clause} {{ return 1; }}"),
            kind,
            None,
        );
    }
}

#[test]
fn a_result_that_borrows_through_a_borrow_field_leaves_the_rest_free() {
    for (changed, valid) in [
        ("rack.label.id = 2;", true),
        ("rack.shelf.count = 2;", true),
        ("rack.shelf.items[1].id = 2;", false),
        ("rack.shelf.items[0].id = 2;", false),
    ] {
        assert_borrows(
            &format!(
                r#"
                {SHELF}
                func first(pos rack: &mut Rack) -> &mut Item borrows(&mut rack.shelf.items[0])
                {{
                    return &mut rack.shelf.items[0];
                }}
                func caller(pos rack: &mut Rack) -> i32
                {{
                    let item = first(rack);

                    {changed}
                    item.id = 3;

                    return item.id;
                }}
            "#
            ),
            valid,
        );
    }
}

#[test]
fn a_result_that_borrows_through_a_shared_borrow_field_leaves_the_holder_free() {
    // The result depends on the stored borrow of the shelf, not on the holder that stores it.
    for (changed, valid) in [
        ("holder.label.id = 2;", true),
        ("holder.shelf = other;", true),
        ("holder = { shelf = other, label = { id = 0 } };", true),
    ] {
        assert_borrows(
            &format!(
                r#"
                {SHELF}
                struct Holder {{ mut shelf: &Shelf; mut label: Item; }}
                func first(pos holder: &mut Holder) -> &Item borrows(&holder.shelf.items[0])
                {{
                    return &holder.shelf.items[0];
                }}
                func caller(pos shelf: &Shelf, pos other: &Shelf) -> i32
                {{
                    let mut holder: Holder = {{ shelf = shelf, label = {{ id = 1 }} }};
                    let item = first(&mut holder);

                    {changed}

                    return item.id;
                }}
            "#
            ),
            valid,
        );
    }
}

#[test]
fn a_result_that_borrows_what_a_raw_pointer_addresses_leaves_the_pointer_and_the_rest_alone() {
    for (clause, valid) in [
        ("borrows(&buffer.pointer.address[0..buffer.count])", true),
        ("borrows(&buffer.pointer.address.*)", true),
        ("", false),
    ] {
        let source = format!(
            r#"
                {DECLARATIONS}
                using core.memory;

                struct Address<T>
                    requires(trusted core.memory.sole_ownership<T>(pointer = self.address))
                {{
                    address: DataPointer<T>;
                }}
                struct Buffer<T> {{ pointer: Address<T>; mut count: usize; }}

                @link(name = "native")
                @symbol(name = "lend")
                extern trusted func lend<T>(pos buffer: &mut Buffer<T>) -> &mut [T]
                    ensures(result.length() == buffer.count && buffer.count > 0)
                    {clause};

                func fill(pos buffer: &mut Buffer<u32>)
                    ensures(buffer.count > 0)
                {{
                    let values = lend<u32>(buffer);

                    values[0] = 1;
                }}

                func first(pos buffer: &mut Buffer<u32>) -> &mut u32
                    {clause}
                {{
                    let values = lend<u32>(buffer);

                    return &mut values[0];
                }}

                func find(pos buffer: &mut Buffer<u32>, pos key: u32) -> (&mut u32)?
                    {clause}
                {{
                    let values = lend<u32>(buffer);
                    let count: usize = values.length();
                    let mut index: usize = 0;

                    while index < count
                    {{
                        if values[index] == key
                        {{
                            return &mut values[index];
                        }}

                        index += 1;
                    }}

                    return none;
                }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{clause}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingPostconditionNotProven);
        }
    }
}

const PAIR: &str = r#"
    struct Inner { mut item: Item; }
    struct Pair { mut left: Inner; mut right: Inner; }

    func left(pos pair: &mut Pair) -> &mut Inner borrows(&mut pair.left) { return &mut pair.left; }
"#;

#[test]
fn a_result_that_borrows_a_field_leaves_the_rest_of_the_input_free() {
    for (argument, changed, valid) in [
        ("pair", "pair.right.item.id = 2;", true),
        ("pair", "pair.left.item.id = 2;", false),
        ("pair", "pair.left = { item = { id = 2 } };", false),
        ("pair", "change(pair);", false),
        ("&mut pair.*", "pair.right.item.id = 2;", true),
        ("&mut pair.*", "pair.left.item.id = 2;", false),
        ("&mut owned", "owned.right.item.id = 2;", true),
        ("&mut owned", "owned.left.item.id = 2;", false),
        ("borrowed", "borrowed.right.item.id = 2;", true),
        ("borrowed", "owned.right.item.id = 2;", false),
    ] {
        assert_borrows(
            &format!(
                r#"
                {PAIR}
                func change(pos pair: &mut Pair) {{}}
                func caller(pos pair: &mut Pair) -> i32
                {{
                    let mut owned: Pair = {{ left = {{ item = {{ id = 1 }} }}, right = {{ item = {{ id = 1 }} }} }};
                    let borrowed = &mut owned;
                    let part = left({argument});

                    {changed}
                    part.item.id = 3;

                    return part.item.id;
                }}
            "#
            ),
            valid,
        );
    }
}

#[test]
fn a_body_returns_only_the_fields_that_its_declaration_keeps() {
    for (result, body, valid) in [
        ("Inner", "return &mut pair.left;", true),
        ("Item", "return &mut pair.left.item;", true),
        ("Inner", "return left(pair);", true),
        ("Inner", "return &mut pair.right;", false),
        ("Item", "return &mut pair.right.item;", false),
        ("Pair", "return pair;", false),
        ("Inner", "return &mut whole(pair).left;", false),
    ] {
        let source = format!(
            r#"
                {PAIR}
                func whole(pos pair: &mut Pair) -> &mut Pair {{ return pair; }}
                func narrow(pos pair: &mut Pair) -> &mut {result} borrows(&mut pair.left) {{ {body} }}
            "#
        );

        if valid {
            assert_borrows(&source, true);
        } else {
            assert_rejected(
                &source,
                DiagnosticKind::CheckingUndeclaredResultBorrow,
                Some("pos pair: &mut Pair"),
            );
        }
    }

    for (field, valid) in [("item", true), ("other", false)] {
        for declaration in [
            format!(
                "struct Own {{ item: Item; other: Item; func get() -> &Item borrows(&self.item) {{ return &self.{field}; }} }}"
            ),
            format!(
                r#"
                    struct Own {{ mut item: Item; mut other: Item; }}
                    trait Next {{ type Output; mut func next() -> Output borrows(&mut self); }}
                    impl Own(Next)
                    {{
                        type Output = (&Item);
                        mut func next() -> &Item borrows(&self.item) {{ return &self.{field}; }}
                    }}
                "#
            ),
        ] {
            if valid {
                assert_borrows(&declaration, true);
            } else {
                assert_goal_state_diagnostic_kind(
                    compilation(&format!("{DECLARATIONS}{declaration}")).check_diagnostics(),
                    DiagnosticKind::CheckingUndeclaredResultBorrow,
                );
            }
        }
    }

    for (body, valid) in [("return &pair.left;", true), ("return &pair.right;", false)] {
        let source = format!(
            r#"
                {PAIR}
                func narrow(pos pair: &Pair) -> &Inner borrows(&pair.left) {{ {body} }}
            "#
        );

        if valid {
            assert_borrows(&source, true);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingUndeclaredResultBorrow, Some("pos pair: &Pair"));
        }
    }
}

#[test]
fn a_value_of_an_unknown_type_takes_in_a_borrow_only_through_a_trait() {
    const VIEWS: &str = r#"
        struct View { item: (&Item); }

        trait Sink { mut func put(pos piece: View); }
        trait Reader { mut func look(pos piece: &View); }
        trait Make { func make(pos piece: View) -> Self; }

        func fill<T>(pos slot: &mut Slot<T>, pos piece: View) {}
    "#;

    assert_rejected(
        &format!(
            r#"
                {VIEWS}

                func store<T>(pos out: &mut T, pos item: &Item) with(T: Sink)
                {{
                    let piece: View = {{ item = item }};

                    out.put(piece);
                }}
            "#
        ),
        DiagnosticKind::CheckingStoredLentBorrow,
        Some("pos item: &Item"),
    );

    for body in [
        // `Self` in a trait has no place for the borrow, so the result doesn't keep it. The implementation can't store it
        // behind a borrow in its receiver either, because the trait doesn't show one.
        r#"
            func store<T>(pos seed: T, pos item: &Item) -> T with(T: Make, disposable<T>())
            {
                let piece: View = { item = item };

                return seed.make(piece);
            }
        "#,
        r#"
            func store<T>(pos out: &mut T, pos item: &Item) with(T: Reader)
            {
                let piece: View = { item = item };

                out.look(&piece);
            }
        "#,
        r#"
            func store<T>(pos slot: &mut Slot<T>, pos item: &Item)
            {
                let piece: View = { item = item };

                fill<T>(slot, piece);
            }
        "#,
    ] {
        assert_borrows(&format!("{VIEWS}{body}"), true);
    }
}

#[test]
fn an_operator_only_borrows_its_operands() {
    assert_borrows(
        r#"
            func larger<Value>(pos left: Value, pos right: Value) -> Value with(Value: Comparable<Value>, disposable<Value>())
            {
                if left >= right { return left; }

                return right;
            }
        "#,
        true,
    );
}

#[test]
fn a_result_keeps_whatever_its_declaration_lets_through() {
    const PAIR: &str = r#"
        struct Pair { first: &Item; second: &Item; }

        func first(pos pair: Pair) -> &Item { return pair.first; }
    "#;

    for body in [
        // What lies inside an input always follows the result.
        r#"
            func caller(pos item: &Item) -> &Item
            {
                let local: Item = { id = 1 };

                return first(Pair { first = item, second = &local });
            }
        "#,
        // Without a clause the result can keep both.
        r#"
            func wrap(pos kept: &Item, pos other: &Item) -> &Item
            {
                return first(Pair { first = kept, second = other });
            }

            func caller(pos item: &Item) -> &Item
            {
                let local: Item = { id = 1 };

                return wrap(item, &local);
            }
        "#,
    ] {
        assert_rejected(
            &format!("{PAIR}{body}"),
            DiagnosticKind::CheckingEscapingStorageDependency,
            None,
        );
    }
}

#[test]
fn a_default_hands_on_the_borrows_of_earlier_arguments() {
    assert_borrows(
        r#"
            func choose(pos item: &Item, other: &Item = item) -> &Item { return other; }

            func caller(pos item: &Item) -> &Item { return choose(item); }
        "#,
        true,
    );

    // A value that holds only a raw pointer to the item can't borrow the argument that holds the borrow.
    assert_borrows(
        r#"
            struct Link { pointer: DataPointer<Item>; }

            func link(pos item: &Item) -> Link { panic("not called"); }
            func choose(pos item: &Item, other: Link = link(item)) -> Link { return other; }

            func caller(pos item: &Item) -> Link { return choose(item); }
        "#,
        true,
    );

    // The argument itself is only there during the call.
    assert_rejected(
        r#"
            func choose(pos item: Item, other: &Item = &item) -> &Item { return other; }

            func caller() -> &Item { return choose({ id = 1 }); }
        "#,
        DiagnosticKind::CheckingEscapingStorageDependency,
        None,
    );
}

#[test]
fn what_a_returned_reference_leads_to_can_hold_what_the_call_got() {
    // The callee can put the borrow into memory that it never frees.
    for (callee, argument) in [
        ("func leak(pos item: &Item) -> &Slot<&Item> { panic(\"not called\"); }", "&own"),
        (
            "func leak(pos slot: Slot<&Item>) -> &Slot<&Item> { panic(\"not called\"); }",
            "{ item = &own }",
        ),
        ("func leak<T>(pos value: T) -> &T { panic(\"not called\"); }", "hold(&own)"),
    ] {
        assert_rejected(
            &format!(
                r#"
                {callee}
                func hold(pos item: &Item) -> Slot<&Item> {{ return {{ item = item }}; }}

                func caller() -> &Item
                {{
                    let own: Item = {{ id = 1 }};
                    let slot = leak({argument});

                    return slot.item;
                }}
            "#
            ),
            DiagnosticKind::CheckingEscapingStorageDependency,
            None,
        );
    }
}

#[test]
fn a_returned_reference_leads_to_a_lent_borrow_only_where_a_type_has_a_place_for_it() {
    // A `State` has no place for a borrow of a `Guard`.
    assert_borrows(
        r#"
            struct State { mut count: i32; item: &Item; }
            struct Guard { mut state: State; }

            func state(pos guard: &mut Guard) -> &mut State { return &mut guard.state; }
            func read(pos state: &State) -> &Item borrows(state.item) { return state.item; }

            func caller(pos item: &Item) -> i32
            {
                let mut guard: Guard = { state = { count = 1, item = item } };
                let kept = read(&state(&mut guard).*);

                guard.state.count = 2;

                return kept.id;
            }
        "#,
        true,
    );

    // Callers can't know that the slot holds a part of the item.
    for value in ["&item.id", "part(item)"] {
        assert_rejected(
            &format!(
                r#"
                func leak(pos slot: Slot<&i32>) -> &Slot<&i32> {{ panic("not called"); }}
                func part(pos item: &Item) -> &i32 {{ return &item.id; }}
                func hide(pos item: &Item) -> &Slot<&i32> {{ return leak({{ item = {value} }}); }}
                "#
            ),
            DiagnosticKind::CheckingUndeclaredResultBorrow,
            None,
        );
    }
}

#[test]
fn a_value_behind_a_returned_reference_can_outlive_the_storage_that_held_it() {
    assert_borrows(
        r#"
            func first<T>(pos items: &[T]) -> &T requires(items.length() > 0) { return &items[0]; }

            func caller(pos outer: &Item) -> &Item
            {
                let held: [&Item; 1] = [outer];

                return first<&Item>(&held[..]).*;
            }
        "#,
        true,
    );
}

#[test]
fn a_generic_type_inside_itself_can_hold_a_borrow() {
    const NESTED: &str = r#"
        func nest(pos item: &Item) -> Slot<Slot<&Item>> { return { item = { item = item } }; }
        func hold(pos nested: Slot<Slot<&Item>>) {}
    "#;

    assert_borrows(
        &format!("{NESTED} func caller() {{ let mut item: Item = {{ id = 1 }}; hold(nest(&item)); item.id = 2; }}"),
        true,
    );

    assert_borrows(
        &format!(
            "{NESTED} func caller() {{ let mut item: Item = {{ id = 1 }}; let nested = nest(&item); item.id = 2; hold(nested); }}"
        ),
        false,
    );

    assert_rejected(
        &format!(
            "{NESTED} func caller() -> Slot<Slot<&Item>> {{ let item: Item = {{ id = 1 }}; return nest(&item); }}"
        ),
        DiagnosticKind::CheckingEscapingStorageDependency,
        None,
    );
}

#[test]
fn values_that_borrow_each_other_cannot_end_when_either_end_runs_code() {
    for (destructor, valid) in [("", true), ("destruct() {}", false)] {
        let source = format!(
            r#"
            module app;

            struct Node
            {{
                mut next: (&mut Node)?;
                {destructor}
            }}

            func link(pos first: &mut Node, pos second: &mut Node) {{}}

            func caller()
            {{
                let mut first: Node = {{ next = none }};
                let mut second: Node = {{ next = none }};

                link(&mut first, &mut second);
            }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingMutuallyBorrowingOwners);
        }
    }
}

#[test]
fn a_call_can_store_a_borrow_in_guarded_storage_behind_a_shared_borrow() {
    for (content, valid) in [("core.memory.Guarded<T>", false), ("T", true)] {
        let source = format!(
            r#"
            module app;

            using core.memory;

            struct Cell<T> {{ value: {content}; }}

            func set(pos cell: &Cell<&u32>, pos value: &u32) {{}}
            func make(pos value: &u32) -> Cell<&u32> {{ panic("not called"); }}

            func caller()
            {{
                let first: u32 = 1;
                let cell = make(&first);

                {{
                    let second: u32 = 2;

                    set(&cell, &second);
                }}

                set(&cell, &first);
            }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
        }
    }
}

#[test]
fn a_raw_pointer_result_keeps_what_the_call_was_lent() {
    let lend = "trusted func lend(pos value: &u32) -> DataPointer<u32> { return core.memory.address_of<u32>(value); }";

    for (body, kind) in [
        (
            "trusted func leak() -> DataPointer<u32> { let local: u32 = 1; return core.memory.address_of<u32>(&local); }",
            Some(DiagnosticKind::CheckingEscapingStorageDependency),
        ),
        (
            "struct Hold { mut pointer: DataPointer<u32>; }
             trusted func leak(pos hold: &mut Hold) { let local: u32 = 1; hold.pointer = core.memory.address_of<u32>(&local); }",
            Some(DiagnosticKind::CheckingEscapingStorageDependency),
        ),
        (
            "trusted func leak() -> DataPointer<u32> { let local: u32 = 1; return lend(&local); }",
            Some(DiagnosticKind::CheckingEscapingStorageDependency),
        ),
        (
            "trusted func hold(pos value: &u32) -> DataPointer<u32> borrows() { return core.memory.address_of<u32>(value); }",
            Some(DiagnosticKind::CheckingUndeclaredResultBorrow),
        ),
        ("trusted func pass(pos value: &u32) -> DataPointer<u32> { return lend(value); }", None),
    ] {
        let application = compilation(&format!("trusted module app;\nusing core.memory;\n{lend}\n{body}"));
        let diagnostics = application.check_diagnostics();

        match kind {
            Some(kind) => assert_goal_state_diagnostic_kind(diagnostics, kind),
            None => assert!(!diagnostics.has_errors(), "{body}: {diagnostics:#?}"),
        }
    }
}

#[test]
fn a_raw_pointer_is_a_place_for_a_lent_borrow_unless_the_value_owns_its_target() {
    for (field, valid) in [
        ("DataPointer<Item>", false),
        ("core.memory.SharedPointer<Item>", false),
        ("core.memory.OwnedPointer<Item>", true),
        ("core.memory.SharedOwner<Item>", true),
        ("core.memory.OwnedPointer<&Item>", false),
    ] {
        for call in ["put(&mut holder, &item);", "holder = make(&item);"] {
            let source = format!(
                r#"
                module app;

                using core.memory;

                struct Item {{ mut id: i32; }}
                struct Holder {{ pointer: {field}; }}

                func empty() -> Holder {{ panic("not called"); }}
                func make(pos item: &Item) -> Holder {{ panic("not called"); }}
                func put(pos holder: &mut Holder, pos item: &Item) {{}}
                func look(pos holder: &Holder) {{}}

                func caller()
                {{
                    let mut item: Item = {{ id = 1 }};
                    let mut holder = empty();

                    {call}
                    item.id = 2;
                    look(&holder);
                }}
            "#
            );

            let application = compilation(&source);
            let diagnostics = application.check_diagnostics();

            if valid {
                assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
            } else {
                assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingConflictingBorrow);
            }
        }
    }
}

/// A constraint that says what a type parameter stands for says where the declaration has a place for a borrow.
#[test]
fn a_type_parameter_with_a_known_type_has_the_places_of_that_type() {
    const VIEW: &str = r#"
        struct View { item: &Item; }
        func made<T>(pos item: &Item) -> T with(T == View) { return { item = item }; }
        func put<T>(pos slot: &mut Slot<T>, pos item: &Item) with(T == View) { slot.item = { item = item }; }
    "#;

    for (use_of_call, valid) in [
        ("let held = made<View>(&item);", true),
        (
            "let held = made<View>(&item); item.id = 2; let last: i32 = held.item.id;",
            false,
        ),
        (
            "let mut slot: Slot<View> = { item = { item = &other } }; put<View>(&mut slot, &item); item.id = 2;",
            true,
        ),
        (
            "let mut slot: Slot<View> = { item = { item = &other } }; put<View>(&mut slot, &item); item.id = 2; let last: i32 = slot.item.item.id;",
            false,
        ),
    ] {
        assert_borrows(
            &format!(
                r#"
                {VIEW}
                func caller()
                {{
                    let mut item: Item = {{ id = 1 }};
                    let other: Item = {{ id = 1 }};

                    {use_of_call}
                }}
                "#
            ),
            valid,
        );
    }
}

/// An implementation knows more than its trait says, and callers of the trait rely only on the trait.
#[test]
fn a_known_type_in_an_implementation_does_not_widen_what_its_trait_says() {
    assert_rejected(
        r#"
        struct View { item: &Item; }
        trait Store { mut func store(pos item: &Item); }
        impl Slot<T>(Store) with(T == View) { mut func store(pos item: &Item) { self.item = { item = item }; } }
        "#,
        DiagnosticKind::CheckingStoredLentBorrow,
        None,
    );
}
