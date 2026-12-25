//! A variable or parameter that nothing reads gives a warning.

use bray_diagnostics::{DiagnosticKind, SeverityKind};
use bray_messages::DiagnosticRenderer;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

fn warnings(source: &str, kind: DiagnosticKind) -> Vec<String> {
    let compilation = compilation(source);
    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");

    diagnostics
        .by_kind(kind)
        .map(|diagnostic| {
            assert_eq!(diagnostic.severity(), SeverityKind::Warning);

            DiagnosticRenderer::english().render(diagnostic).message().to_owned()
        })
        .collect()
}

fn unread_variables(source: &str) -> Vec<String> {
    warnings(&format!("module app;\n\n{source}\n"), DiagnosticKind::BindingUnreadVariable)
}

/// Returns the source text of each store whose value nothing reads.
fn unread_stores(body: &str) -> Vec<String> {
    let source = format!(
        "module app;\n\nfunc run(pos flag: bool, pos given: (i32, i32)) -> i32 {{ {body} }}\n\nfunc use_value(pos value: i32) {{ _ = value; }}\n"
    );

    let compilation = compilation(&source);
    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");

    diagnostics
        .by_kind(DiagnosticKind::CheckingUnreadStore)
        .map(|diagnostic| {
            let span = diagnostic.primary_span().expect("a warning about a store has a span");

            let range = compilation
                .text_span(span)
                .range()
                .to_usize_range()
                .expect("a source fits in memory");

            source[range].to_owned()
        })
        .collect()
}

#[test]
fn each_warning_shows_what_nothing_reads() {
    for (body, kind) in [
        ("let value: i32 = 1; return 0;", DiagnosticKind::BindingUnreadVariable),
        (
            "let mut value: i32 = 1; value = 2; return value;",
            DiagnosticKind::CheckingUnreadStore,
        ),
    ] {
        let compilation = compilation(&format!("module app;\n\nfunc run() -> i32 {{ {body} }}\n"));

        assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), kind);
    }
}

#[test]
fn a_value_that_is_replaced_or_dropped_unread_gives_a_warning() {
    for (body, stores) in [
        ("let mut value: i32 = 1; value = 2; return value;", vec!["mut value"]),
        (
            "let mut value: i32 = 1; use_value(value); value = 2; return 0;",
            vec!["value = 2"],
        ),
        (
            "let mut value: i32 = 1; if flag { value = 2; } else { value = 3; } return value;",
            vec!["mut value"],
        ),
        (
            "let mut pair: (i32, i32) = given; use_value(pair.0); pair.0 = 2; return 0;",
            vec!["pair.0 = 2"],
        ),
    ] {
        assert_eq!(unread_stores(body), stores, "{body}");
    }
}

#[test]
fn a_value_that_a_path_can_read_gives_no_warning() {
    for body in [
        "let mut value: i32 = 1; if flag { value = 2; } return value;",
        "let mut value: i32 = 0; while value < 10 { value = value + 1; } return value;",
        "let mut value: i32 = 1; use_value(value); value = 2; _ = value; return 0;",
        "let mut pair: (i32, i32) = given; pair.0 = 2; return pair.0 + pair.1;",
        "let mut value: i32 = 1; let place: &mut i32 = &mut value; place.* = 2; value = 3; return 0;",
    ] {
        assert!(unread_stores(body).is_empty(), "{body}");
    }
}

