use bray_diagnostics::{DiagnosticKind, SeverityKind};
use bray_ir::{MirOperationKind, MirProjectionKind};

use crate::test_support::{compilation, lowered_mir, source_function_body_key, source_function_lowering};

const DECLARATIONS: &str = r#"
    module app;

    struct Counter { mut value: i64; }

    func bump(pos counter: &mut Counter) { counter.value += 1; }
"#;

/// Returns the kinds of the errors in a body.
fn errors(body: &str) -> Vec<DiagnosticKind> {
    let source = format!("{DECLARATIONS}{body}");
    let compilation = compilation(&source);

    compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| diagnostic.kind())
        .collect()
}

/// Checks that a function is valid and lowers.
fn assert_lowers(body: &str, function: &str) {
    let source = format!("{DECLARATIONS}{body}");
    let compilation = compilation(&source);
    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    let lowered = source_function_lowering(&compilation, function);

    assert!(!lowered.diagnostics().has_errors(), "{:?}", lowered.diagnostics());
}

#[test]
fn a_target_path_names_what_a_borrow_borrows() {
    assert_lowers(
        r#"
        func reset(pos slot: &mut Counter)
        {
            slot.* = Counter { value = 0 };
            slot.*.value += 1;
        }
        "#,
        "reset",
    );

    assert_lowers(
        r#"
        func read(pos counter: &Counter) -> i64
        {
            return counter.*.value + counter.value;
        }
        "#,
        "read",
    );

    assert_lowers(
        r#"
        func reborrow(pos counter: &mut Counter) -> i64
        {
            bump(&mut counter.*);
            let shared: &Counter = &counter.*;

            return shared.value;
        }
        "#,
        "reborrow",
    );
}

#[test]
fn an_assignment_to_a_target_path_stores_through_the_borrow() {
    let source = format!("{DECLARATIONS}func reset(pos slot: &mut Counter) {{ slot.* = Counter {{ value = 0 }}; }}");
    let compilation = compilation(&source);
    let key = source_function_body_key(&compilation, "reset");
    let lowered = compilation.lowered_unit(key).expect("the function lowers");
    let mir = lowered_mir(&lowered);

    let destinations = mir
        .operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            MirOperationKind::Store { destination, .. } => Some(
                destination
                    .projections()
                    .iter()
                    .map(|projection| projection.kind().clone())
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert!(
        destinations.contains(&vec![MirProjectionKind::Dereference]),
        "the store goes through the borrow: {destinations:?}"
    );
}

#[test]
fn each_target_selection_follows_one_indirection() {
    assert_lowers(
        r#"
        func nested(pos pointer: &&Counter) -> i64
        {
            let inner: &Counter = pointer.*;

            return pointer.*.*.value + inner.value;
        }
        "#,
        "nested",
    );
}

#[test]
fn a_target_path_names_what_a_box_stores() {
    assert_lowers(
        r#"
        func boxed() -> i64
        {
            let mut owned: box Counter = box(Counter { value = 1 });
            owned.*.value = 2;
            owned.* = Counter { value = 3 };
            bump(&mut owned.*);

            return owned.*.value;
        }
        "#,
        "boxed",
    );
}

#[test]
fn a_target_selection_needs_an_indirection() {
    assert_eq!(
        errors("func wrong(pos value: i64) -> i64 { return value.*; }"),
        [DiagnosticKind::CheckingTargetSelectionNeedsIndirection]
    );

    assert_eq!(
        errors("func wrong(pos counter: Counter) -> i64 { return counter.*.value; }"),
        [DiagnosticKind::CheckingTargetSelectionNeedsIndirection]
    );
}

#[test]
fn a_star_directly_after_a_target_selection_is_an_error() {
    assert_eq!(
        errors("func power(pos value: &i64) -> i64 { return value.**2; }"),
        [DiagnosticKind::LexicalStarAfterTargetSelection]
    );

    assert_eq!(errors("func power(pos value: &i64) -> i64 { return value.* ** 2; }"), []);
}

#[test]
fn a_target_path_works_in_contracts_predicates_and_constant_bodies() {
    assert_lowers(
        r#"
        predicate positive(counter: &Counter) = counter.*.value > 0;

        func checked(pos counter: &mut Counter) -> i64
            requires(counter.*.value > 0, positive(&counter.*))
            ensures(counter.*.value > 0)
        {
            counter.*.value = counter.*.value;

            return counter.*.value;
        }

        func caller() -> i64
        {
            let mut counter: Counter = Counter { value = 1 };

            return checked(&mut counter);
        }
        "#,
        "caller",
    );

    assert_lowers(
        r#"
        const func read_through(pos counter: &Counter) -> i64 { return counter.*.value; }
        const func placed() -> i64 { let counter: Counter = Counter { value = 5 }; return read_through(&counter); }
        const PLACED: i64 = placed();

        func read() -> i64 { return PLACED; }
        "#,
        "read",
    );
}
