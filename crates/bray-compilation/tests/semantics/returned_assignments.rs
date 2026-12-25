use crate::test_support::{compilation, source_function_lowering};
use bray_diagnostics::{DiagnosticKind, SeverityKind};

#[test]
fn copied_callbacks_outlive_the_borrow_used_to_select_their_field() {
    let compilation = compilation(
        r#"
            module app;

            callable Callback = @abi(c) func();

            struct Holder
            {
                callback: Callback;
            }

            func select(pos holder: &Holder) -> Callback
            {
                return holder.callback;
            }

            @abi(c)
            func done() {}

            func escaped() -> Callback
            {
                let holder: Holder = { callback = done };

                return select(&holder);
            }
        "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn returned_assignments_through_calls_reject_local_storage() {
    let compilation = compilation(
        r#"
                module app;

                struct Holder
                {
                    mut value: &bool;
                }

                func read(pos holder: Holder) -> &bool
                {
                    return holder.value;
                }

                func bad(pos caller: &bool) -> &bool
                {
                    let local: bool = true;
                    let mut holder = Holder { value = caller };
                    holder.value = &local;

                    return read(holder);
                }
            "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        source_function_lowering(&compilation, "bad").diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn returned_assignments_follow_parameter_array_and_alias_storage() {
    for body in [
        r#"
                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    let owner =
                    {
                        yield &mut result;
                    };
                    owner.value = second;

                    return result;
                }
            "#,
        r#"
                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    let mut other = Holder { value = second };
                    let owner = if false
                    {
                        yield &mut other;
                    }
                    else
                    {
                        yield &mut result;
                    };
                    owner.value = second;

                    return result;
                }
            "#,
        r#"
                func first(pos values: (&mut Holder,)) -> &mut Holder
                {
                    return values.0;
                }

                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    let owner = first((&mut result,));
                    owner.value = second;

                    return result;
                }
            "#,
        r#"
                impl Holder
                {
                    mut func same() -> &mut Holder
                    {
                        return &mut self;
                    }
                }

                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    let owner = result.same();
                    owner.value = second;

                    return result;
                }
            "#,
        r#"
                func unchanged<T>(pos value: &mut T) -> &mut T
                {
                    return value;
                }

                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    let owner = unchanged(&mut result);
                    owner.value = second;

                    return result;
                }
            "#,
        r#"
                func unchanged(pos value: &mut Holder) -> &mut Holder
                {
                    return value;
                }

                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    unchanged(&mut result).value = second;

                    return result;
                }
            "#,
        r#"
                func choose(pos first: &mut Holder, pos second: &mut Holder, pos condition: bool) -> &mut Holder
                {
                    if condition
                    {
                        return first;
                    }

                    return second;
                }

                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    let mut other = Holder { value = second };
                    let owner = choose(&mut other, &mut result, false);
                    owner.value = second;

                    return result;
                }
            "#,
        r#"
                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    result.value = second;

                    return result;
                }
            "#,
        r#"
                func replace(pos result: Holder, pos second: &bool) -> Holder
                {
                    let mut values = [result];

                    values[0] = Holder
                    {
                        value = second
                    };

                    return values[0];
                }
            "#,
        r#"
                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    let owner = &mut result;
                    let alias = owner;

                    alias.value = second;

                    return result;
                }
            "#,
        r#"
                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    result.value = second;

                    return Holder { value = read(result) };
                }

                func read(pos holder: Holder) -> &bool
                {
                    return holder.value;
                }
            "#,
        r#"
                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    let mut owner = &mut result;
                    let mut alias = owner;
                    alias.value = second;

                    return result;
                }
            "#,
        r#"
                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    let (owner,) = (&mut result,);
                    owner.value = second;

                    return result;
                }
            "#,
        r#"
                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    let owner = &mut result;
                    owner.* = Holder { value = second };

                    return result;
                }
            "#,
        r#"
                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    let [owner] = [&mut result];
                    owner.value = second;

                    return result;
                }
            "#,
        r#"
                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {
                    if let (owner,) = (&mut result,)
                    {
                        owner.value = second;
                    }

                    return result;
                }
            "#,
    ] {
        let source = format!(
            r#"
                    module app;

                    struct Holder
                    {{
                        mut value: &bool;
                    }}

                    {body}

                    func bad(pos caller: &bool) -> Holder
                    {{
                        let local: bool = true;

                        return replace(Holder {{ value = caller }}, &local);
                    }}
                "#
        );

        let caller_owned = compilation(&source.replace("&local", "caller"));

        assert!(
            !caller_owned.check_diagnostics().has_errors(),
            "{source}\n{:?}",
            caller_owned.check_diagnostics()
        );

        let compilation = compilation(&source);

        let flow = source_function_lowering(&compilation, "bad");

        assert!(
            flow.diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingEscapingStorageDependency),
            "{source}\n{:?}",
            flow.diagnostics()
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            flow.diagnostics(),
            DiagnosticKind::CheckingEscapingStorageDependency,
        );
    }
}

