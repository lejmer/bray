use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn a_scoped_exit_error_without_a_receiver_is_reported_at_once() {
    for (execution, invocation) in [("", "collect"), ("async ", "await collect")] {
        let source = r#"
        module app;
        struct Value
        {
            value: bool;
            func read() -> bool
            {
                return self.value;
            }
        }
        struct Failure
        {
            value: &Value;
            destruct()
            {
                assert(self.value.read());
            }
        }
        struct Resource
        {
            value: Value;
            enter() -> &Value
            {
                return &self.value;
            }
            exit(pos lease: &Value) -> Result<unit, Failure>
            {
                return Error(Failure { value = lease });
            }
        }
        Executionfunc collect(pos resource: &Resource, pos reporting: bool) -> Result<unit, Failure>
        {
            if !reporting
            {
                return Ok(unit);
            }

            _ = with lease = resource
            {
                return Ok(unit);
            };
            return Ok(unit);
        }
        async func caller(pos resource: &Resource)
        {
            _ = Invocation(resource, true);
        }

        async func quiet(pos resource: &Resource)
        {
            _ = Invocation(resource, false);
        }
        "#
        .replace("Execution", execution)
        .replace("Invocation", invocation);

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{execution}: {diagnostics:#?}");

        for (name, reports) in [("collect", true), ("caller", false)] {
            let key = crate::test_support::source_function_body_key(&compilation, name);

            let lowered = compilation.lowered_unit(key).expect("report-producing body lowers");

            assert!(!lowered.diagnostics().has_errors(), "{:#?}", lowered.diagnostics());

            let unit = crate::test_support::lowered_mir(&lowered);

            assert_eq!(
                unit.validate(),
                Ok(()),
                "{execution}{name} preserves MIR ownership and edge contracts"
            );

            assert_eq!(
                unit.operations().iter().any(|operation| matches!(
                    operation.kind(),
                    bray_ir::MirOperationKind::Async(bray_ir::MirAsyncOperation::ReportCleanupIncident { .. })
                )),
                reports,
                "{execution}{name} reports the error where the exit returns it"
            );
        }
    }
}

#[test]
fn inactive_generic_futures_holding_borrows_are_accepted() {
    let application = compilation(
        r#"
        module app;
        async func hold<T>(pos value: T) {}
        func discard<T>(pos value: T) { let pending = hold<T>(value); }
        func caller() {
            let value: bool = true;
            discard<&bool>(&value);
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn recursive_inactive_future_cleanup_is_accepted() {
    let application = compilation(
        r#"
        module app;
        struct Wrapper<T> { value: T; }
        async func hold<T>(pos value: T) {}
        extern func choose() -> bool;
        func discard<T>(pos value: T, pos stop: bool) {
            if stop {
                let pending = hold<T>(value);
                return;
            }
            let wrapped: Wrapper<T> = { value = value };
            discard<Wrapper<T>>(wrapped, stop);
        }
        func caller() { discard<i32>(1, true); }
        func collect<T>(pos value: T, pos stop: bool) -> Result<unit, PanicReport> {
            if stop {
                return catch {
                    let pending = hold<T>(value);
                    if choose() { panic("abandon pending computation"); }
                };
            }
            let wrapped: Wrapper<T> = { value = value };
            return collect<Wrapper<T>>(wrapped, choose());
        }
        func observe() { _ = collect<i32>(1, true); }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn inactive_generic_cleanup_reports_cannot_carry_local_borrows() {
    for (local, wrapped) in [false, true]
        .into_iter()
        .flat_map(|local| [false, true].map(|wrapped| (local, wrapped)))
    {
        let source = r#"
            module app;

            struct Incident
            {
                value: &bool;
            }

            struct Resource
            {
                value: &bool;

                finalize() -> Result<unit, Incident>
                {
                    return Error(Incident { value = self.value });
                }
            }

            async func hold<T>(pos value: T)
            {
            }

            func discard<T>(pos value: T)
            {
                let pending: FutureType = hold<T>(value);
                panic("abandon pending computation");
            }

            func caller(pos input: &bool)
            {
                Prologue
                discard<Resource>(Resource { value = Argument });
            }
        "#
        .replace(
            "FutureType",
            if wrapped {
                "Future<unit>?"
            } else {
                "Future<unit>"
            },
        )
        .replace(
            "Prologue",
            if local {
                "let local: bool = true;"
            } else {
                ""
            },
        )
        .replace(
            "Argument",
            if local {
                "&local"
            } else {
                "input"
            },
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if local {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
        } else {
            assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
        }
    }
}

#[test]
fn callable_reports_preserve_borrows_absent_from_the_explicit_result_type() {
    for known in [false, true] {
        for local in [false, true] {
            let source = r#"
            module app;
            struct Value<T> { values: [T; 2]; }
            union Failure { Unavailable; }
            struct Incident { value: &bool; }
            struct Resource
            {
                value: &bool;
                enter() -> &bool
                {
                    return self.value;
                }
                exit(pos lease: &bool) -> Result<unit, Incident>
                {
                    return Error(Incident { value = lease });
                }
            }
            func retain(pos input: &bool) -> Result<Value<bool>, Failure>
            {
                let resource = Resource { value = input };
                _ = with lease = resource
                {
                    return Ok({ values = [true, true] });
                };
                return Ok({ values = [true, true] });
            }
            func invoke(pos produce: func(pos input: &bool) -> Result<Value<bool>, Failure>,
                pos input: &bool) -> Result<Value<bool>, Failure>
            {
                let operation: func(pos input: &bool) -> Result<Value<bool>, Failure> = retain;
                Prologue
                return Callee(Argument);
            }
            func caller(pos input: &bool) -> Result<Value<bool>, Failure>
            {
                return invoke(retain, input);
            }
            "#
            .replace(
                "Prologue",
                if local {
                    "let local: bool = true;"
                } else {
                    ""
                },
            )
            .replace(
                "Callee",
                if known {
                    "operation"
                } else {
                    "produce"
                },
            )
            .replace(
                "Argument",
                if local {
                    "&local"
                } else {
                    "input"
                },
            );

            let application = compilation(&source);
            let diagnostics = application.check_diagnostics();

            assert_eq!(
                diagnostics.has_errors(),
                local,
                "known={known}, local={local}: {diagnostics:#?}"
            );

            if local {
                assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
            }
        }
    }
}

#[test]
fn conversion_reports_retain_borrows_across_composite_inputs() {
    for invocation in [
        "source as Target",
        "(source, second) as (Target, Target)",
        "[source, second] as [Target; 2]",
        "present as Target?",
    ] {
        for local in [false, true] {
            let input = if local {
                "let value = true; let input = &value;"
            } else {
                ""
            };

            let parameter = if local {
                ""
            } else {
                "pos input: &bool"
            };

            let source = r#"
            module app;
            struct Source
            {
                value: &bool;
            }
            struct Target
            {
                value: &bool;
            }
            struct Incident
            {
                value: &bool;
            }
            struct Resource
            {
                value: &bool;
                enter() -> &bool
                {
                    return self.value;
                }
                exit(pos lease: &bool) -> Result<unit, Incident>
                {
                    return Error(Incident { value = lease });
                }
            }
            impl SourceConversion = Source(ConvertTo<Target>)
            {
                consume func convert() -> Target
                {
                    let resource = Resource { value = self.value };
                    _ = with lease = resource
                    {
                        return Target { value = self.value };
                    };
                    return Target { value = self.value };
                }
            }
            func caller(Parameter)
            {
                Input
                let source = Source { value = input };
                let second = Source { value = input };
                let present: Source? = Source { value = input };
                _ = Invocation;
            }
            "#
            .replace("Parameter", parameter)
            .replace("Input", input)
            .replace("Invocation", invocation);

            let application = compilation(&source);
            let diagnostics = application.check_diagnostics();

            assert_eq!(diagnostics.has_errors(), local, "{invocation}, local={local}: {diagnostics:#?}");

            if local {
                assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
            }
        }
    }
}

#[test]
fn custom_index_reports_retain_the_selector_borrow() {
    let application = compilation(
        r#"
    module app;
    struct Indexed
    {
        value: i32;
    }
    struct Incident
    {
        value: &i32;
    }
    struct Resource
    {
        value: &i32;
        enter() -> &i32
        {
            return self.value;
        }
        exit(pos lease: &i32) -> Result<unit, Incident>
        {
            return Error(Incident { value = lease });
        }
    }
    impl ElementAccess = Indexed(ElementIndex<i32>)
    {
        type Output = i32;
        func index(pos selector: &i32) -> &i32
        {
            let resource = Resource { value = selector };
            _ = with lease = resource
            {
                return &self.value;
            };
            return &self.value;
        }
    }
    func caller(pos indexed: &Indexed, pos selector: i32) -> i32
    {
        return indexed[selector];
    }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
}

#[test]
fn conversions_with_panicking_child_conversions_are_accepted() {
    for (source, target) in [
        ("Doomed?", "Target?"),
        ("[Doomed; 0]", "[Target; 0]"),
        ("[Doomed; 1]", "[Target; 1]"),
        ("Doomed", "Target"),
    ] {
        let source = r#"
        module app;
        struct Doomed {}
        struct Target {}
        impl DoomedConversion = Doomed(ConvertTo<Target>)
        {
            consume func convert() -> Target
            {
                panic("");
            }
        }
        func caller(pos value: Input) -> Output
        {
            return value as Output;
        }
        "#
        .replace("Input", source)
        .replace("Output", target);

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
    }
}
