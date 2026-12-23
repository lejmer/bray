use crate::support::fixtures::assert_storage_flow_error_free;
use crate::test_support::{compilation, source_function_body_key};
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn returned_nullable_sequence_borrows_preserve_the_input_storage() {
    for extent in ["", "; 1"] {
        for borrow in ["", "mut "] {
            let source = format!(
                r#"
                module app;

                func element<T>(pos items: &{borrow}[(T?){extent}], index: usize) -> &{borrow}T
                {{
                    return match items[index]
                    {{
                        case ?{borrow}value {{ yield &{borrow}value; }}
                        case none {{ panic("empty slot"); }}
                    }};
                }}

                func caller<T>(pos items: &{borrow}[(T?){extent}]) -> &{borrow}T
                {{
                    return element<T>(items, index = 0);
                }}
                "#
            );

            let compilation = compilation(&source);
            let key = source_function_body_key(&compilation, "caller");

            let flow = compilation
                .lowered_unit(key)
                .expect("returned nullable element retains its caller-owned sequence");

            assert!(flow.diagnostics().is_empty(), "{source}\n{flow:#?}");
        }
    }
}

#[test]
fn returned_nullable_sequence_borrows_reject_local_storage() {
    let compilation = compilation(
        r#"
        module app;

        func element<T>(pos items: &[(T?); 1], index: usize) -> &T
        {
            return match items[index]
            {
                case ?value { yield &value; }
                case none { panic("empty slot"); }
            };
        }

        func bad(pos item: i32?) -> &i32
        {
            let items: [(i32?); 1] = [item];

            return element<i32>(&items, index = 0);
        }
        "#,
    );

    let key = source_function_body_key(&compilation, "bad");

    let types = compilation
        .expression_types(key.clone())
        .expect("local nullable sequence escape has valid expression types");

    assert!(types.diagnostics().is_empty(), "{types:#?}");

    let flow = compilation
        .lowered_unit(key)
        .expect("local nullable sequence escape publishes its diagnostic");

    assert_goal_state_diagnostic_kind(flow.diagnostics(), DiagnosticKind::CheckingEscapingStorageDependency);
}