#[test]
fn returned_iteration_values_reject_local_storage() {
    let source = r#"
            module app;

            struct Items
            {
                value: &bool;
            }

            struct Cursor
            {
                value: &bool;
                mut available: bool;
            }

            impl &Items(Iterable)
            {
                type Element = &bool;
                type Cursor = Cursor;

                consume func iterate() -> Cursor
                {
                    return Cursor
                    {
                        value = self.value,
                        available = true
                    };
                }
            }

            impl Cursor(Iterator)
            {
                type Element = &bool;

                mut func next() -> (&bool)?
                {
                    if !self.available
                    {
                        return none;
                    }

                    self.available = false;
                    return self.value;
                }
            }

            func first(pos values: &Items) -> (&bool)?
            {
                for value in values
                {
                    return value;
                }

                return none;
            }

            func bad() -> (&bool)?
            {
                let local: bool = true;

                let items = Items
                {
                    value = &local
                };

                return first(&items);
            }
        "#;

    let compilation = compilation(source);

    bray_testing::assert_goal_state_diagnostic_kind(
        source_function_lowering(&compilation, "bad").diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn returned_propagation_respects_yield_regions_and_independent_errors() {
    for (body, result, input, argument, valid) in [
        (
            r#"
                    func forward(pos input: Result<bool, &bool>) -> Result<bool, &bool>
                    {
                        let result: Result<bool, &bool> =
                        {
                            let value = try input;

                            yield Ok(value);
                        };

                        return result;
                    }
                "#,
            "Result<bool, &bool>",
            "Result<bool, &bool>",
            "Error(&local)",
            false,
        ),
        (
            r#"
                    func forward(pos input: Result<&bool, bool>) -> Result<bool, bool>
                    {
                        let value = try input;

                        let output: Result<bool, bool> = Ok(true);

                        return output;
                    }
                "#,
            "Result<bool, bool>",
            "Result<&bool, bool>",
            "Ok(&local)",
            true,
        ),
    ] {
        let source = format!(
            r#"
                    module app;

                    {body}

                    func caller() -> {result}
                    {{
                        let local: bool = true;

                        let input: {input} = {argument};

                        return forward(input);
                    }}
                "#
        );

        let compilation = compilation(&source);

        if valid {
            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{:?}",
                compilation.check_diagnostics()
            );
        } else {
            let flow = source_function_lowering(&compilation, "caller");

            bray_testing::assert_goal_state_diagnostic_kind(
                flow.diagnostics(),
                DiagnosticKind::CheckingEscapingStorageDependency,
            );
        }
    }
}

#[test]
fn returned_propagated_errors_reject_local_storage() {
    let source = r#"
            module app;

            func forward(pos input: Result<bool, &bool>) -> Result<bool, &bool>
            {
                let value = try input;

                return Ok(value);
            }

            func bad() -> Result<bool, &bool>
            {
                let local: bool = true;

                return forward(Error(&local));
            }
        "#;

    let compilation = compilation(source);

    bray_testing::assert_goal_state_diagnostic_kind(
        source_function_lowering(&compilation, "bad").diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn a_reference_from_outside_the_body_cannot_take_in_a_borrow_of_a_local() {
    let errors = |body: &str| {
        let compilation = compilation(&format!(
            r#"
                trusted module app;

                struct Holder {{ mut value: &bool; }}
                struct Lent {{ mut holder: &mut Holder; }}
                struct Both {{ mut holder: &mut Holder; mut value: &bool; }}

                @link(name = "native")
                @symbol(name = "shared")
                extern trusted func shared() -> &mut Holder borrows(external);
                @link(name = "native")
                @symbol(name = "table")
                extern trusted func table() -> &mut [Holder] borrows(external);
                @link(name = "native")
                @symbol(name = "lent")
                extern trusted func lent() -> Lent borrows(external);
                @link(name = "native")
                @symbol(name = "get")
                extern trusted func get<T>() -> T borrows(external);
                @link(name = "native")
                @symbol(name = "address")
                extern trusted func address() -> DataPointer<Holder> borrows();
                @link(name = "native")
                @symbol(name = "at")
                extern trusted func at(pos address: DataPointer<Holder>) -> &mut Holder borrows(address.*);

                func set(pos holder: &mut Holder, pos given: Holder) {{ holder.value = given.value; }}
                func set_lent(pos lent: Lent, pos given: Holder) {{ lent.holder.value = given.value; }}
                func join(pos both: Both) {{ both.holder.value = both.value; }}

                func body(pos flag: bool, pos given: Holder, pos other: Holder)
                {{
                    let local: bool = true;
                    let mut own: Holder = other;

                    {body}
                }}
            "#
        ));

        let diagnostics = compilation.check_diagnostics();

        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
            .map(|diagnostic| diagnostic.kind())
            .collect::<Vec<_>>()
    };

    for body in [
        "shared().value = &local;",
        "set(shared(), { value = &local });",
        // The declaration doesn't show that its result is a reference.
        "get<&mut Holder>().value = &local;",
        // A borrow of a borrow still leads outside.
        "let first = &mut shared().*; let second = &mut first.*; second.value = &local;",
        "let holders = table(); for holder in mut holders.* { holder.value = &local; }",
        // The reference leads outside on one path only.
        "let holder = if flag { yield &mut own; } else { yield shared(); }; holder.value = &local;",
        // The reference is in another value.
        "set_lent({ holder = shared() }, { value = &local });",
        "set_lent(lent(), { value = &local });",
        "join({ holder = shared(), value = &local });",
        // The raw pointer leads to nothing in the body.
        "at(address()).value = &local;",
    ] {
        assert_eq!(errors(body), [DiagnosticKind::CheckingEscapingStorageDependency], "{body}");
    }

    // A borrow that came in with an input can end before the storage outside does.
    for body in ["set(shared(), given);", "shared().value = given.value;"] {
        assert_eq!(errors(body), [DiagnosticKind::CheckingInputBorrowStoredOutside], "{body}");
    }

    for body in [
        "set_lent({ holder = &mut own }, { value = &local });",
        "let first = &mut own; let second = &mut first.*; second.value = &local;",
    ] {
        assert_eq!(errors(body), [], "{body}");
    }
}
