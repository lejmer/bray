use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    module app;

    struct Owner { mut id: box i32; }
    struct Watch { mut seen: &Owner; destruct() { let id = self.seen.id.*; } }
    struct Plain { mut seen: &Owner; }
    struct Link { mut next: (&Link)?; mut id: box i32; destruct() { if let ?next = self.next { let id = next.id.*; } } }

    struct Watched { mut owner: Owner; mut watch: Watch?; }
    struct Watching { mut watch: Watch?; mut owner: Owner; }
    struct PlainWatching { mut watch: Plain?; mut owner: Owner; }
    struct Around { mut inner: Watching; mut late: Owner; }
    union Shape { Both(mut watch: Watch?, mut owner: Owner); Empty; }

    func own() -> Owner { return { id = box(1) }; }
    func link() -> Link { return { next = none, id = box(1) }; }
    func watching() -> Watching { return { watch = none, owner = own() }; }
    func fill(pos place: &mut Watch?, pos owner: &Owner) { place.* = { seen = owner }; }
    func check(pos owner: &Owner) { assert(owner.id.* > 0, "an owner has an id"); }
"#;

/// Checks a body and compares the borrows whose storage ends before the part that holds them.
fn assert_ended_parts(body: &str, expected: &[&str]) {
    let source = format!("{DECLARATIONS}func run(pos position: usize) requires(position < 2) {{ {body} }}");

    let expected = expected
        .iter()
        .map(|text| (DiagnosticKind::CheckingBorrowedPartEndsFirst, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&source), expected, "{body}");
}

#[test]
fn a_part_with_a_destructor_only_borrows_from_parts_that_end_after_it() {
    // The last field, element or member ends first.
    assert_ended_parts(
        "let mut value = watching(); value.watch = { seen = &value.owner };",
        &["&value.owner"],
    );

    assert_ended_parts(
        "let mut value: Watched = { owner = own(), watch = none }; value.watch = { seen = &value.owner };",
        &[],
    );

    assert_ended_parts(
        "let mut value: (Watch?, Owner) = (none, own()); value.0 = { seen = &value.1 };",
        &["&value.1"],
    );

    assert_ended_parts(
        "let mut value: (Owner, Watch?) = (own(), none); value.1 = { seen = &value.0 };",
        &[],
    );

    assert_ended_parts(
        r#"
            let mut value = Shape.Both(watch = none, owner = own());

            if let .Both(watch = mut watch, owner = owner) = value
            {
                watch = { seen = &owner };
            }
        "#,
        &["&owner"],
    );
}

#[test]
fn an_element_with_a_destructor_only_borrows_from_elements_before_it() {
    let checked = |assignment: &str, expected: &[&str]| {
        assert_ended_parts(&format!("let mut links: [Link; 2] = [link(), link()]; {assignment}"), expected);
    };

    checked("links[0].next = &links[1];", &["&links[1]"]);
    checked("links[1].next = &links[0];", &[]);
    checked("if position > 0 { links[0].next = &links[position]; }", &["&links[position]"]);
}

#[test]
fn a_part_without_cleanup_borrows_from_any_other_part() {
    assert_ended_parts(
        "let mut value: PlainWatching = { watch = none, owner = own() }; value.watch = { seen = &value.owner };",
        &[],
    );
}

#[test]
fn borrows_between_the_parts_of_a_value_are_found_wherever_the_value_is() {
    assert_ended_parts(
        "let mut value = box(watching()); value.watch = { seen = &value.owner };",
        &["&value.owner"],
    );

    // The borrowed part lies outside the value that holds the borrow.
    assert_ended_parts(
        "let mut value: Around = { inner = watching(), late = own() }; value.inner.watch = { seen = &value.late };",
        &["&value.late"],
    );

    assert_ended_parts(
        "let mut value = watching(); let owner = &value.owner; value.watch = { seen = owner };",
        &["&value.owner"],
    );

    assert_ended_parts(
        "let mut value = watching(); fill(&mut value.watch, &value.owner);",
        &["&value.owner"],
    );
}

#[test]
fn a_borrow_between_parts_is_found_on_every_way_that_ends_the_value() {
    // The value that the assignment replaces ends.
    assert_ended_parts(
        "let mut value = watching(); value.watch = { seen = &value.owner }; value = watching();",
        &["&value.owner"],
    );

    // The value ends with the borrow when the call panics.
    assert_ended_parts(
        "let mut value = watching(); value.watch = { seen = &value.owner }; check(&value.owner); value.watch = none;",
        &["&value.owner"],
    );

    assert_ended_parts(
        r#"
            for i in 0..3
            {
                let mut value = watching();

                if i == 1
                {
                    value.watch = { seen = &value.owner };

                    break;
                }
            }
        "#,
        &["&value.owner"],
    );
}

#[test]
fn a_borrow_in_a_variable_of_its_own_ends_before_the_value_it_borrows() {
    assert_ended_parts(
        "let mut watch: Watch? = none; let value = watching(); watch = { seen = &value.owner };",
        &[],
    );
}

#[test]
fn an_error_about_borrowed_parts_names_the_borrow_and_the_value() {
    let compilation = compilation(&format!(
        "{DECLARATIONS}func run() {{ let mut value = watching(); value.watch = {{ seen = &value.owner }}; }}"
    ));

    assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingBorrowedPartEndsFirst);
}
