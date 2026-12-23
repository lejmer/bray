use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind};
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    module app;

    struct Node { mut link: (&u32)?; mut value: u32; }
    struct Pair<T> { mut join: func(pos a: T, pos b: T) -> unit; }

    trait Supplier<T> { func supply() -> func(pos a: T, pos b: T) -> unit; }
    struct Source {}

    func link(pos a: &mut Node, pos b: &mut Node) { a.link = b.link; }
    func copy_value(pos a: &mut Node, pos b: &mut Node) writes(a.value) { a.value = b.value; }
    func inspect(pos a: &mut Node, pos b: &mut Node) executes(pure) {}

    func run<T>(pos join: func(pos a: T, pos b: T) -> unit, pos a: T, pos b: T) { join(a, b); }
    func run_both<T>(pos joins: (func(pos a: T, pos b: T) -> unit, u32), pos a: T, pos b: T) { joins.0(a, b); }
    func ignore<T>(pos join: func(pos a: T, pos b: T) -> unit) {}
    func visit<T>(pos item: T, pos each_item: func(pos item: T) -> unit) { each_item(item); }
"#;

/// Checks declarations and compares the source of each place where generic code gets a function that can store a borrow
/// where the code can't see it.
fn assert_hidden(declarations: &str, expected: &[&str]) {
    let source = format!("{DECLARATIONS}{declarations}");

    let expected = expected
        .iter()
        .map(|text| (DiagnosticKind::CheckingHiddenCallableStore, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&source), expected, "{declarations}");
}

/// Runs `assert_hidden` on statements that can use two nodes.
fn assert_hidden_in_body(statements: &str, expected: &[&str]) {
    assert_hidden(
        &format!(
            "func body() {{
                 let mut one: Node = {{ link = none, value = 1 }};
                 let mut two: Node = {{ link = none, value = 2 }};
                 {statements}
             }}"
        ),
        expected,
    );
}

#[test]
fn generic_code_cannot_get_a_function_that_may_store_a_borrow_it_cannot_see() {
    for (statements, place) in [
        (
            "run<&mut Node>(link, &mut one, &mut two);",
            "run<&mut Node>(link, &mut one, &mut two)",
        ),
        (
            "ignore<&mut Node>(lambda(pos a: &mut Node, pos b: &mut Node) { a.link = b.link; });",
            "ignore<&mut Node>(lambda(pos a: &mut Node, pos b: &mut Node) { a.link = b.link; })",
        ),
        (
            "run_both<&mut Node>((link, 1), &mut one, &mut two);",
            "run_both<&mut Node>((link, 1), &mut one, &mut two)",
        ),
        ("let pair: Pair<&mut Node> = { join = link };", "{ join = link }"),
        ("let mut pair: Pair<&mut Node> = { join = inspect }; pair.join = link;", "link"),
        // The function that gets the borrow of the field can put any function there.
        (
            "let mut pair: Pair<&mut Node> = { join = inspect };
             let slot: &mut func(pos a: &mut Node, pos b: &mut Node) -> unit = &mut pair.join;",
            "&mut pair.join",
        ),
        // A caller of the value hands generic code any function.
        (
            "let taker: func(pos join: func(pos a: &mut Node, pos b: &mut Node) -> unit) -> unit = ignore<&mut Node>;",
            "ignore<&mut Node>",
        ),
    ] {
        assert_hidden_in_body(statements, &[place]);
    }
}

#[test]
fn an_implementation_cannot_return_such_a_function_for_a_type_that_hides_the_borrow() {
    for (function, expected) in [("link", &["link"][..]), ("copy_value", &[])] {
        assert_hidden(
            &format!(
                "impl Source(Supplier<&mut Node>)
                 {{ func supply() -> func(pos a: &mut Node, pos b: &mut Node) -> unit {{ return {function}; }} }}"
            ),
            expected,
        );
    }
}

