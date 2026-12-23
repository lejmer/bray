use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    module app;

    using core.memory;

    struct Node { mut value: u32; mut link: (&u32)?; }
    struct Holder { node: &mut Node; }
    struct Pair { first: &mut Node; second: &mut Node; }
    struct Picks { mut last: (&u32)?; mut next: &u32; }

    func store(pos place: &mut (&u32)?, pos value: &u32) { place.* = value; }
"#;

/// Checks declarations and compares the source of each borrow that they store in storage that it reaches.
fn assert_circular(declarations: &str, expected: &[&str]) {
    let source = format!("{DECLARATIONS}{declarations}");

    let expected = expected
        .iter()
        .map(|text| (DiagnosticKind::CheckingCircularBorrow, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&source), expected, "{declarations}");
}

#[test]
fn a_body_cannot_store_a_borrow_in_storage_that_it_reaches() {
    assert_circular(
        "func tie(pos holder: Holder) { holder.node.link = &holder.node.value; }",
        &["holder.node.link = &holder.node.value"],
    );

    // The callee stores what it gets through one input in what it gets through the other.
    assert_circular(
        "func tie(pos holder: Holder) { store(&mut holder.node.link, &holder.node.value); }",
        &["store(&mut holder.node.link, &holder.node.value)"],
    );

    assert_circular(
        r#"
            func main()
            {
                let tie = lambda(pos holder: Holder) { holder.node.link = &holder.node.value; };
                _ = tie;
            }
        "#,
        &["holder.node.link = &holder.node.value"],
    );

    // Generic code that calls the method knows nothing about the borrow in `self`.
    assert_circular(
        r#"
            trait Tie { consume func tie(); }
            impl &mut Node(Tie) { consume func tie() { self.link = &self.value; } }
        "#,
        &["self.link = &self.value"],
    );
}

#[test]
fn a_circular_borrow_is_reported_with_the_storage_that_it_borrows() {
    let source = format!("{DECLARATIONS} func tie(pos holder: Holder) {{ holder.node.link = &holder.node.value; }}");

    let application = compilation(&source);
    let diagnostics = application.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingCircularBorrow);

    let diagnostic = diagnostics
        .by_kind(DiagnosticKind::CheckingCircularBorrow)
        .next()
        .expect("the error was just found");

    let origin = application.text_span(diagnostic.related_locations()[0].span()).range();

    assert_eq!(
        source.get(origin.start().bytes() as usize..origin.end().bytes() as usize),
        Some("&holder.node.value")
    );
}

#[test]
fn a_body_can_store_a_borrow_in_storage_that_another_borrow_reaches() {
    for declarations in [
        "func link(pos pair: Pair) { pair.first.link = &pair.second.value; }",
        "func link(pos pair: Pair) { store(&mut pair.first.link, &pair.second.value); }",
        "func link(pos pair: Pair) { let first = pair.first; first.link = &pair.second.value; }",
        // These borrows were in the storage before the call.
        "func pick(pos picks: &mut Picks) { picks.last = picks.next; }",
        "func pick(pos picks: &mut Picks) { picks.last = &picks.next.*; }",
    ] {
        assert_circular(declarations, &[]);
    }
}

#[test]
fn a_body_that_hands_on_a_whole_input_ties_no_part_of_it_to_itself() {
    // Only `first` is named here, but the call can return `second`.
    assert_circular(
        r#"
            func second(pos pair: Pair) -> &mut Node { return pair.second; }

            func tie(pos pair: Pair)
            {
                pair.first.value = 1;

                let node = second(pair);
                node.link = &node.value;
            }
        "#,
        &["node.link = &node.value"],
    );
}

#[test]
fn a_body_can_store_a_borrow_behind_another_reference_of_the_same_value() {
    for declarations in [
        "func count(pos pair: &Pair) {}
         func link(pos pair: Pair) { count(&pair); pair.first.link = &pair.second.value; }",
        "func link(pos nodes: [&mut Node; 2]) { nodes[0].link = &nodes[1].value; }",
        "func link(pos nodes: [&mut Node; 2]) { store(&mut nodes[0].link, &nodes[1].value); }",
        "func link(pos nodes: [&mut Node; 2], i: usize, j: usize) requires(i < 2, j < 2, i != j)
         { nodes[i].link = &nodes[j].value; }",
        "func link(pos nodes: [&mut Node; 4], i: usize) requires(i < 3)
         { let value = &nodes[i + 1].value; nodes[i].link = value; }",
    ] {
        assert_circular(declarations, &[]);
    }
}