#[test]
fn an_unread_variable_or_parameter_gives_a_warning() {
    for (source, names) in [
        ("func main() { let value: i32 = 1; }", vec!["value"]),
        // Freeing the memory of a box does nothing that a program can observe.
        ("func main() { let value: box i32 = box(1); }", vec!["value"]),
        ("func main() { let mut value: i32 = 1; value = 2; }", vec!["value"]),
        (
            "struct Point { mut x: i32; }\n\nfunc run(pos given: Point) { let mut point: Point = given; point.x = 1; }",
            vec!["point"],
        ),
        (
            "func main() { let (first, second): (i32, i32) = (1, 2); _ = first; }",
            vec!["second"],
        ),
        (
            "func run(pos first: i32, pos second: i32) -> i32 { return first; }",
            vec!["second"],
        ),
        (
            "func run(pos given: i32?) -> i32 { match given { case ?value { return 1; } case none { return 0; } } }",
            vec!["value"],
        ),
        (
            "func main() { let call = lambda (pos given: i32) -> i32 { let inner: i32 = given; return 1; }; _ = call(1); }",
            vec!["inner"],
        ),
        (
            "struct Lock { }\n\nimpl Lock { enter() -> bool { return true; } exit(pos lease: bool) {} }\n\nfunc run(pos lock: Lock) { with lease = lock { _ = 1; } }",
            vec!["lease"],
        ),
    ] {
        let expected = names.iter().map(|name| format!("'{name}' is never read")).collect::<Vec<_>>();

        assert_eq!(unread_variables(source), expected, "{source}");
    }
}

#[test]
fn a_name_that_something_reads_gives_no_warning() {
    for source in [
        // An explicit discard reads the value.
        "func main() { let value: i32 = 1; _ = value; }",
        "func run(pos value: i32) { _ = value; }",
        // An operation that replaces a value with an assignment operator reads it.
        "func main() { let mut value: i32 = 1; value += 2; }",
        // An assignment through a reference changes the variable that it refers to.
        "struct Point { mut x: i32; }\n\nfunc run(pos point: &mut Point) { point.x = 1; }",
        // The expected type decides which parameters a lambda takes.
        "func main() { let call = lambda (pos given: i32) -> i32 { return 1; }; _ = call(1); }",
        // A condition reads a parameter.
        "func run(pos value: i32) requires(value > 0) {}",
        // A later default reads a parameter.
        "func run(pos value: i32, other: i32 = value) -> i32 { return other; }",
        // A field initializer reads it.
        "struct Point { x: i32; }\n\nfunc run(pos x: i32) -> Point { return { x = x }; }",
        // A pattern binds a name for its branch.
        "func run(pos given: i32?) -> i32 { match given { case ?value { return value; } case none { return 0; } } }",
        "func run(pos given: i32?) -> i32 { if let ?value = given { return value; } return 0; }",
        "union State { Ready; Failed(pos code: i32); }\n\nfunc run(pos given: State) -> i32 { match given { case Failed(code) { return code; } case Ready { return 0; } } }",
        // A pattern that matches a place names a part of it.
        "struct Slot { mut next: i32?; }\n\nfunc run(pos slot: &mut Slot) { if let ?mut next = slot.next { next = 1; } }",
        "struct Item { mut size: i32; }\n\nstruct Slot { mut item: Item?; }\n\nfunc run(pos slot: &mut Slot) { if let ?mut item = slot.item { item.size = 1; } }",
        // A scoped use passes the result of its body on.
        "struct Lock { }\n\nimpl Lock { enter() -> bool { return true; } exit(pos lease: bool) {} }\n\nfunc run(pos lock: Lock) -> i32 { let value: i32 = with _ = lock { yield 1; }; return value; }",
        // The trait decides which parameters its implementations take.
        "trait Reads { func read(pos amount: i32) -> i32; }\n\nstruct Empty {}\n\nimpl Empty(Reads) { func read(pos amount: i32) -> i32 { return 0; } }",
        "trait Reads { func read(pos amount: i32) -> i32 { return 0; } }",
        // Scoped use decides the parameter of its exit.
        "struct Lock { }\n\nimpl Lock { enter() -> bool { return true; } exit(pos lease: bool) {} }\n\nfunc run(pos lock: Lock) { with _ = lock { _ = 1; } }",
        // Ending the value runs its destructor.
        "struct Guard { destruct() {} }\n\nfunc run(pos guard: Guard) {}\n\nfunc main() { let guard: Guard = {}; }",
        // The caller can supply a type with a destructor.
        "func drop<T>(pos value: T) with(disposable<T>()) {}",
        // A name in a callable type describes a parameter.
        "func run(pos call: func(pos amount: i32) -> i32) -> i32 { return call(1); }",
    ] {
        assert!(unread_variables(source).is_empty(), "{source}");
    }
}
