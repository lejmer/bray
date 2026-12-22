use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const BYTES: &str = r#"
    trusted module app;

    using core.memory;

    struct Bytes { mut address: DataPointer<u8>; mut count: usize; }
    struct Slot { mut item: &Bytes; }

    struct Number { mut value: usize; }
    struct Holder { mut item: &Number; }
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
        (
            "requires(isolated(storage = source.*, from = bytes)) ensures(isolated(storage = source.*, from = bytes))",
            true,
        ),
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

fn assert_unproven(source: &str) {
    assert_goal_state_diagnostic_kind(
        checked(source).check_diagnostics(),
        DiagnosticKind::CheckingIsolationPromiseNotProven,
    );
}

/// Returns a function whose postcondition isolates `item` from `holder`.
fn keep(requirement: &str, body: &str) -> String {
    format!(
        "func replace(pos holder: &mut Holder, pos item: &Number, pos other: &Number)
            requires(isolated(storage = item.*, from = other))
            ensures(isolated(storage = item.*, from = holder)) {{ holder.item = other; }}

        func keep(pos holder: &mut Holder, pos item: &Number, pos other: &Number, flag: bool)
            {requirement}
            ensures(isolated(storage = item.*, from = holder)) {{ {body} }}"
    )
}

const FROM_HOLDER: &str = "requires(isolated(storage = item.*, from = holder))";
const FROM_OTHER: &str = "requires(isolated(storage = item.*, from = other))";
const FROM_BOTH: &str = "requires(isolated(storage = item.*, from = holder), isolated(storage = item.*, from = other))";

#[test]
fn an_isolation_postcondition_needs_evidence_about_what_was_stored_before_the_call() {
    for requirement in ["", FROM_OTHER] {
        assert_goal_state_diagnostic_kind(
            checked(&keep(requirement, "")).check_diagnostics(),
            DiagnosticKind::CheckingIsolationPromiseNotProven,
        );
    }

    assert_accepted(&keep(FROM_HOLDER, ""));
}

#[test]
fn a_stored_borrow_needs_evidence_that_it_leads_elsewhere() {
    assert_unproven(&keep(FROM_HOLDER, "holder.item = other;"));
    assert_accepted(&keep(FROM_OTHER, "holder.item = other;"));
}

#[test]
fn a_stored_borrow_says_nothing_about_the_other_borrows_around_it() {
    let keep = |body: &str| {
        format!(
            "struct Pair {{ mut first: &Number; mut second: &Number; }}

            func keep(pos pair: &mut Pair, pos item: &Number, pos other: &Number)
                {FROM_OTHER}
                ensures(isolated(storage = item.*, from = pair)) {{ {body} }}"
        )
    };

    assert_unproven(&keep("pair.first = other;"));
    assert_accepted(&keep("pair.first = other; pair.second = other;"));
}

#[test]
fn an_isolation_postcondition_holds_on_each_path_to_a_completion() {
    assert_unproven(&keep(FROM_OTHER, "if flag { holder.item = other; }"));
    assert_unproven(&keep(FROM_HOLDER, "if flag { holder.item = other; return; }"));
    assert_accepted(&keep(FROM_BOTH, "if flag { holder.item = other; }"));
    assert_accepted(&keep(FROM_BOTH, "while flag { holder.item = other; }"));
}

#[test]
fn a_call_that_promises_isolation_proves_it_for_its_caller() {
    assert_accepted(&keep(FROM_OTHER, "replace(holder, item, other);"));
    assert_unproven(&keep(FROM_OTHER, "if flag { replace(holder, item, other); }"));
}

#[test]
fn an_isolation_postcondition_holds_for_storage_that_only_one_input_leads_to() {
    // Nothing else can point into what an exclusive borrow leads to.
    assert_accepted(
        "func keep(pos holder: &mut Holder, pos item: &mut Number, pos other: &Number)
            ensures(isolated(storage = item.*, from = holder)) { holder.item = other; }",
    );

    // A raw pointer in it can address any storage.
    assert_unproven(
        "struct Raw { mut address: DataPointer<Number>; }

        func keep(pos raw: &mut Raw, pos item: &mut Number) ensures(isolated(storage = item.*, from = raw)) {}",
    );
}

#[test]
fn an_isolation_postcondition_holds_from_a_value_without_borrows() {
    assert_accepted(
        "func count(pos number: &mut usize, pos item: &Number)
            ensures(isolated(storage = item.*, from = number)) { number.* = item.value; }",
    );
}