#[test]
fn returned_values_reject_local_storage_dependencies() {
    for source in [
        r#"
            module app;
            struct Holder<T> { mut value: T; }
            func set<T>(pos target: &mut Holder<T>, pos value: T) { target.value = value; }
            func bad(pos caller: &bool, pos condition: bool) -> Holder<&bool> {
                let local = true;
                let mut result: Holder<&bool> = { value = caller };
                if condition { set<&bool>(&mut result, &local); }
                return result;
            }
        "#,
        r#"
            module app;
            struct Holder<T> { mut value: T; }
            func set<T>(pos target: &mut Holder<T>, pos value: T) { target.value = value; }
            func replace(pos first: &bool, pos second: &bool) -> Holder<&bool> {
                let mut result: Holder<&bool> = { value = first };
                set<&bool>(&mut result, second);
                return result;
            }
            func bad(pos caller: &bool) -> Holder<&bool> {
                let local = true;
                return replace(caller, &local);
            }
        "#,
        r#"
                module app;

                struct Holder
                {
                    mut value: &bool;
                }

                func replace(pos first: &bool, pos second: &bool) -> Holder
                {
                    let mut result = Holder { value = first };
                    result.value = second;

                    return result;
                }

                func bad(pos caller: &bool) -> Holder
                {
                    let local: bool = true;

                    return replace(caller, &local);
                }
            "#,
        r#"
                module app;

                func bad() -> &bool
                {
                    let value: bool = true;

                    return &value;
                }
            "#,
        r#"
                module app;

                func bad() -> &mut bool
                {
                    let mut value: bool = true;

                    return &mut value;
                }
            "#,
        r#"
                module app;

                func bad() -> &bool
                {
                    let value: bool = true;
                    let alias = &value;

                    return alias;
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: &bool;
                }

                func bad() -> Holder
                {
                    let value: bool = true;

                    return Holder
                    {
                        value = &value
                    };
                }
            "#,
        r#"
                module app;

                func unchanged<T>(pos value: &T) -> &T
                {
                    return value;
                }

                func bad() -> &bool
                {
                    let value: bool = true;

                    return unchanged(&value);
                }
            "#,
        r#"
                module app;

                func unchanged<T>(pos value: &mut T) -> &mut T
                {
                    return value;
                }

                func bad() -> &mut bool
                {
                    let mut value: bool = true;

                    return unchanged(&mut value);
                }
            "#,
        r#"
                module app;

                func unchanged<T>(pos value: T) -> T
                {
                    return value;
                }

                struct Holder
                {
                    value: &bool;
                }

                func bad() -> Holder
                {
                    let value: bool = true;

                    return unchanged(
                        Holder
                        {
                            value = &value
                        }
                    );
                }
            "#,
        r#"
                module app;

                func unchanged<T>(pos value: &T) -> &T
                {
                    return
                    {
                        yield value;
                    };
                }

                func bad() -> &bool
                {
                    let value: bool = true;

                    return unchanged(&value);
                }
            "#,
        r#"
                module app;

                func project<T>(pos value: &box T) -> &T
                {
                    return match value
                    {
                        case box(inner)
                        {
                            yield &inner;
                        }
                    };
                }

                func bad() -> &bool
                {
                    let value = box(true);

                    return project(&value);
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: bool;
                }

                func unchanged(pos value: &Holder) -> &Holder
                {
                    return value;
                }

                func bad() -> &bool
                {
                    let value = Holder
                    {
                        value = true
                    };

                    let alias = unchanged(&value);

                    return &alias.value;
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: bool;
                }

                func project(pos value: &Holder) -> &bool
                {
                    return &value.value;
                }

                func bad() -> &bool
                {
                    let value = Holder
                    {
                        value = true
                    };

                    let alias = &value;

                    return project(alias);
                }
            "#,
        r#"
                module app;

                func bad() -> (&bool)?
                {
                    let value: bool = true;
                    let mut result: (&bool)? = none;

                    result = &value;
                    return result;
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: bool;

                    func borrow() -> &bool
                    {
                        return &self.value;
                    }
                }

                func bad() -> &bool
                {
                    let value = Holder
                    {
                        value = true
                    };

                    return value.borrow();
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: &bool;

                    consume func take() -> &bool
                    {
                        return self.value;
                    }
                }

                func bad() -> &bool
                {
                    let value: bool = true;

                    let holder = Holder
                    {
                        value = &value
                    };

                    return holder.take();
                }
            "#,
        r#"
                module app;

                func choose(pos value: &bool, other: &bool = value) -> &bool
                {
                    return other;
                }

                func bad() -> &bool
                {
                    let value: bool = true;

                    return choose(&value);
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: bool;
                }

                func unchanged(pos value: &Holder) -> &Holder
                {
                    return value;
                }

                func project(pos value: &Holder) -> &bool
                {
                    return &unchanged(value).value;
                }

                func bad() -> &bool
                {
                    let value = Holder
                    {
                        value = true
                    };

                    return project(&value);
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: &bool;
                }

                func wrap(pos transient: &bool, pos anchor: &bool) -> Holder
                {
                    return Holder
                    {
                        value = anchor
                    };
                }

                func choose(pos transient: &bool, pos anchor: &bool, value: Holder = wrap(transient, anchor)) -> Holder
                {
                    return value;
                }

                func bad() -> Holder
                {
                    let value: bool = true;

                    return choose(&value, &value);
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: bool;
                }

                func project(pos value: &Holder) -> &bool
                {
                    return &value.value;
                }

                struct Owner
                {
                    source: &Holder;

                    consume func take() -> &bool
                    {
                        return project(self.source);
                    }
                }

                func bad() -> &bool
                {
                    let value = Holder
                    {
                        value = true
                    };

                    let owner = Owner
                    {
                        source = &value
                    };

                    return owner.take();
                }
            "#,
        r#"
                module app;

                func first(pos values: &[bool; 2]) -> &bool
                {
                    return &values[0];
                }

                func bad() -> &bool
                {
                    let values = [true, false];

                    return first(&values);
                }
            "#,
        r#"
                module app;

                func bad(pos value: bool) -> &bool
                {
                    return &value;
                }
            "#,
        r#"
                module app;

                func call(pos function: func(pos value: &bool) -> &bool, pos value: &bool) -> &bool
                {
                    return function(value);
                }

                func bad(pos function: func(pos value: &bool) -> &bool) -> &bool
                {
                    let local: bool = true;

                    return call(function, &local);
                }
            "#,
        r#"
                module app;

                struct Pair
                {
                    first: &bool;
                    second: &bool;
                }

                func first(pos value: Pair) -> &bool
                {
                    return value.first;
                }

                func wrap(pos first_value: &bool, pos second_value: &bool) -> &bool
                {
                    return first(
                        Pair
                        {
                            first = first_value,
                            second = second_value
                        }
                    );
                }

                func bad(pos anchor: &bool) -> &bool
                {
                    let local: bool = true;

                    return wrap(&local, anchor);
                }
            "#,
    ] {
        let compilation = compilation(source);
        let key = source_function_body_key(&compilation, "bad");

        let flow = compilation.lowered_unit(key).expect("storage flow must publish");

        assert!(
            flow.diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingEscapingStorageDependency),
            "{source}: {:?}",
            flow.diagnostics()
        );

        assert_goal_state_diagnostic_kind(flow.diagnostics(), DiagnosticKind::CheckingEscapingStorageDependency);
    }
}

