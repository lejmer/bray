//! Slices and trait views, whose size varies, where a place would have to hold one.

use bray_diagnostics::{
    DiagnosticArgValue, DiagnosticKind, DiagnosticRelatedLocationKind, DiagnosticStoredTypeProblem,
};
use bray_messages::DiagnosticRenderer;
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = "module app; trait Counter { func total() -> u32; }";

fn problems(declaration: &str) -> Vec<DiagnosticStoredTypeProblem> {
    let compilation = compilation(&format!("{DECLARATIONS} {declaration}"));
    let diagnostics = compilation.check_diagnostics();

    if diagnostics.has_errors() {
        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingInvalidStoredType);
    }

    diagnostics
        .errors()
        .flat_map(|error| error.args())
        .filter_map(|arg| match arg.value() {
            DiagnosticArgValue::StoredTypeProblem(problem) => Some(*problem),
            _ => None,
        })
        .collect()
}

#[test]
fn a_declaration_cannot_hold_a_slice_or_a_view_by_value() {
    use DiagnosticStoredTypeProblem::{Slice, TraitView};

    for (declaration, expected) in [
        ("func read(pos counter: view Counter) {}", TraitView),
        ("func read(pos bytes: [u8]) {}", Slice),
        ("func read(pos counters: [view Counter; 2]) {}", TraitView),
        ("func read(pos pair: (u8, [u8])) {}", Slice),
        ("func read(pos pair: &(u8, [u8])) {}", Slice),
        ("func read(pos call: func(pos counter: view Counter)) {}", TraitView),
        ("func make() -> view Counter { return make(); }", TraitView),
        ("struct Held { counter: view Counter; }", TraitView),
        (
            "struct Bytes {} impl Bytes { type Content = [u8]; } func read(pos bytes: Bytes.Content) {}",
            Slice,
        ),
        ("func read(pos bytes: [u8; 4]) { let part: [u8] = bytes[1..2]; }", Slice),
        (
            "func read(pos counter: box view Counter) { let held: view Counter = counter.*; }",
            TraitView,
        ),
        ("func run() { let call = lambda(pos bytes: [u8]) {}; }", Slice),
        (
            "func run() { let call = lambda() -> view Counter { return call(); }; }",
            TraitView,
        ),
        ("func convert(pos bytes: [u8; 4]) { let part = bytes as [u8]; }", Slice),
        ("struct Bytes { content: [u8]; } struct Outer { bytes: Bytes; }", Slice),
    ] {
        assert_eq!(problems(declaration), [expected], "{declaration}");
    }
}

#[test]
fn a_slice_or_a_view_cannot_be_taken_out_of_a_box() {
    for body in [
        "let taken = counter.*;",
        "let taken = bytes.*;",
        "_ = counter.*;",
        "let taken = (counter.*, 1);",
        "let taken = [counter.*];",
        "hold(counter.*);",
        "hold(bytes.*);",
        "compare(counter.*, 1);",
        "either(bytes.*);",
    ] {
        let compilation = compilation(&format!(
            r#"{DECLARATIONS}
            func hold<T>(pos value: T) with(disposable<T>()) {{}}
            func compare<T>(pos value: T, pos other: usize) with(T: Copyable) {{}}
            func number(pos value: u32) {{}}
            func flag(pos value: bool) {{}}
            overload either = {{ number, flag }}
            func take(pos counter: box view Counter, pos bytes: box[Heap] [u8]) {{ {body} }}"#
        ));

        let errors = compilation.check_diagnostics().errors().map(|error| error.kind());

        assert_eq!(Vec::from_iter(errors), [DiagnosticKind::CheckingUnsizedValue], "{body}");
    }
}

#[test]
fn the_error_about_a_value_without_a_fixed_size_names_it_as_written() {
    for (value, message) in [
        (
            "held.counter.*",
            "'held.counter.*' has the type view app.Counter, which has no fixed size",
        ),
        ("bytes[1..2]", "'bytes[1..2]' has the type [u8], which has no fixed size"),
    ] {
        let compilation = compilation(&format!(
            "{DECLARATIONS} struct Held {{ counter: box view Counter; }}
            func take(pos held: Held, pos bytes: [u8; 4]) {{ let taken = {value}; }}"
        ));

        let error = compilation
            .check_diagnostics()
            .errors()
            .next()
            .expect("the program has an error");

        assert_eq!(DiagnosticRenderer::english().render(error).message(), message);
    }
}

#[test]
fn a_slice_and_a_view_are_used_in_place() {
    for declaration in [
        "func read(pos counter: box view Counter) -> u32 { let borrowed = &counter.*; return borrowed.total(); }",
        "func read(pos counter: box view Counter) -> u32 { match counter.* { case inner { return inner.total(); } } }",
        "func read(pos counters: &[box view Counter]) -> u32 { return counters[0].total(); }",
        "func read(pos bytes: [u8; 4]) -> usize { return bytes[1..2].length(); }",
        "struct Bytes {} impl Bytes { type Content = [u8]; } func read(pos bytes: &Bytes.Content) {}",
    ] {
        assert_eq!(problems(declaration), [], "{declaration}");
    }
}