#[test]
fn elements_that_may_be_the_same_one_count_as_the_same_storage() {
    for (parameters, store) in [
        ("pos nodes: [&mut Node; 2]", "nodes[0].link = &nodes[0].value"),
        (
            "pos nodes: [&mut Node; 2], i: usize, j: usize) requires(i < 2, j < 2",
            "nodes[i].link = &nodes[j].value",
        ),
        (
            "pos nodes: [&mut Node; 2], i: usize, j: usize) requires(i < 2, j < 2, i != j",
            "store(&mut nodes[i].link, &nodes[j].value)",
        ),
    ] {
        assert_circular(&format!("func link({parameters}) {{ {store}; }}"), &[store]);
    }
}

#[test]
fn an_index_counts_with_the_value_that_it_had_when_the_borrow_was_made() {
    assert_circular(
        r#"
            func link(pos nodes: [&mut Node; 4])
            {
                let mut index: usize = 0;
                let value = &nodes[index].value;

                index = 1;
                nodes[index].link = value;
            }
        "#,
        &[],
    );

    assert_circular(
        r#"
            func link(pos nodes: [&mut Node; 4])
            {
                let mut index: usize = 1;
                let value = &nodes[index].value;

                index -= 1;
                index += 1;
                nodes[index].link = value;
            }
        "#,
        &["nodes[index].link = value"],
    );
}

const TREE: &str = r#"
    struct Tree { mut left: Node; mut right: Node; }

    func split(pos tree: &mut Tree) -> Pair { return { first = &mut tree.left, second = &mut tree.right }; }
    func link(pos pair: Pair) { pair.first.link = &pair.second.value; }
    func read(pos value: &u32) {}
"#;

#[test]
fn a_part_of_a_borrow_cannot_get_into_another_part_of_it() {
    // The caller of each body lends one borrow, so it can't see that its storage borrows from itself afterwards.
    for (declarations, source) in [
        (
            "struct Trees { tree: &mut Tree; }
             func tie(pos trees: Trees) { link({ first = &mut trees.tree.left, second = &mut trees.tree.right }); }",
            "link({ first = &mut trees.tree.left, second = &mut trees.tree.right })",
        ),
        (
            "struct Trees { tree: &mut Tree; }
             func tie(pos trees: Trees) { let pair = split(trees.tree); link(pair); }",
            "link(pair)",
        ),
        (
            "struct Trees { tree: &mut Tree; }
             func tie(pos trees: Trees) { let pair = split(trees.tree); pair.first.link = &pair.second.value; }",
            "pair.first.link = &pair.second.value",
        ),
    ] {
        assert_circular(&format!("{TREE}{declarations}"), &[source]);
    }
}

#[test]
fn a_caller_sees_that_a_call_ties_parts_of_one_storage_together() {
    for call in [
        "link(split(&mut tree));",
        "let whole = &mut tree; link({ first = &mut whole.left, second = &mut whole.right });",
    ] {
        let source = format!(
            r#"
                {DECLARATIONS}
                {TREE}

                func main()
                {{
                    let mut tree: Tree = {{ left = {{ value = 1, link = none }}, right = {{ value = 2, link = none }} }};

                    {call}
                    tree.right.value = 5;

                    if let ?value = tree.left.link {{ read(value); }}
                }}
            "#
        );

        assert_goal_state_diagnostic_kind(
            compilation(&source).check_diagnostics(),
            DiagnosticKind::CheckingConflictingBorrow,
        );
    }
}