#[test]
fn generic_code_can_get_a_function_whose_declaration_rules_the_store_out() {
    for statements in [
        "run<&mut Node>(copy_value, &mut one, &mut two);",
        "run<&mut Node>(inspect, &mut one, &mut two);",
        "run_both<&mut Node>((copy_value, 1), &mut one, &mut two);",
        "let mut pair: Pair<&mut Node> = { join = copy_value }; pair.join = inspect;",
        // The declaration is known through a variable and a conversion.
        "let held: func(pos a: &mut Node, pos b: &mut Node) -> unit = copy_value; ignore<&mut Node>(held);",
        "let held = lambda(pos a: &mut Node, pos b: &mut Node) writes() {}
             as func(pos a: &mut Node, pos b: &mut Node) -> unit;
         ignore<&mut Node>(held);",
        // A lambda keeps its promise when its place states less.
        "ignore<&mut Node>(lambda(pos a: &mut Node, pos b: &mut Node) writes() {});",
        // Only one input leads to storage, and no other one brings a borrow.
        "visit<&mut Node>(&mut one, lambda(pos item: &mut Node) { item.value = 3; });",
        // The values that the borrows lead to hold no borrow.
        "ignore<&mut u32>(lambda(pos a: &mut u32, pos b: &mut u32) { a.* = b.*; });",
        "ignore<&u32>(lambda(pos a: &u32, pos b: &u32) {});",
        // The generic code sees the borrow.
        "let join: func(pos a: &mut Node, pos b: &mut Node) -> unit = link; join(&mut one, &mut two);",
    ] {
        assert_hidden_in_body(statements, &[]);
    }
}

#[test]
fn a_value_with_an_unknown_declaration_counts_as_what_its_type_states() {
    const CONVERTED: &str = "join as func(pos a: &mut Node, pos b: &mut Node) -> unit";

    for (clause, value, expected) in [
        ("", "join", &["ignore<&mut Node>(join)"][..]),
        // A conversion forgets what the value promised, but the value still keeps it.
        ("writes(a.value)", CONVERTED, &[]),
    ] {
        assert_hidden(
            &format!(
                "func pass(pos join: func(pos a: &mut Node, pos b: &mut Node) -> unit {clause})
                 {{ ignore<&mut Node>({value}); }}"
            ),
            expected,
        );
    }
}

#[test]
fn an_implementation_can_call_a_function_that_generic_code_gave_it() {
    assert_hidden(
        "struct Mapped<T, U> { item: T; map: func(pos value: T) -> U; }
         trait Produce<U> { consume func produce() -> U; }
         impl Mapped<T, U>(Produce<U>) { consume func produce() -> U { return self.map(self.item); } }",
        &[],
    );
}

#[test]
fn functions_of_types_and_traits_are_checked_by_their_declarations() {
    let declarations = "
        struct Links<T>
        {
            static func link(pos a: &mut Node, pos b: &mut Node) { a.link = b.link; }
            static func copy_value(pos a: &mut Node, pos b: &mut Node) writes(a.value) { a.value = b.value; }
            static func inspect(pos a: &mut Node, pos b: &mut Node) executes(pure) {}
        }

        trait Joins
        {
            static func join(pos a: &mut Node, pos b: &mut Node);
            static func keep(pos a: &mut Node, pos b: &mut Node) writes(a.value);
        }

        trait Merges
        {
            static func merge(pos a: &mut Self, pos b: &mut Self);
            static func look(pos a: &mut Self, pos b: &mut Self) executes(pure) {}
        }

        impl NodeMerges = Node(Merges) { static func merge(pos a: &mut Self, pos b: &mut Self) { a.link = b.link; } }
    ";

    for (value, is_hidden) in [
        ("Links<u8>.link", true),
        ("Links<u8>.copy_value", false),
        ("Links<u8>.inspect", false),
        ("T.join", true),
        ("T(Joins).join", true),
        ("T.keep", false),
        ("Node.merge", true),
        ("Node(Merges).merge", true),
        ("Node.look", false),
    ] {
        let call = format!("ignore<&mut Node>({value})");

        assert_hidden(
            &format!("{declarations} func hand<T>() with(T: Joins) {{ {call}; }}"),
            &[call.as_str()][..usize::from(is_hidden)],
        );
    }
}

#[test]
fn the_error_suggests_stating_what_the_function_changes() {
    let application = compilation(&format!("{DECLARATIONS}func body() {{ ignore<&mut Node>(link); }}"));

    let diagnostics = application.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingHiddenCallableStore);

    let notes = diagnostics
        .iter()
        .flat_map(|diagnostic| diagnostic.notes())
        .map(|note| note.kind())
        .collect::<Vec<_>>();

    assert_eq!(notes, [DiagnosticNoteKind::LimitCallableWrites]);
}