const GENERIC_DECLARATIONS: &str = r#"
    struct Held<T> { value: T; }

    union Choice<T>
    {
        Full(value: Held<T>);
        Empty;
    }

    func take<T>(pos value: T?) with(disposable<T>()) {}

    func make<T>() -> T { return make<T>(); }

    func local<T>(pos value: &T) with(disposable<T>()) { let copy: T? = none; }

    func drain<T>(pos value: box T) with(disposable<T>()) { let taken = value.*; }

    func through<T>(pos value: &T) with(disposable<T>()) { local(value); }

    func lambda_in<T>(pos value: &T) with(disposable<T>()) { let call = lambda(pos inner: T?) {}; }

    struct Tool {}

    impl Tool { func use_value<T>(pos value: T?) with(disposable<T>()) {} }

    func length<T>(pos values: &[T], pos first: &T) -> usize { return values.length(); }
"#;

/// Checks declarations and compares the text of each error for a slice or a view, in source order.
fn assert_unsized(declarations: &str, expected: &[&str]) {
    let source = format!("{DECLARATIONS}{GENERIC_DECLARATIONS}{declarations}");

    let expected = expected
        .iter()
        .map(|text| (DiagnosticKind::CheckingInvalidStoredType, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&source), expected, "{declarations}");
}

#[test]
fn the_error_points_at_the_written_type() {
    assert_unsized(
        r#"
            struct Stored { bytes: [u8]; }

            func read(pos bytes: [u8]?) -> view Counter { return read(none); }

            const NOTHING: [u8]? = none;

            func run()
            {
                let call = lambda(pos bytes: (u8, [u8])) -> [u8; 2] { return [1, 2]; };
                let other = lambda() -> [u8]? { return none; };
            }
        "#,
        &[
            "[u8]",
            "[u8]?",
            "view Counter",
            "[u8]?",
            "(u8, [u8])",
            "[u8]?",
        ],
    );
}

#[test]
fn a_generic_type_that_holds_a_value_cannot_get_a_slice_or_a_view() {
    assert_unsized(
        r#"
            struct Field { held: Held<[u8]>; }

            func read(pos held: &Held<view Counter>) {}

            func choose(pos choice: &[Choice<[u8]>]) {}

            func run()
            {
                let nothing: Held<[u8]>? = none;
            }
        "#,
        &[
            "Held<[u8]>",
            "&Held<view Counter>",
            "&[Choice<[u8]>]",
            "Held<[u8]>?",
        ],
    );
}

#[test]
fn a_generic_function_that_needs_a_value_cannot_get_a_slice_or_a_view() {
    assert_unsized(
        r#"
            func run(pos bytes: &[u8], pos counter: &view Counter, pos owned: box[Heap] [u8], pos tool: &Tool)
            {
                take<[u8]>(none);
                _ = make<view Counter>();
                local(bytes);
                through(bytes);
                lambda_in(bytes);
                tool.use_value<[u8]>(none);
                drain(owned);
            }
        "#,
        &[
            "take<[u8]>(none)",
            "make<view Counter>()",
            "local(bytes)",
            "through(bytes)",
            "lambda_in(bytes)",
            "tool.use_value<[u8]>(none)",
            "drain(owned)",
        ],
    );
}

#[test]
fn a_method_call_on_a_type_with_an_error_adds_no_error() {
    assert_unsized(
        r#"
            impl Held<T> with(disposable<T>()) { func keep(pos value: T?) {} }

            func run(pos held: &Held<[u8]>)
            {
                held.keep(none);
                held.keep(none);
            }
        "#,
        &["&Held<[u8]>"],
    );
}

#[test]
fn a_generic_declaration_that_only_borrows_can_get_a_slice_or_a_view() {
    assert_unsized(
        r#"
            func run(pos rows: &[[u8; 2]], pos bytes: &[u8], pos counter: &view Counter)
            {
                _ = length(rows, &rows[0]);
                borrow(bytes);
                borrow(counter);
            }

            func borrow<T>(pos value: &T) { let shared = value; let nested: (&T)? = none; }
        "#,
        &[],
    );
}

#[test]
fn the_error_at_a_generic_use_shows_the_declaration_that_needs_a_value() {
    let compilation = compilation(&format!(
        "{DECLARATIONS}{GENERIC_DECLARATIONS} func bad(pos held: &Held<[u8]>) {{}}"
    ));

    let diagnostics = compilation.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingInvalidStoredType);

    assert!(diagnostics.errors().all(|diagnostic| {
        diagnostic
            .related_locations()
            .iter()
            .any(|related| related.kind() == DiagnosticRelatedLocationKind::FixedSizeNeeded)
    }));
}

#[test]
fn a_type_that_is_wrong_for_every_argument_is_an_error_where_it_is_written() {
    assert_unsized(
        r#"
            struct Row<T> { cells: &Held<[T]>; }

            func read<T>(pos held: &Held<[T]>) {}

            func hold<T>() with(disposable<T>()) { let nothing: Held<[T]>? = none; }

            func fine<T>(pos held: &Held<(T, T)>, pos rows: &Held<box[Heap] [T]>) {}

            func run() { hold<u8>(); }
        "#,
        &["&Held<[T]>", "&Held<[T]>", "Held<[T]>?"],
    );
}