#[test]
fn returned_values_preserve_caller_storage_and_owned_results() {
    for source in [
        r#"
                module app;

                struct Value<T>
                {
                    values: [T; 2];
                }

                union Failure
                {
                    Unavailable;
                }

                func good(pos produce: func(pos input: &bool) -> Result<Value<bool>, Failure>,
                    pos input: &bool) -> Result<Value<bool>, Failure>
                {
                    return produce(input);
                }
            "#,
        r#"
                module app;

                func good() -> &string
                {
                    return &"product lifetime";
                }
            "#,
        r#"
                module app;

                func unchanged(pos value: &string) -> &string
                {
                    return value;
                }

                func good() -> &string
                {
                    return unchanged(&"product lifetime");
                }
            "#,
        r#"
                module app;

                func good(pos value: &bool) -> &bool
                {
                    return value;
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: bool;
                }

                func unchanged(pos value: &Holder) -> &Holder
                {
                    return value;
                }

                func good(pos value: &Holder) -> &bool
                {
                    let alias = unchanged(value);

                    return &alias.value;
                }
            "#,
        r#"
                module app;

                func project<T>(pos value: &box T) -> &T
                {
                    return match value
                    {
                        case box(inner)
                        {
                            yield &inner;
                        }
                    };
                }

                func good(pos value: &box bool) -> &bool
                {
                    return project(value);
                }
            "#,
        r#"
                module app;

                func good(pos value: &bool) -> (&bool)?
                {
                    let mut result: (&bool)? = none;

                    result = value;
                    return result;
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: &bool;

                    consume func take() -> &bool
                    {
                        return self.value;
                    }
                }

                func good(pos value: &bool) -> &bool
                {
                    let holder = Holder
                    {
                        value = value
                    };

                    return holder.take();
                }
            "#,
        r#"
                module app;

                func unchanged<T>(pos value: &T, pos stop: bool) -> &T
                {
                    if stop
                    {
                        return value;
                    }

                    return unchanged<T>(value, true);
                }

                func good(pos value: &bool) -> &bool
                {
                    return unchanged(value, false);
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: bool;
                }

                func good(pos value: &Holder) -> &bool
                {
                    let alias = value;

                    return &alias.value;
                }
            "#,
        r#"
                module app;

                func good() -> bool
                {
                    let value: bool = true;
                    let alias = &value;

                    return true;
                }
            "#,
        r#"
                module app;

                func good() -> bool
                {
                    let value: bool = true;

                    return read(&value);
                }

                func read(pos value: &bool) -> bool
                {
                    return true;
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: bool;
                }

                func good() -> Holder
                {
                    let value = Holder
                    {
                        value = true
                    };

                    return value;
                }
            "#,
        r#"
                module app;

                func unchanged<T>(pos value: &T) -> &T
                {
                    return value;
                }

                func good(pos value: &bool) -> &bool
                {
                    return unchanged(value);
                }
            "#,
        r#"
                module app;

                func unchanged<T>(pos value: T) -> T
                {
                    return value;
                }

                struct Holder
                {
                    value: bool;
                }

                func good() -> Holder
                {
                    let value = Holder
                    {
                        value = true
                    };

                    return unchanged(value);
                }
            "#,
        r#"
                module app;

                func use_value(pos value: &mut bool)
                {
                }

                func good() -> bool
                {
                    let mut count: i32 = 0;

                    while count < 2
                    {
                        let mut value: bool = true;

                        use_value(&mut value);
                        count += 1;
                    }

                    return true;
                }
            "#,
        r#"
                module app;

                func choose(pos value: &bool, other: &bool = value) -> &bool
                {
                    return other;
                }

                func good(pos value: &bool) -> &bool
                {
                    return choose(value);
                }
            "#,
        r#"
                module app;

                struct Holder
                {
                    value: bool;
                }

                func project(pos value: &Holder) -> &bool
                {
                    return &value.value;
                }

                struct Owner
                {
                    source: &Holder;

                    consume func take() -> &bool
                    {
                        return project(self.source);
                    }
                }

                func good(pos value: &Holder) -> &bool
                {
                    let owner = Owner
                    {
                        source = value
                    };

                    return owner.take();
                }
            "#,
        r#"
                module app;

                func first(pos values: &[bool; 2]) -> &bool
                {
                    return &values[0];
                }

                func good(pos values: &[bool; 2]) -> &bool
                {
                    return first(values);
                }
            "#,
    ] {
        let compilation = compilation(source);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{source}: {:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "good");

        let flow = compilation.lowered_unit(key).expect("storage flow must publish");

        assert!(!flow.diagnostics().has_errors(), "{source}: {:?}", flow.diagnostics());
    }
}

