use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    module app;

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

    let origin = diagnostic.related_locations()[0].span().range();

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
fn elements_of_one_collection_count_as_the_same_storage() {
    assert_circular(
        "func link(pos nodes: [&mut Node; 2]) { nodes[0].link = &nodes[1].value; }",
        &["nodes[0].link = &nodes[1].value"],
    );
}
