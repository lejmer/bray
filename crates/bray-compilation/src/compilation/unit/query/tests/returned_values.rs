use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn returned_static_borrows_are_accepted_through_calls() {
    // A borrow of a thread-local static can't leave the body that makes it.
    for (directive, valid) in [("", true), ("@thread_local", false)] {
        let source = format!(
            r#"
            module app;
            struct Holder {{
                value: u32;
                func borrow() -> &Self {{ return &self; }}
            }}
            {directive} static STATE: Holder = {{ value = 7 }};
            func projected() -> &u32 {{ return &STATE.borrow().value; }}
            func forwarded() -> &u32 {{ return projected(); }}
            "#,
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(DiagnosticKind::CheckingEscapingStorageDependency),
            &source,
        );
    }
}

#[test]
fn returned_borrows_through_replacements_and_branches_are_accepted() {
    for body in [
        "return first;",
        "if condition { return first; } return first;",
        "if condition { return first; } return second;",
        "return forward(first);",
        "let result: Holder = { value = first }; return result;",
        "let mut result: Holder = { value = first }; result.value = second; return result;",
        "let mut result: Holder = { value = first }; replace(&mut result, second); return result;",
        "let mut result: Holder = { value = first }; let alias = &mut result; replace(alias, second); return result;",
        "let mut result: Holder = { value = first }; if condition { replace(&mut result, second); } return result;",
        "let mut result: Holder = { value = first }; result.value = result.value; return result;",
    ] {
        let result_type = if body.contains("Holder") {
            "Holder"
        } else {
            "&bool"
        };

        let source = format!(
            r#"
            module app;
            struct Holder {{ mut value: &bool; }}
            func forward(pos value: &bool) -> &bool {{ return value; }}
            func replace(pos target: &mut Holder, pos value: &bool) {{ target.value = value; }}
            func test(pos first: &bool, pos second: &bool, pos condition: bool) -> {result_type} {{ {body} }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");
    }
}

#[test]
fn observing_stored_borrows_after_replacement_is_accepted() {
    for (lifecycle, body) in [
        ("", "observe(value.reference);"),
        ("destruct() { self.reference = self.other; }", "observe(value.reference);"),
        ("", "value.reference = other; observe(value.reference);"),
        ("", "replace(&mut value, other); observe(value.reference);"),
        ("", "let alias = &mut value; replace(alias, other); observe(value.reference);"),
    ] {
        let source = format!(
            r#"
            module app;
            struct Holder {{ mut reference: &bool; other: &bool; {lifecycle} }}
            func observe(pos value: &bool) {{}}
            func replace(pos value: &mut Holder, pos other: &bool) {{ value.reference = other; }}
            func test(pos mut value: Holder, pos other: &bool) {{ {body} }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");
    }
}

#[test]
fn nullable_borrow_results_are_accepted() {
    for (result_type, body) in [
        ("(&bool)?", "if condition { return none; } return first;"),
        ("(&bool)?", "if condition { return first; } return second;"),
        ("(&bool)?", "let value: (&bool)? = first; return value;"),
        ("(&bool)?", "return optional(first, condition);"),
        ("Holder", "return { value = first };"),
        (
            "Holder?",
            "if condition { return none; } let value: Holder = { value = first }; return value;",
        ),
        ("&bool", "if condition { return first; } return test(first, second, condition);"),
    ] {
        let source = format!(
            r#"
            module app;
            struct Holder {{ value: (&bool)?; }}
            func optional(pos value: &bool, pos flag: bool) -> (&bool)? {{ if flag {{ return none; }} return value; }}
            func test(pos first: &bool, pos second: &bool, pos condition: bool) -> {result_type} {{ {body} }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");
    }
}

#[test]
fn writes_through_a_returned_field_borrow_are_accepted() {
    for body in [
        "return &mut pair.second;",
        "if condition { return &mut pair.first; } return &mut pair.second;",
    ] {
        let source = format!(
            r#"
            module app;
            struct Cell {{ mut value: bool; }}
            struct Pair {{ mut first: Cell; mut second: Cell; }}
            func select_value(pos pair: &mut Pair, pos condition: bool) -> &mut Cell {{ {body} }}
            func caller(pos pair: &mut Pair, pos condition: bool) {{
                let selected = select_value(pair, condition);
                selected.value = false;
            }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");
    }
}

#[test]
fn protected_payload_values_accept_input_borrows_and_reject_local_escape() {
    let application = compilation(
        &[
            r#"
        trusted module app;

        using core.memory;
        trusted func identity(pos value: &bool) -> &bool uses(unchecked_init) {
            let storage = trusted kept<&bool>(value);
            return trusted core.memory.assume_initialized<&bool>(storage);
        }
        trusted func bad() -> &bool uses(unchecked_init) {
            let value = true;
            let storage = trusted kept<&bool>(&value);
            return trusted core.memory.assume_initialized<&bool>(storage);
        }
    "#,
            crate::test_support::CLEANUP_TAKEOVER_SOURCE,
        ]
        .concat(),
    );

    let checked = crate::test_support::source_function_lowering(&application, "identity");

    assert!(checked.diagnostics().is_empty(), "{checked:#?}");

    let rejected = crate::test_support::source_function_lowering(&application, "bad");

    assert_goal_state_diagnostic_kind(rejected.diagnostics(), DiagnosticKind::CheckingEscapingStorageDependency);
}

#[test]
fn returning_a_field_after_a_replacing_call_is_accepted() {
    for body in ["self.value = next;", "if change { self.value = next; }"] {
        let application = compilation(&format!(
            r#"
            module app;
            struct Slot {{
                mut value: &bool;
                func get() -> &bool executes(pure, total) {{
                    return self.value;
                }}
                mut func replace(pos next: &bool, pos change: bool) executes(total) {{
                    {body}
                }}
            }}
            func caller(pos slot: &mut Slot, pos next: &bool, pos change: bool) -> &bool {{
                slot.replace(next, change);
                return slot.get();
            }}
        "#
        ));

        let diagnostics = crate::test_support::source_function_diagnostics(&application, "caller");

        assert!(diagnostics.is_empty(), "{body}: {diagnostics:#?}");
    }
}

#[test]
fn scoped_returned_references_are_accepted() {
    let application = compilation(
        r#"
        module app;
        struct Resource { value: bool; }
        impl Resource {
            enter() -> &bool { return &self.value; }
            exit(pos lease: &bool) {}
        }
        func caller(pos resource: &Resource) -> &bool {
            return with lease = resource { yield lease; };
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn scoped_nullable_reference_yields_are_accepted() {
    let application = compilation(
        r#"
        module app;
        struct Resource { value: bool; }
        impl Resource {
            enter() -> &bool { return &self.value; }
            exit(pos lease: &bool) {}
        }
        func caller(pos resource: &Resource, pos present: bool) -> (&bool)? {
            if !present { return none; }
            let result: (&bool)? = with lease = resource { yield lease; };
            return result;
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn scoped_entries_returning_nested_references_are_accepted() {
    for (parameter, body) in [
        ("resource: &Resource", "return with lease = resource { yield lease; };"),
        (
            "incoming: Resource",
            "let moved = incoming; return with lease = moved { yield lease; };",
        ),
    ] {
        let source = r#"
        module app;
        struct Resource { value: &bool; }
        impl Resource {
            enter() -> &bool borrows(self.value) { return self.value; }
            exit(pos lease: &bool) {}
        }
        func caller(pos PARAMETER) -> &bool { BODY }
    "#
        .replace("PARAMETER", parameter)
        .replace("BODY", body);

        let application = compilation(&source);

        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
    }
}

#[test]
fn anonymous_and_declared_recursive_reference_results_are_accepted() {
    let application = compilation(
        r#"
        module app;

        func select(pos value: &u32, pos stop: bool) -> &u32
        {
            let recur = lambda(pos value: &u32, pos stop: bool) -> &u32
            {
                if stop { return value; }
                return select(value, true);
            };
            return recur(value, stop);
        }

        func caller(pos value: &u32) -> &u32
        {
            return select(value, false);
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn conditional_null_pointer_returns_are_accepted() {
    let application = compilation(
        r#"
        module app;
        using core.memory;

        func selected(pos value: &u32, pos present: bool) -> DataPointer<u32>
        {
            if present { return core.memory.address_of<u32>(value); }
            return core.memory.null<u32>();
        }
        "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn independent_pointer_return_alternatives_are_accepted() {
    let application = compilation(
        r#"
        module app;
        using core.memory;
        @link(name = "native")
        @symbol(name = "opaque")
        extern func opaque() -> DataPointer<u32>;

        func selected(pos value: &u32, pos present: bool) -> DataPointer<u32>
        {
            if present { return core.memory.address_of<u32>(value); }
            return opaque();
        }
        "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn abandoned_propagated_errors_retain_only_the_error_dependencies() {
    let declarations = r#"
        module app;

        union Failure { Bad; }

        struct Borrowed
        {
            units: &[u8];
        }

        func borrow(pos units: &[u8]) -> Result<Borrowed, Failure>
        {
            if units.length() == 0 { return Error(Failure.Bad); }

            return Ok({ units = units });
        }

        func reject(pos units: &[u8], rejected: bool) -> Result<u8, Borrowed>
        {
            if rejected { return Error({ units = units }); }

            return Ok(1);
        }
    "#;

    // A later cleanup can abandon the propagated error. Only the error payload
    // leaves the callable, so the borrowed success payload stays local.
    for body in [
        r#"
            let valid: [u8; 2] = [65, 0];
            let borrowed: Borrowed = try borrow(&valid[..]);
            let text: string = "x";
        "#,
        r#"
            let valid: [u8; 2] = [65, 0];

            {
                let text: string = "x";
                let borrowed: Borrowed = try borrow(&valid[..]);
            }
        "#,
    ] {
        let source = format!(
            r#"
            {declarations}

            func caller() -> Result<unit, Failure>
            {{
                {body}

                return Ok(unit);
            }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");
    }

    let source = format!(
        r#"
        {declarations}

        func caller(rejected: bool) -> Result<unit, Borrowed>
        {{
            let valid: [u8; 2] = [65, 0];
            let first: u8 = try reject(&valid[..], rejected = rejected);
            let text: string = "x";

            return Ok(unit);
        }}
        "#
    );

    let escaping = compilation(&source);

    let flow = crate::test_support::source_function_lowering(&escaping, "caller");

    let diagnostics = flow.diagnostics().iter().collect::<Vec<_>>();

    let [diagnostic] = diagnostics.as_slice() else {
        panic!("one propagated error escape: {:#?}", flow.diagnostics());
    };

    assert_eq!(diagnostic.kind(), DiagnosticKind::CheckingEscapingStorageDependency);

    let span = escaping.text_span(diagnostic.primary_span().expect("an escape names its exit"));
    let range = span.range().start().bytes() as usize..span.range().end().bytes() as usize;

    assert_eq!(&source[range], "try reject(&valid[..], rejected = rejected)", "{diagnostic:#?}");
}

#[test]
fn optional_pointer_results_through_fallible_wrappers_and_moves_are_accepted() {
    let application = compilation(
        r#"
        module app;

        using core.memory;

        struct Holder { pointer: DataPointer<u8>; }
        @link(name = "native")
        @symbol(name = "external")
        extern func external() -> DataPointer<u8>;
        func independent() -> Holder
        {
            return { pointer = external() };
        }
        func optional(pos present: bool) -> Holder?
        {
            if !present
            {
                let absent: Holder? = none;
                return absent;
            }
            let mut result: Holder? = none;
            result = independent();
            return result;
        }
        func wrapped(pos present: bool, pos failed: bool) -> Result<Holder?, unit>
        {
            if failed { return Error(unit); }
            if !present
            {
                let absent: Holder? = none;
                return Ok(absent);
            }
            let entry: Holder = independent();
            let mut result: Holder? = none;
            result = entry;
            return Ok(result);
        }
        func input(pos value: &u8, pos present: bool, pos failed: bool) -> Result<Holder?, unit>
        {
            if failed { return Error(unit); }
            let mut result: Holder? = none;
            if present { result = Holder { pointer = core.memory.address_of<u8>(value) }; }
            return Ok(result);
        }
        func moved(pos present: bool, pos failed: bool) -> Result<Holder?, unit>
        {
            let result = wrapped(present, failed);
            return result;
        }
        "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

/// A built-in conversion passes its operand through, so the converted value keeps its borrow.
#[test]
fn built_in_conversions_in_generic_callees_keep_operand_borrows() {
    let application = compilation(
        r#"
            module app;

            struct Cell
            {
                mut value: u32;
            }

            func convert<Source, Target>(pos value: Source) -> Target
                with(Source: ConvertTo<Target>)
            {
                return value as Target;
            }

            func read(pos cell: &Cell) -> u32
            {
                return cell.value;
            }

            func caller() -> u32
            {
                let mut cell: Cell = { value = 1 };
                let held = convert<(&Cell, u8), (&Cell, u16)>((&cell, 2));

                cell.value = 2;

                return read(held.0);
            }
        "#,
    );

    let diagnostics = application.check_diagnostics();
    let kinds = diagnostics.iter().map(|diagnostic| diagnostic.kind()).collect::<Vec<_>>();

    assert_eq!(kinds, [DiagnosticKind::CheckingConflictingBorrow], "{diagnostics:#?}");
}

#[test]
fn branches_for_a_nullable_unknown_type_report_only_the_unknown_name() {
    let compilation = compilation(
        r#"
        module app;
        func choose(pos present: bool)
        {
            let choice: Missing? = if present { yield 3; } else { yield none; };
        }
    "#,
    );

    let kinds = compilation
        .check_diagnostics()
        .errors()
        .map(bray_diagnostics::Diagnostic::kind)
        .collect::<Vec<_>>();

    assert_eq!(kinds, [DiagnosticKind::BindingUnresolvedName]);
}
