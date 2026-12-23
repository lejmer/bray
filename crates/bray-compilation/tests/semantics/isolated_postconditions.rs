use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const BYTES: &str = r#"
    trusted module app;

    trusted predicate witnessed();

    using core.memory;

    struct Bytes { mut address: DataPointer<u8>; mut count: usize; }
    struct Slot { mut item: &Bytes; }
"#;

fn assert_accepted(source: &str) {
    let application = checked(source);
    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
}

fn checked(source: &str) -> Compilation {
    compilation(&format!("{BYTES}{source}"))
}

#[test]
fn a_call_stores_no_pointer_through_a_borrow_of_numbers() {
    // The borrow comes from the whole value, but code that gets it can store only numbers.
    for (target, argument, valid) in [
        ("&mut [u64]", "numbers(&mut words)", true),
        ("&mut Words", "&mut words", false),
    ] {
        let source = format!(
            r#"
            struct Words {{ mut values: [u64; 4]; mut next: DataPointer<u8>; }}

            func numbers(pos words: &mut Words) -> &mut [u64] borrows(words) {{ return &mut words.values[0..4]; }}

            func fill(pos target: {target}, source: DataPointer<u8>) {{}}

            func make(pos source: DataPointer<u8>) -> Words borrows()
            {{
                let mut words: Words = {{ values = [0; 4], next = core.memory.null<u8>() }};

                fill({argument}, source = source);

                return words;
            }}
            "#
        );

        if valid {
            assert_accepted(&source);
        } else {
            assert_goal_state_diagnostic_kind(
                checked(&source).check_diagnostics(),
                DiagnosticKind::CheckingUndeclaredResultBorrow,
            );
        }
    }
}

#[test]
fn a_call_that_promises_isolation_keeps_no_pointer_to_its_source_in_what_it_writes() {
    for (postcondition, valid) in [
        ("ensures(isolated(storage = source.*, from = bytes))", true),
        ("", false),
    ] {
        let source = format!(
            r#"
            trusted func fill(pos bytes: &mut Bytes, source: DataPointer<u8>) writes(bytes.address[0..bytes.count])
                {postcondition} {{}}

            trusted func copy(pos source: DataPointer<u8>) -> Bytes borrows()
            {{
                let mut bytes: Bytes = {{ address = core.memory.null<u8>(), count = 0 }};

                fill(&mut bytes, source = source);

                return bytes;
            }}
            "#
        );

        if valid {
            assert_accepted(&source);
        } else {
            assert_goal_state_diagnostic_kind(
                checked(&source).check_diagnostics(),
                DiagnosticKind::CheckingUndeclaredResultBorrow,
            );
        }
    }
}

#[test]
fn a_body_cannot_store_what_its_isolation_postcondition_says_it_does_not() {
    assert_accepted(
        "func keep(pos slot: &mut Slot, pos item: &Bytes, pos other: &Bytes)
            ensures(isolated(storage = item.*, from = slot)) { slot.item = other; }",
    );

    assert_goal_state_diagnostic_kind(
        checked(
            "func keep(pos slot: &mut Slot, pos item: &Bytes) ensures(isolated(storage = item.*, from = slot))
            { slot.item = item; }",
        )
        .check_diagnostics(),
        DiagnosticKind::CheckingBrokenIsolation,
    );
}

#[test]
fn a_body_cannot_store_a_carried_borrow_where_its_isolation_postcondition_says_it_does_not() {
    let keep = |postcondition: &str| {
        format!("func keep(pos slot: &mut Slot, pos given: Slot) {postcondition} {{ slot.item = given.item; }}")
    };

    assert_accepted(&keep(""));

    for from in ["slot", "external"] {
        assert_goal_state_diagnostic_kind(
            checked(&keep(&format!("ensures(isolated(storage = given.item.*, from = {from}))"))).check_diagnostics(),
            DiagnosticKind::CheckingBrokenIsolation,
        );
    }
}

#[test]
fn an_isolation_postcondition_names_its_storage_and_what_it_is_isolated_from() {
    for postcondition in [
        "isolated(storage = item.*)",
        "isolated(storage = item.* + 1, from = slot)",
        "isolated(storage = item.*, from = slot, extra = slot)",
    ] {
        assert_goal_state_diagnostic_kind(
            checked(&format!(
                "func keep(pos slot: &mut Slot, pos item: &Bytes) ensures({postcondition}) {{}}"
            ))
            .check_diagnostics(),
            DiagnosticKind::CheckingAccessPathClauseUnsupported,
        );
    }
}