#[test]
fn a_caller_can_hand_on_references_that_it_got_apart() {
    assert_circular(
        &format!(
            r#"
                {TREE}

                func hand_on(pos pair: Pair) {{ link(pair); }}

                func main()
                {{
                    let mut left: Node = {{ value = 1, link = none }};
                    let mut right: Node = {{ value = 2, link = none }};

                    hand_on({{ first = &mut left, second = &mut right }});
                }}
            "#
        ),
        &[],
    );
}

const CELLS: &str = r#"
    struct Cell { mut value: u32; link: core.memory.Guarded<(&u32)?>; }
    struct Cells { left: Cell; right: Cell; }
    struct Slots { mut first: &Cell; mut second: &Cell; }
    struct Hold { cells: &Cells; cell: &Cell; }

    func tie(pos slots: &mut Slots) {}
    func read(pos cell: &Cell) {}
"#;

#[test]
fn copies_of_a_shared_borrow_count_where_the_caller_lent_only_one() {
    // Code can store a borrow in guarded storage behind a shared borrow.
    for (body, expected) in [
        (
            "let mut slots: Slots = { first = &hold.cells.left, second = &hold.cells.right }; tie(&mut slots);",
            &["tie(&mut slots)"][..],
        ),
        (
            "let mut slots: Slots = { first = hold.cell, second = other.cell }; tie(&mut slots);",
            &[],
        ),
        (
            "let mut slots: Slots = { first = hold.cell, second = other.cell }; slots.second = hold.cell; tie(&mut slots);",
            &["tie(&mut slots)"],
        ),
        ("out.first = hold.cell; tie(out);", &[]),
        ("out.first = hold.cell; out.second = hold.cell; tie(out);", &["tie(out)"]),
        // The caller of this body put two borrows into `out`, so it knows that they can become the same one.
        ("out.first = out.second; tie(out); tie(out); read(out.first);", &[]),
    ] {
        assert_circular(
            &format!("{CELLS} func body(pos hold: Hold, pos other: Hold, pos out: &mut Slots) {{ {body} }}"),
            expected,
        );
    }
}

/// What the receiver of a destructor leads to belongs to others, who still use it after the value has ended.
#[test]
fn a_destructor_stores_no_borrow_that_its_receiver_ends() {
    for (store, kind) in [
        (
            "self.node.link = &self.own;",
            Some(DiagnosticKind::CheckingEscapingStorageDependency),
        ),
        (
            "self.node.link = &self.node.value;",
            Some(DiagnosticKind::CheckingCircularBorrow),
        ),
        (
            "let node = self.node; node.link = &node.value;",
            Some(DiagnosticKind::CheckingCircularBorrow),
        ),
        // Whoever ends the owner doesn't learn that one node now leads to the other.
        (
            "self.node.link = &self.second.value;",
            Some(DiagnosticKind::CheckingCircularBorrow),
        ),
        ("self.node.link = self.other;", None),
    ] {
        let source = format!(
            r#"
            module app;

            struct Node {{ mut value: i32; mut link: &i32; }}
            struct Owner {{ node: &mut Node; second: &mut Node; other: &i32; own: i32; destruct() {{ {store} }} }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        match kind {
            Some(kind) => assert_goal_state_diagnostic_kind(diagnostics, kind),
            None => assert!(!diagnostics.has_errors(), "{store}: {diagnostics:#?}"),
        }
    }
}

#[test]
fn a_callee_stores_borrows_only_where_its_input_lets_it() {
    let cursors = r#"
        struct Item { mut busy: bool; mut name: &u32; }
        struct Cursors { mut first: &[Item]; mut second: &[Item]; }

        func advance(pos cursors: &mut Cursors) {}
    "#;

    // The shared borrows come from a mutable one, but a callee can't write to the items through them.
    for body in [
        "func any(pos items: &mut [Item]) -> bool { for item in items.* { if item.busy { return true; } } return false; }",
        "struct Held { mut items: [Item; 3]; }
        func any(pos held: &mut Held) -> bool { for item in held.items { if item.busy { return true; } } return false; }",
        "func both(pos items: &mut [Item])
        {
            let mut cursors: Cursors = { first = &items.*, second = &items.* };

            advance(&mut cursors);
        }",
    ] {
        assert_circular(&format!("{cursors}{body}"), &[]);
    }
}
