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
                        case ?value {{ yield &{borrow}value; }}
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
                .storage_flow(key)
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
        .storage_flow(key)
        .expect("local nullable sequence escape publishes its diagnostic");

    assert_goal_state_diagnostic_kind(
        flow.diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn returned_values_reject_local_storage_dependencies() {
    for source in [
        r#"
            module app;
            struct Holder { mut value: &bool; }
            func set(pos target: &mut Holder, pos value: &bool) { target.value = value; }
            func bad(pos caller: &bool, pos condition: bool) -> Holder {
                let local = true;
                let mut result: Holder = { value = caller };
                if condition { set(&mut result, &local); }
                return result;
            }
        "#,
        r#"
            module app;
            struct Holder { mut value: &bool; }
            func set(pos target: &mut Holder, pos value: &bool) { target.value = value; }
            func replace(pos first: &bool, pos second: &bool) -> Holder {
                let mut result: Holder = { value = first };
                set(&mut result, second);
                return result;
            }
            func bad(pos caller: &bool) -> Holder {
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

                func same<T>(pos value: &T) -> &T
                {
                    return value;
                }

                func bad() -> &bool
                {
                    let value: bool = true;

                    return same(&value);
                }
            "#,
        r#"
                module app;

                func same<T>(pos value: &mut T) -> &mut T
                {
                    return value;
                }

                func bad() -> &mut bool
                {
                    let mut value: bool = true;

                    return same(&mut value);
                }
            "#,
        r#"
                module app;

                func same<T>(pos value: T) -> T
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

                    return same(
                        Holder
                        {
                            value = &value
                        }
                    );
                }
            "#,
        r#"
                module app;

                func same<T>(pos value: &T) -> &T
                {
                    return
                    {
                        yield value;
                    };
                }

                func bad() -> &bool
                {
                    let value: bool = true;

                    return same(&value);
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

                func same(pos value: &Holder) -> &Holder
                {
                    return value;
                }

                func bad() -> &bool
                {
                    let value = Holder
                    {
                        value = true
                    };

                    let alias = same(&value);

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

                func same(pos value: &Holder) -> &Holder
                {
                    return value;
                }

                func project(pos value: &Holder) -> &bool
                {
                    return &same(value).value;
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

        let flow = compilation
            .storage_flow(key)
            .expect("storage flow must publish");

        assert!(
            flow.diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.kind()
                    == DiagnosticKind::CheckingEscapingStorageDependency),
            "{source}: {:?}",
            flow.diagnostics()
        );

        assert_goal_state_diagnostic_kind(
            flow.diagnostics(),
            DiagnosticKind::CheckingEscapingStorageDependency,
        );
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

                func same(pos value: &string) -> &string
                {
                    return value;
                }

                func good() -> &string
                {
                    return same(&"product lifetime");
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

                func same(pos value: &Holder) -> &Holder
                {
                    return value;
                }

                func good(pos value: &Holder) -> &bool
                {
                    let alias = same(value);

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

                func same<T>(pos value: &T, pos stop: bool) -> &T
                {
                    if stop
                    {
                        return value;
                    }

                    return same<T>(value, true);
                }

                func good(pos value: &bool) -> &bool
                {
                    return same(value, false);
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

                func same<T>(pos value: &T) -> &T
                {
                    return value;
                }

                func good(pos value: &bool) -> &bool
                {
                    return same(value);
                }
            "#,
        r#"
                module app;

                func same<T>(pos value: T) -> T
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

                    return same(value);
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

                func good(pos anchor: &bool) -> Holder
                {
                    let transient: bool = true;

                    return choose(&transient, anchor);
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

                func good(pos anchor: &bool) -> &bool
                {
                    let local: bool = true;

                    return first(
                        Pair
                        {
                            first = anchor,
                            second = &local
                        }
                    );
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
                    let pair = Pair
                    {
                        first = first_value,
                        second = second_value
                    };

                    return first(pair);
                }

                func good(pos anchor: &bool) -> &bool
                {
                    let local: bool = true;

                    return wrap(anchor, &local);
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

        let flow = compilation
            .storage_flow(key)
            .expect("storage flow must publish");

        assert!(
            !flow.diagnostics().has_errors(),
            "{source}: {:?}",
            flow.diagnostics()
        );
    }
}

#[test]
fn copied_stored_borrow_outlives_its_consumed_carrier() {
    let application = compilation(
        r#"
        module app;
        struct Holder {
            reference: &bool;
            func get() -> &bool { return self.reference; }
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

        assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            DiagnosticKind::CheckingConflictingBorrow,
        );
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

    assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingConflictingBorrow,
    );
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
                let storage: &mut Table = if let ?storage = host.storage {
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
fn normal_exit_references_follow_constructed_fields_and_nullable_conversion() {
    for (result_type, body, depth) in [
        ("&bool", "return value;", 0),
        ("(&bool)?", "return value;", 1),
        ("(&bool, bool)", "return (value, true);", 1),
        ("Holder", "return { reference = value, flag = true };", 1),
        (
            "Holder?",
            "let holder: Holder = { reference = value, flag = true }; return holder;",
            2,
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

        let application = compilation(&source);

        let flow = application
            .storage_flow(source_function_body_key(&application, "returned"))
            .expect("fixture callable must complete storage-flow analysis");

        assert!(!flow.diagnostics().has_errors(), "{source}\n{flow:#?}");

        let references = flow.value().dependencies().borrows();

        assert_eq!(references.len(), 1, "{source}\n{references:?}");

        assert_eq!(
            references[0].entry().expect("input origin"),
            &bray_symbols::DependencySubject::root(bray_symbols::DependencySubjectRoot::Parameter(
                bray_symbols::SymbolOrdinal::new(0)
            ))
        );

        assert_eq!(references[0].exit().projections().len(), depth, "{source}");
    }
}

#[test]
fn normal_exit_references_keep_original_stored_inputs() {
    for (body, expected_parameter) in [
        ("return holder.reference;", 0),
        (
            "holder.reference = replacement; return holder.reference;",
            1,
        ),
        (
            "let original = holder.reference; holder.reference = replacement; return original;",
            0,
        ),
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

        let application = compilation(&source);

        let flow = application
            .storage_flow(source_function_body_key(&application, "returned"))
            .expect("fixture callable must complete storage-flow analysis");

        assert!(
            !flow.diagnostics().has_errors(),
            "{source}\n{:?}",
            flow.diagnostics()
        );

        let borrows = flow
            .value()
            .dependencies()
            .borrows();

        let references = borrows
            .iter()
            .filter(|relation| {
                relation.exit().subject_root() == bray_symbols::DependencySubjectRoot::Result
            })
            .collect::<Vec<_>>();

        assert_eq!(references.len(), 1, "{source}\n{references:?}");

        assert_eq!(
            references[0].entry().expect("input origin").subject_root(),
            bray_symbols::DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(
                expected_parameter
            )),
            "{source}"
        );
    }
}

#[test]
fn absent_return_payload_does_not_invent_a_conflicting_reference() {
    let application = compilation(
        r#"
        module app;
        func returned(pos value: &bool, pos present: bool) -> (&bool)? {
            if present { return value; }
            return none;
        }
    "#,
    );

    let flow = application
        .storage_flow(source_function_body_key(&application, "returned"))
        .expect("fixture callable must complete storage-flow analysis");

    assert!(!flow.diagnostics().has_errors(), "{:?}", flow.diagnostics());

    assert_eq!(
        flow.value().dependencies().borrows().as_ref(),
        &[bray_symbols::DependencyBorrowRelation::new(
            Some(bray_symbols::DependencySubject::root(
                bray_symbols::DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(0))
            )),
            bray_symbols::DependencySubject::new(
                bray_symbols::DependencySubjectRoot::Result,
                [bray_symbols::DependencyProjection::NullableValue]
            ),
            bray_symbols::DependencyReferenceKind::Borrow,
        )]
    );
}

#[test]
fn mutation_observations_preserve_siblings_and_exclusive_input_referents() {
    let application = compilation(
        r#"
        module app;
        struct Cell { mut value: bool; }
        struct Pair { mut first: Cell; mut second: Cell; }
        func caller(pos left: &mut Pair, pos right: &mut Pair) -> bool {
            left.first.value = false;
            return left.second.value && right.second.value;
        }
    "#,
    );

    let key = source_function_body_key(&application, "caller");

    let storage = application
        .storage_plan(key.clone())
        .expect("fixture callable must have a storage plan");

    let flow = application
        .storage_flow(key)
        .expect("fixture callable must have checked storage flow");

    let storage = storage.value();

    let (_, mutation) = flow.value().operation_invalidations().find(|(_, invalidation)| {
        matches!(invalidation, bray_bound_tree::StorageInvalidation::Observed { accesses, .. } if !accesses.is_empty())
    }).expect("assignment publishes resolved observations");

    let bray_bound_tree::StorageInvalidation::Observed { accesses, .. } = mutation else {
        unreachable!()
    };

    let mut checked_left = false;
    let mut checked_right = false;
    let mut checked_mutated = false;

    for (access, _) in storage.access_entries() {
        let Some(path) = storage.logical_path(access) else {
            continue;
        };

        if path.projections.len() != 2 {
            continue;
        }

        let Some(bray_bound_tree::StorageIdentity::Parameter(parameter)) =
            storage.identity(path.root)
        else {
            continue;
        };

        let graph = application
            .symbol_graph()
            .expect("fixture compilation must build its symbol graph");

        let parameter = graph
            .callable_parameter(parameter)
            .expect("fixture `callable_parameter` call must succeed");

        let bray_bound_tree::StorageProjection::ProductField(field) = path.projections[0] else {
            continue;
        };

        let field_name = graph
            .member_name(field.into())
            .expect("fixture `member_name` call must succeed");

        if field_name.as_str() == "first" && parameter.ordinal() == 0 {
            assert!(
                accesses.contains_key(&access),
                "the changed component is invalidated: {path:?}"
            );

            checked_mutated = true;
            continue;
        }

        if field_name.as_str() != "second" {
            continue;
        }

        if parameter.ordinal() == 0 {
            assert!(
                !accesses.contains_key(&access),
                "same referent sibling is disjoint: {path:?}"
            );

            checked_left = true;
        } else {
            assert!(
                !accesses.contains_key(&access),
                "distinct exclusive input referents are disjoint: {path:?}"
            );

            checked_right = true;
        }
    }

    assert!(checked_left && checked_right && checked_mutated);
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
    for (mutation, valid) in [("ignored = 3;", true), ("kept = 3;", false)] {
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

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert_eq!(
            !diagnostics.has_errors(),
            valid,
            "{source}\n{diagnostics:#?}"
        );

        if !valid {
            assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingConflictingBorrow,
            );
        }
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

    assert_goal_state_diagnostic_kind(
        diagnostics,
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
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

    assert_goal_state_diagnostic_kind(
        diagnostics,
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn construction_inputs_preserve_exact_nullable_reference_origins() {
    for (input, field, depth) in [("&bool", "(&bool)?", 2), ("(&bool)?", "((&bool)?)?", 3)] {
        let source = format!(
            r#"
            module app;
            struct Holder {{ reference: {field}; }}
            func returned(pos value: {input}) -> Holder {{ return {{ reference = value }}; }}
        "#
        );

        let application = compilation(&source);

        let flow = application
            .storage_flow(source_function_body_key(&application, "returned"))
            .expect("fixture callable must complete storage-flow analysis");

        assert!(!flow.diagnostics().has_errors(), "{source}\n{flow:#?}");

        let borrows = flow
            .value()
            .dependencies()
            .borrows();

        let references = borrows
            .iter()
            .filter(|relation| {
                relation.exit().subject_root() == bray_symbols::DependencySubjectRoot::Result
            })
            .collect::<Vec<_>>();

        assert_eq!(references.len(), 1, "{source}\n{references:?}");

        assert_eq!(
            references[0].entry().expect("input origin").subject_root(),
            bray_symbols::DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(0))
        );

        assert_eq!(
            references[0].exit().projections().len(),
            depth,
            "{source}\n{references:?}"
        );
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

    let bad = compilation
        .storage_flow(source_function_body_key(&compilation, "bad"))
        .expect("the escaping body publishes its storage flow");

    assert_goal_state_diagnostic_kind(
        bad.diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );

    let caller = compilation
        .storage_flow(source_function_body_key(&compilation, "caller"))
        .expect("the caller publishes its storage flow");

    assert!(caller.diagnostics().is_empty(), "{:#?}", caller.diagnostics());
}
