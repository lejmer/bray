use bray_compilation::{Compilation, CompilationRequest, SelectedTarget};
use bray_diagnostics::DiagnosticNoteKind;
use bray_messages::DiagnosticRenderer;

use crate::core_library::core_library_dependency;
use crate::test_support::{compilation, package_identity, source_input};

/// Returns the kind and the text of the help for the only error of a program with this declaration.
fn help(declaration: &str) -> (DiagnosticNoteKind, String) {
    let compilation = compilation(&format!("module app;\n{declaration}"));
    let diagnostic = bray_testing::single_diagnostic(compilation.check_diagnostics());
    let rendered = DiagnosticRenderer::english().render(diagnostic);

    let [note] = rendered.notes() else {
        panic!("{declaration}: {:?}", rendered.notes());
    };

    (diagnostic.notes()[0].kind(), note.message().to_owned())
}

#[test]
fn an_operation_that_may_not_fit_names_the_requirement_that_it_needs() {
    for (signature, operation, requirement) in [
        (
            "const func area(pos width: u32, height: u32) -> u32",
            "width * height",
            "width * height <= u32.MAX",
        ),
        (
            "const func minutes(pos count: i64) -> i64",
            "count * 60",
            "count * 60 >= i64.MIN && count * 60 <= i64.MAX",
        ),
        (
            "const func next(pos value: usize) -> usize",
            "value + 1",
            "value + 1 <= usize.MAX",
        ),
        ("const func previous(pos value: u8) -> u8", "value - 1", "value - 1 >= 0"),
        ("const func next(pos value: i8) -> i8", "value + 1", "value + 1 <= i8.MAX"),
        ("const func larger(pos value: i8) -> i8", "value - -1", "value - -1 <= i8.MAX"),
        ("const func opposite(pos value: i16) -> i16", "-value", "value != i16.MIN"),
        (
            "const func power(pos value: i32, exponent: i32) -> i32",
            "value ** exponent",
            "exponent >= 0 && value ** exponent >= i32.MIN && value ** exponent <= i32.MAX",
        ),
        (
            "const func half(pos value: i32, by: i32) -> i32",
            "value / by",
            "by != 0 && (by != -1 || value != i32.MIN)",
        ),
        ("const func opposite(pos value: i32) -> i32", "value / -1", "value != i32.MIN"),
        (
            "const func area(pos width: u32, height: u32) -> u32",
            "width\n    * height",
            "width * height <= u32.MAX",
        ),
        ("const func shifted(pos value: u32, by: u32) -> u32", "value << by", "by < 32"),
        (
            "func sum(pos left: u8, right: u8) -> u8 executes(total)",
            "left + right",
            "left + right <= u8.MAX",
        ),
    ] {
        let (kind, text) = help(&format!("{signature} {{ return {operation}; }}"));

        assert_eq!(kind, DiagnosticNoteKind::RequireIntegerOperation, "{signature}");

        assert!(
            text.starts_with(&format!("Add `requires(assert({requirement}))` to this declaration")),
            "{signature}: {text}"
        );
    }
}

#[test]
fn an_operation_on_other_values_names_no_requirement() {
    for declaration in [
        "const func raised(pos value: u8) -> u8 { let mut held: u8 = value; held += 1; return held; }",
        "const func sum(pos values: [u32; 3]) -> u32
         {
             let mut total: u32 = 0;
             for value in values { total += value.*; }
             return total;
         }",
        "struct Pair { left: u32; const func twice() -> u32 { return self.left * 2; } }",
        // The requirement would speak of the value at the call.
        "const func scaled(pos mut value: u8) -> u8 requires(value <= 100) { value = value * 2; return value * 2; }",
        // The requirements of a callable say nothing about its default values.
        "const func reach(pos from: u32, by: u32 = from + 1) -> u32 { return by; }",
        // The trait member decides what its implementations can require.
        "trait Twice { const func twice() -> Self; }
         impl NumberTwice = u32(Twice) { const func twice() -> u32 { return self * 2; } }",
        // No value of an input helps here.
        "const func broken(pos value: u32) -> u32 { return value / 0; }",
        "const func broken(pos value: u32) -> u32 { return value << 32; }",
    ] {
        let (kind, text) = help(declaration);

        assert_eq!(kind, DiagnosticNoteKind::GuardIntegerOperation, "{declaration}");
        assert!(text.contains("`saturating_add`") && text.contains("`checked_add`"), "{text}");
    }
}

#[test]
fn a_declaration_with_the_named_requirement_is_valid() {
    for (signature, operation) in [
        ("area(pos width: u32, height: u32) -> u32", "width * height"),
        ("previous(pos value: u8) -> u8", "value - 1"),
        ("opposite(pos value: i16) -> i16", "-value"),
        ("power(pos value: i32, exponent: i32) -> i32", "value ** exponent"),
        ("half(pos value: i32, by: i32) -> i32", "value / by"),
    ] {
        let (_, text) = help(&format!("const func {signature} {{ return {operation}; }}"));

        let clause = text
            .strip_prefix("Add `")
            .and_then(|text| text.split_once('`'))
            .unwrap_or_else(|| panic!("the help names a clause: {text}"))
            .0;

        let source = format!("module app;\nconst func {signature} {clause} {{ return {operation}; }}");

        let request = CompilationRequest::new(package_identity(), vec![source_input(&source, 0)])
            .with_dependency_interfaces([core_library_dependency(&SelectedTarget::baseline())]);

        let compilation = Compilation::load(request);

        bray_testing::assert_goal_state_diagnostic_outcome(compilation.check_diagnostics(), None, &source);
    }
}
