//! Slices and trait views, whose size varies, where a place would have to hold one.

use bray_diagnostics::{DiagnosticArgValue, DiagnosticKind, DiagnosticStoredTypeProblem};

use crate::test_support::compilation;

const DECLARATIONS: &str = "module app; trait Counter { func total() -> u32; }";

fn problems(declaration: &str) -> Vec<DiagnosticStoredTypeProblem> {
    let compilation = compilation(&format!("{DECLARATIONS} {declaration}"));
    let diagnostics = compilation.check_diagnostics();

    if diagnostics.has_errors() {
        bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingInvalidStoredType);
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
    ] {
        let compilation = compilation(&format!(
            "{DECLARATIONS} func take(pos counter: box view Counter, pos bytes: box[Heap] [u8]) {{ {body} }}"
        ));

        let errors = compilation.check_diagnostics().errors().map(|error| error.kind());

        assert_eq!(Vec::from_iter(errors), [DiagnosticKind::CheckingUnsizedValue], "{body}");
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
