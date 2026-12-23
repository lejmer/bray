use bray_diagnostics::DiagnosticKind;

use crate::test_support::compilation;

const COUNTERS: &str = r#"
    module app;

    trait Counter { func total() -> u32; mut func add(pos amount: u32); }

    struct Single { mut value: u32; }

    impl SingleCounter = Single(Counter)
    {
        func total() -> u32 { return self.value; }
        mut func add(pos amount: u32) { self.value = amount; }
    }

    struct Held { value: &u32; }

    impl HeldCounter = Held(Counter)
    {
        func total() -> u32 { return self.value.*; }
        mut func add(pos amount: u32) {}
    }

    struct Policy<T> { mut pointer: DataPointer<T>; }

    struct Other { value: u32; }

    impl OtherCounter = Other(Counter)
    {
        func total() -> u32 { return self.value; }
        mut func add(pos amount: u32) {}
    }

    struct Holder { counter: box view Counter; }

    func make() -> box Single { return box(Single { value = 1 }); }
    func take(pos counter: box view Counter) {}
    func take_present(pos counter: (box view Counter)?) {}
    func look(pos counter: &box view Counter) {}
"#;

/// Checks that every body has exactly the expected errors, and names all that don't.
fn assert_error_kinds(bodies: &[&str], expected: &[DiagnosticKind]) {
    let failing = bodies
        .iter()
        .map(|body| (*body, error_kinds(body)))
        .filter(|(_, kinds)| kinds != expected)
        .collect::<Vec<_>>();

    assert!(failing.is_empty(), "{failing:#?}");
}

fn error_kinds(body: &str) -> Vec<DiagnosticKind> {
    compilation(&format!("{COUNTERS}{body}"))
        .check_diagnostics()
        .errors()
        .map(|error| error.kind())
        .collect()
}

#[test]
fn an_existing_box_becomes_a_view_where_one_is_expected() {
    assert_error_kinds(
        &[
            "func caller(pos single: box Single) { let counter: box view Counter = single; }",
            "func caller(pos single: box[Heap] Single) { let counter: box[Heap] view Counter = single; }",
            "func caller() { let counter: box view Counter = make(); }",
            "func caller(pos single: box Single) -> box view Counter { return single; }",
            "func caller(pos single: box Single) -> (box view Counter)? { return single; }",
            "func caller(pos single: box Single) { take(single); take(make()); take_present(make()); }",
            "func caller(pos single: box Single) { let holder = Holder { counter = single }; }",
            "func caller(pos single: box Single) { let counters: [box view Counter; 2] = [single, make()]; }",
            "func caller(pos single: box Single) { let counters: (box view Counter, u32) = (single, 1); }",
            "func caller(pos single: box Single) { let nested: box box view Counter = box(single); }",
            "func caller(pos single: box Single) { let mut counter: box view Counter = make(); counter = single; }",
            "func caller(pos singles: (box Single, u32)) { let counter: box view Counter = singles.0; }",
            "func caller(pos single: (box Single)?) -> (box view Counter)? { let counter: box view Counter = single?; return counter; }",
            "async func caller(pos single: Future<box Single>) { let counter: box view Counter = await single; }",
            "func caller() { let counter: box view Counter = loop { break make(); }; }",
            "func caller(pos first: bool, pos single: box Single) { let counter: box view Counter = if first { yield single; } else { yield make(); }; }",
            "func caller(pos first: bool, pos single: box Single) { take(if first { yield single; } else { yield make(); }); }",
            "func caller(pos first: bool, pos single: box Single, pos other: box Other) { take(if first { yield single; } else { yield other; }); }",
            "func caller(pos first: bool, pos other: box Other) { take_present(if first { yield make(); } else { yield other; }); }",
            "func caller() { let counter: Result<box view Counter, PanicReport> = catch make(); }",
            "func caller() { let counters: [box view Counter; 2] = [each number in [1, 2] { yield make(); }]; }",
            "func other() -> box Other { return box(Other { value = 1 }); } func caller() { let counters: [box view Counter; 2] = [each number in [1, 2] { yield if number == 1 { yield make(); } else { yield other(); }; }]; }",
            "func caller(pos first: bool, pos last: bool, pos other: box Other) { take(if first { yield make(); } else { yield if last { yield make(); } else { yield other; }; }); }",
            "func caller() { let make_view = lambda() -> box view Counter { return make(); }; take(make_view()); }",
            "func caller<T>(pos value: box T) -> box view Counter with(T: Counter, self_contained<T>(), disposable<T>()) { return value; }",
        ],
        &[],
    );
}

#[test]
fn a_trusted_expression_becomes_a_view_outside_its_trust_boundary() {
    let source = COUNTERS.replace("module app;", "trusted module app;")
        + r#"
            trusted predicate ready(value: &box Single);
            trusted func passed(pos single: box Single) -> box Single requires(trusted ready(value = &single))
            {
                return single;
            }
            trusted func caller(pos single: box Single) requires(trusted ready(value = &single))
            {
                take(trusted passed(single));
            }
            trusted func branches(pos first: bool, pos single: box Single, pos other: box Other)
                requires(trusted ready(value = &single))
            {
                take(trusted if first { yield passed(single); } else { yield other; });
            }
        "#;

    let compilation = compilation(&source);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn a_box_that_became_a_view_can_not_be_used_again() {
    assert_error_kinds(
        &[
            "func caller(pos single: box Single) -> u32 { let counter: box view Counter = single; return single.total(); }",
            "func caller(pos single: box Single) -> u32 { take(single); return single.total(); }",
            "func caller(pos single: box Single) { let counters: [box view Counter; 2] = [single, single]; }",
            "func caller(pos single: box Single, pos moves: bool) -> u32 { if moves { take(single); } return single.total(); }",
        ],
        &[DiagnosticKind::CheckingUseOfMovedStorage],
    );
}

#[test]
fn only_an_owned_box_with_the_same_storage_policy_becomes_a_view() {
    assert_error_kinds(
        &[
            "func caller(pos single: box[Policy<Single>] Single) { let counter: box view Counter = single; }",
            "func caller(pos single: &box Single) { let counter: box view Counter = single; }",
            "func caller(pos single: box Single) { look(&single); }",
            "func caller(pos single: Single) { let counter: box view Counter = single; }",
            "func caller(pos single: box[Heap] [u8]) { let counter: box view Counter = single; }",
            "trait Named { func name(); } func caller(pos other: box view Named) { let counter: box view Counter = other; }",
            "func caller(pos first: bool, pos single: box Single) { take(if first { yield single; } else { yield 1; }); }",
            "func caller(pos first: bool, pos single: box Single) { take(if first { yield single; } else { yield true; }); }",
            "func caller(pos singles: [box Single; 1]) { let counters: [box view Counter; 1] = singles; }",
        ],
        &[DiagnosticKind::CheckingIncompatibleExpressionType],
    );
}

#[test]
fn a_box_behind_a_borrow_does_not_become_a_view() {
    assert_eq!(
        error_kinds("func caller(pos single: &mut box Single) { let counter: box view Counter = single.*; }"),
        [DiagnosticKind::CheckingMissingStorageOwnership]
    );
}

#[test]
fn a_view_of_an_existing_box_keeps_the_borrows_of_its_value() {
    let kinds = error_kinds(
        "func caller() -> u32
        {
            let mut value: u32 = 1;
            let held = box(Held { value = &value });
            let counter: box view Counter = held;

            value = 2;

            return counter.total();
        }",
    );

    assert_eq!(kinds.len(), 1, "{kinds:?}");
}