#[test]
fn copied_stored_borrow_outlives_its_consumed_carrier() {
    let application = compilation(
        r#"
        module app;
        struct Holder {
            reference: &bool;
            func get() -> &bool borrows(self.reference) { return self.reference; }
            consume func finish() {}
        }
        func test(pos holder: Holder) -> &bool {
            let reference = holder.get();
            holder.finish();
            return reference;
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn unknown_returned_borrow_keeps_every_possible_input_protected() {
    for mutated in ["first", "second"] {
        let source = format!(
            r#"
            module app;
            struct Cell {{ mut value: bool; }}
            func select_value(pos first: &Cell, pos second: &Cell, pos condition: bool) -> &Cell {{
                if condition {{ return first; }}
                return second;
            }}
            func caller(pos condition: bool) -> bool {{
                let mut first: Cell = {{ value = true }};
                let mut second: Cell = {{ value = false }};
                let selected = select_value(&first, &second, condition);
                {mutated}.value = false;
                return selected.value;
            }}
        "#
        );

        let application = compilation(&source);

        assert_goal_state_diagnostic_kind(application.check_diagnostics(), DiagnosticKind::CheckingConflictingBorrow);
    }
}

#[test]
fn copied_scalar_releases_unknown_returned_borrow_dependencies() {
    let application = compilation(
        r#"
        module app;
        struct Cell { mut value: bool; }
        func select_value(pos first: &Cell, pos second: &Cell, pos condition: bool) -> &Cell {
            if condition { return first; }
            return second;
        }
        func caller(pos condition: bool) -> bool {
            let mut first: Cell = { value = true };
            let mut second: Cell = { value = false };
            let selected = select_value(&first, &second, condition);
            let copied = selected.value;
            first.value = false;
            second.value = true;
            return copied;
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn reading_an_independent_carrier_field_does_not_retain_other_field_loans() {
    let application = compilation(
        r#"
        module app;
        struct Cell { mut value: bool; }
        struct Holder { reference: &Cell; flag: bool; }
        func hold(pos cell: &Cell) -> Holder {
            return { reference = cell, flag = true };
        }
        func caller() -> bool {
            let mut cell: Cell = { value = false };
            let holder = hold(&cell);
            cell.value = true;
            return holder.flag;
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn reading_through_a_stored_reference_retains_its_loan() {
    let application = compilation(
        r#"
        module app;
        struct Cell { mut value: bool; }
        struct Holder { reference: &Cell; flag: bool; }
        func hold(pos cell: &Cell) -> Holder {
            return { reference = cell, flag = true };
        }
        func caller() -> bool {
            let mut cell: Cell = { value = false };
            let holder = hold(&cell);
            cell.value = true;
            return holder.reference.value;
        }
    "#,
    );

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), DiagnosticKind::CheckingConflictingBorrow);
}

#[test]
fn compound_assignments_install_through_their_destination_loan() {
    // A consumed reborrow precedes the final write through the same owner loan.
    // The install keeps that loan until it writes, then releases it like any use.
    for (tail, valid) in [
        ("storage.active -= 1; host.storage = none;", true),
        ("storage.active = 0; host.storage = none;", true),
        ("host.storage = none; storage.active -= 1;", false),
    ] {
        let source = r#"
            module app;
            struct Record { mut depth: usize; }
            struct Table { mut active: usize; mut entry: Record; }
            struct Host { mut storage: Table?; }
            func find(pos storage: &mut Table) -> (&mut Record)? {
                let mut result: (&mut Record)? = none;
                result = &mut storage.entry;
                return result;
            }
            func caller(pos host: &mut Host) -> bool {
                let storage: &mut Table = if let ?mut storage = host.storage {
                    yield &mut storage;
                } else {
                    return false;
                };
                storage.active += 1;
                {
                    let selected = find(storage);
                    match consume selected {
                        case ?entry { entry.depth = 0; }
                        case none {}
                    }
                }
                Tail
                return true;
            }
        "#
        .replace("Tail", tail);

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{tail}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingConflictingBorrow);
        }
    }
}

#[test]
fn returned_borrows_may_pass_through_constructed_fields_and_nullable_conversion() {
    for (result_type, body) in [
        ("&bool", "return value;"),
        ("(&bool)?", "return value;"),
        ("(&bool, bool)", "return (value, true);"),
        ("Holder", "return { reference = value, flag = true };"),
        (
            "Holder?",
            "let holder: Holder = { reference = value, flag = true }; return holder;",
        ),
    ] {
        let source = format!(
            r#"
            module app;
            struct Holder {{ reference: &bool; flag: bool; }}
            func returned(pos value: &bool) -> {result_type} {{
                {body}
            }}
        "#
        );

        assert_storage_flow_error_free(&compilation(&source), "returned");
    }
}

#[test]
fn returning_a_stored_borrow_after_replacing_it_is_accepted() {
    for body in [
        "return holder.reference;",
        "holder.reference = replacement; return holder.reference;",
        "let original = holder.reference; holder.reference = replacement; return original;",
    ] {
        let source = format!(
            r#"
            module app;
            struct Holder {{ mut reference: &bool; }}
            func returned(pos mut holder: Holder, pos replacement: &bool) -> &bool {{
                {body}
            }}
        "#
        );

        assert_storage_flow_error_free(&compilation(&source), "returned");
    }
}

#[test]
fn returning_none_or_a_borrow_as_a_nullable_is_accepted() {
    let application = compilation(
        r#"
        module app;
        func returned(pos value: &bool, pos present: bool) -> (&bool)? {
            if present { return value; }
            return none;
        }
    "#,
    );

    assert_storage_flow_error_free(&application, "returned");
}

#[test]
fn nullable_yield_context_does_not_adapt_an_incompatible_borrow() {
    let application = compilation(
        r#"
        module app;
        func caller(pos value: &i32) -> (&bool)? {
            let result: (&bool)? = { yield value; };
            return result;
        }
    "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingIncompatibleExpressionType,
    );
}

#[test]
fn anonymous_results_retain_only_the_inputs_used_by_their_bodies() {
    // The lambda lends both borrows, so only a change of the borrowed storage is checked here.
    {
        let (mutation, valid) = ("kept = 3;", false);

        let source = r#"
            module app;

            struct Reference
            {
                value: &u32;
            }

            func observe(pos value: &u32) {}

            func caller()
            {
                let select = lambda(pos ignored: &mut u32, pos kept: &u32) -> Reference
                {
                    return { value = kept };
                };
                let mut ignored: u32 = 1;
                let mut kept: u32 = 2;
                let alias = select;
                let result = alias(&mut ignored, &kept);
                MUTATION
                observe(result.value);
            }
        "#
        .replace("MUTATION", mutation);

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingConflictingBorrow),
            &source,
        );
    }
}

#[test]
fn anonymous_returned_borrows_reject_local_storage() {
    let application = compilation(
        r#"
        module app;

        func caller() -> &u32
        {
            let identity = lambda(pos value: &u32) -> &u32
            {
                return value;
            };
            let local: u32 = 1;
            return identity(&local);
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
}

#[test]
fn mutable_callable_values_do_not_reuse_the_initial_anonymous_body() {
    let application = compilation(
        r#"
        module app;

        func caller(pos first: &u32) -> &u32
        {
            let mut select = lambda(pos first: &u32, pos second: &u32) -> &u32
            {
                return first;
            };
            select = lambda(pos first: &u32, pos second: &u32) -> &u32
            {
                return second;
            };
            let second: u32 = 2;
            return select(first, &second);
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
}

#[test]
fn construction_may_wrap_a_borrow_in_nested_nullables() {
    for (input, field) in [("&bool", "(&bool)?"), ("(&bool)?", "((&bool)?)?")] {
        let source = format!(
            r#"
            module app;
            struct Holder {{ reference: {field}; }}
            func returned(pos value: {input}) -> Holder {{ return {{ reference = value }}; }}
        "#
        );

        assert_storage_flow_error_free(&compilation(&source), "returned");
    }
}

#[test]
fn rejected_local_storage_escapes_stay_with_the_returning_body() {
    let compilation = compilation(
        r#"
        module app;

        struct Holder
        {
            value: &mut i32;
        }

        func bad() -> Holder
        {
            let mut value: i32 = 1;

            return { value = &mut value };
        }

        func caller()
        {
            let held: Holder = bad();

            _ = held;
        }
        "#,
    );

    let bad = crate::test_support::source_function_lowering(&compilation, "bad");

    assert_goal_state_diagnostic_kind(bad.diagnostics(), DiagnosticKind::CheckingEscapingStorageDependency);

    let caller = crate::test_support::source_function_lowering(&compilation, "caller");

    assert!(caller.diagnostics().is_empty(), "{:#?}", caller.diagnostics());
}
