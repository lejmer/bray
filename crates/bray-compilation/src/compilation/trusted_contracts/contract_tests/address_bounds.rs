use crate::test_support::{FIELD_ORIGIN_ADDRESS_DECLARATIONS, MUTATED_ADDRESS_SOURCE_DECLARATIONS, compilation};
use bray_diagnostics::DiagnosticKind;

#[test]
fn copied_pointer_bounds_survive_contents_writes() {
    for borrowed in [true, false] {
        for reversed in [true, false] {
            let (parameter, reference) = if borrowed {
                ("&Owner", "owner")
            } else {
                ("Owner", "&owner")
            };

            // Only the caller of a borrowed owner still has it afterwards.
            let kept = if borrowed {
                "ensures(trusted owns(owner))"
            } else {
                ""
            };

            let record = "trusted core.memory.write<Record>(record, { value = owner.counter });";
            let active = "trusted core.memory.write<usize>(active, 0);";

            let writes = if reversed {
                format!("{active} {record}")
            } else {
                format!("{record} {active}")
            };

            let source = format!(
                r#"
                trusted module app;
                using core.memory;
                struct Record
                {{
                    value: usize;
                }}
                struct Owner
                {{
                    record: DataPointer<Record>;
                    active: DataPointer<usize>;
                    counter: usize;
                }}
                trusted predicate owns(owner: &Owner);
                trusted func record_pointer(pos owner: &Owner) -> DataPointer<Record>
                    requires(trusted owns(owner))
                    ensures(
                        trusted owns(owner),
                        trusted core.memory.valid_write<Record>(pointer = result, count = 1),
                        trusted core.memory.aligned_for<Record>(pointer = result)
                    )
                    executes(pure, total)
                {{
                    return owner.record;
                }}
                trusted func active_pointer(pos owner: &Owner) -> DataPointer<usize>
                    requires(trusted owns(owner))
                    ensures(
                        trusted owns(owner),
                        trusted core.memory.valid_write<usize>(pointer = result, count = 1),
                        trusted core.memory.aligned_for<usize>(pointer = result)
                    )
                    executes(pure, total)
                {{
                    return owner.active;
                }}
                trusted func caller(pos owner: {parameter})
                    requires(trusted owns({reference}))
                    {kept}
                    uses(raw_memory, unchecked_init)
                {{
                    let active = trusted active_pointer({reference});
                    let record = trusted record_pointer({reference});
                    {writes}
                }}
            "#
            );

            let application = compilation(&source);
            let diagnostics = application.check_diagnostics();

            assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
        }
    }
}

#[test]
fn returned_address_components_retain_their_distinct_storage_owners() {
    {
        let (observed, valid) = ("left", false);

        let application = compilation(&format!(
            r#"
            trusted module app;
            using core.memory;
            struct Addresses
            {{
                left: DataPointer<u32>;
                right: DataPointer<u32>;
            }}
            trusted func produce(pos left: &u32, pos right: &u32) -> Addresses
                ensures(
                    trusted core.memory.valid_read<u32>(pointer = result.left, count = 1),
                    trusted core.memory.valid_read<u32>(pointer = result.right, count = 1)
                )
            {{
                return
                {{
                    left = core.memory.address_of<u32>(left), right = core.memory.address_of<u32>(right)
                }};
            }}
            func observe(pos address: DataPointer<u32>)
                requires(trusted core.memory.valid_read<u32>(pointer = address, count = 1)) {{}}
            func caller()
            {{
                let retained: u32 = 1;
                let addresses =
                {{
                    let expired: u32 = 0;
                    yield produce(&expired, &retained);
                }};
                trusted observe(addresses.{observed});
            }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(DiagnosticKind::CheckingEscapingStorageDependency),
            observed,
        );
    }
}

#[test]
fn address_bounds_survive_owned_inputs_forwarders_and_runtime_defaults() {
    let receipt_declarations = super::fixtures::RECEIPT_DECLARATIONS;

    for (helper, expression, observed) in [
        (
            r#"
                trusted func adapt(pos receipt: Receipt) -> DataPointer<u32>
                    requires(trusted core.memory.valid_read<u32>(pointer = receipt.pointer, count = 1))
                    ensures(trusted core.memory.valid_read<u32>(pointer = result, count = 1))
                {
                    return core.memory.offset<u32>(receipt.pointer, elements = 0);
                }
            "#,
            "trusted adapt(produce(&payload))",
            "returned",
        ),
        (
            r#"
                trusted func adapt(pos pair: (Receipt, bool)) -> DataPointer<u32>
                    requires(trusted core.memory.valid_read<u32>(pointer = pair.0.pointer, count = 1))
                    ensures(trusted core.memory.valid_read<u32>(pointer = result, count = 1))
                {
                    return core.memory.offset<u32>(pair.0.pointer, elements = 0);
                }
            "#,
            "trusted adapt((produce(&payload), true))",
            "returned",
        ),
        (
            r#"
                func adapt(pos pointer: DataPointer<u32>) -> Receipt
                    requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
                    ensures(trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
                {
                    return trusted shifted(pointer);
                }
            "#,
            "trusted adapt(core.memory.address_of<u32>(&payload))",
            "returned.pointer",
        ),
        (
            r#"
                impl Receipt
                {
                    trusted consume func derived() -> DataPointer<u32>
                        requires(trusted core.memory.valid_read<u32>(pointer = self.pointer, count = 1))
                        ensures(trusted core.memory.valid_read<u32>(pointer = result, count = 1))
                    {
                        return core.memory.offset<u32>(self.pointer, elements = 0);
                    }
                }
            "#,
            "trusted produce(&payload).derived()",
            "returned",
        ),
    ] {
        for live in [true, false] {
            let body = if live {
                format!("let payload: u32 = 0; let returned = {expression}; trusted observe({observed});")
            } else {
                format!("let returned = {{ let payload: u32 = 0; yield {expression}; }}; trusted observe({observed});")
            };

            let application = compilation(&format!(
                r#"
                trusted module app;
                {receipt_declarations}
                trusted func produce(pos payload: &u32) -> Receipt
                    ensures(trusted held(owner = &result.marker), trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
                {{
                    return
                    {{
                        marker = Marker {{}}, pointer = core.memory.address_of<u32>(payload)
                    }};
                }}
                trusted func shifted(pos pointer: DataPointer<u32>) -> Receipt
                    requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
                    ensures(trusted held(owner = &result.marker), trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
                {{
                    return
                    {{
                        marker = Marker {{}}, pointer = core.memory.offset<u32>(pointer, elements = 0)
                    }};
                }}
                func observe(pos pointer: DataPointer<u32>)
                    requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
                {{
                }}
                {helper}
                func caller()
                {{
                    {body}
                }}
            "#
            ));

            let diagnostics = application.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!live).then_some(DiagnosticKind::CheckingEscapingStorageDependency),
                format_args!("{helper}\n{body}"),
            );
        }
    }
}

#[test]
fn awaited_address_guarantees_keep_their_original_storage_bounds() {
    let receipt_declarations = super::fixtures::RECEIPT_DECLARATIONS;

    for (body, valid) in [
        (
            "let payload: u32 = 0; let receipt = await trusted shifted(core.memory.address_of<u32>(&payload)); trusted observe(receipt.pointer);",
            true,
        ),
        (
            "let receipt = { let payload: u32 = 0; yield await trusted shifted(core.memory.address_of<u32>(&payload)); }; trusted observe(receipt.pointer);",
            false,
        ),
        (
            "let receipt = { let payload: u32 = 0; yield await trusted shifted(core.memory.address_of<u32>(&payload)); }; trusted observe_marker(&receipt);",
            false,
        ),
    ] {
        let application = compilation(&format!(
            r#"
            trusted module app;
            {receipt_declarations}
            trusted async func shifted(pos pointer: DataPointer<u32>) -> Receipt
                requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
                ensures(trusted held(owner = &result.marker), trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
            {{
                return
                {{
                    marker = Marker {{}}, pointer = core.memory.offset<u32>(pointer, elements = 0)
                }};
            }}
            func observe(pos pointer: DataPointer<u32>)
                requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
            {{
            }}
            func observe_marker(pos receipt: &Receipt)
                requires(trusted held(owner = &receipt.marker))
            {{
            }}
            async func caller()
                requires(same_thread_execution())
            {{
                {body}
            }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(DiagnosticKind::CheckingEscapingStorageDependency),
            body,
        );
    }
}

#[test]
fn indirect_owned_inputs_keep_address_bounds_through_callable_values() {
    for (body, valid) in [
        (
            "let payload: u32 = 0; let pointer = trusted derive(produce(&payload)); trusted observe(pointer);",
            true,
        ),
        (
            "let pointer = { let payload: u32 = 0; yield trusted derive(produce(&payload)); }; trusted observe(pointer);",
            false,
        ),
    ] {
        let application = compilation(&format!(
            r#"
            trusted module app;
            using core.memory;
            struct Receipt
            {{
                pointer: DataPointer<u32>;
            }}
            trusted func produce(pos payload: &u32) -> Receipt
                ensures(trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
            {{
                return
                {{
                    pointer = core.memory.address_of<u32>(payload)
                }};
            }}
            func observe(pos pointer: DataPointer<u32>)
                requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
            {{
            }}
            func caller()
            {{
                let derive = trusted lambda(pos receipt: Receipt) -> DataPointer<u32>
                    requires(trusted core.memory.valid_read<u32>(pointer = receipt.pointer, count = 1))
                    ensures(trusted core.memory.valid_read<u32>(pointer = result, count = 1))
                {{
                    return core.memory.offset<u32>(receipt.pointer, elements = 0);
                }};
                {body}
            }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(DiagnosticKind::CheckingEscapingStorageDependency),
            body,
        );
    }
}

#[test]
fn forwarding_keeps_sibling_address_lifetimes_distinct() {
    for forwarding in [
        "return values;",
        "return { left = core.memory.offset<u32>(values.left, elements = 0), right = core.memory.offset<u32>(values.right, elements = 0) };",
    ] {
        {
            let (field, valid) = ("left", false);

            let application = compilation(&format!(
                r#"
                trusted module app;
                using core.memory;
                struct Addresses
                {{
                    left: DataPointer<u32>;
                    right: DataPointer<u32>;
                }}
                trusted func produce(pos left: &u32, pos right: &u32) -> Addresses
                    ensures(trusted core.memory.valid_read<u32>(pointer = result.left, count = 1), trusted core.memory.valid_read<u32>(pointer = result.right, count = 1))
                {{
                    return
                    {{
                        left = core.memory.address_of<u32>(left), right = core.memory.address_of<u32>(right)
                    }};
                }}
                trusted func forward(pos values: Addresses) -> Addresses
                    requires(trusted core.memory.valid_read<u32>(pointer = values.left, count = 1), trusted core.memory.valid_read<u32>(pointer = values.right, count = 1))
                    ensures(trusted core.memory.valid_read<u32>(pointer = result.left, count = 1), trusted core.memory.valid_read<u32>(pointer = result.right, count = 1))
                {{
                    {forwarding}
                }}
                func observe(pos pointer: DataPointer<u32>)
                    requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
                {{
                }}
                func caller()
                {{
                    let retained: u32 = 1;
                    let values = {{ let expired: u32 = 0; yield trusted forward(produce(&expired, &retained)); }};
                    trusted observe(values.{field});
                }}
            "#
            ));

            let diagnostics = application.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(DiagnosticKind::CheckingEscapingStorageDependency),
                format_args!("{forwarding}\n{field}"),
            );
        }
    }
}

#[test]
fn input_address_postconditions_preserve_independent_field_origins() {
    let provider = format!(
        r#"
        trusted module app;
        {FIELD_ORIGIN_ADDRESS_DECLARATIONS}
    "#
    );

    for (call, returned) in [
        ("set(&mut values, &expired, &retained);", false),
        ("values.set(&expired, &retained);", false),
        (
            "let sources = produce(&expired, &retained); trusted copy_owned(&mut values, sources);",
            false,
        ),
        (
            "let sources = produce(&expired, &retained); trusted copy_borrowed(&mut values, &sources);",
            false,
        ),
        (
            "let sources = produce(&expired, &retained); trusted derive_owned(&mut values, sources);",
            false,
        ),
        (
            "let sources = produce(&expired, &retained); trusted derive_borrowed(&mut values, &sources);",
            false,
        ),
        (
            "let sources = produce(&expired, &retained); yield trusted copy_from(&sources);",
            true,
        ),
    ] {
        {
            let (field, valid) = ("left", false);

            let body = if returned {
                format!(
                    "let retained: u32 = 1; let values = {{ let expired: u32 = 0; {call} }}; trusted observe(values.{field});"
                )
            } else {
                format!(
                    "let retained: u32 = 1; let mut values = empty(); {{ let expired: u32 = 0; {call} }} trusted observe(values.{field});"
                )
            };

            let application = compilation(&format!(
                r#"
                {provider} func caller()
                {{
                    {body}
                }}
            "#
            ));

            let diagnostics = application.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(DiagnosticKind::CheckingEscapingStorageDependency),
                format_args!("{call}: {field}"),
            );
        }
    }
}

#[test]
fn mutated_address_sources_preserve_their_entry_bounds() {
    let provider = format!(
        r#"
        trusted module app;
        {MUTATED_ADDRESS_SOURCE_DECLARATIONS}
    "#
    );

    for operation in [
        "trusted transfer(&mut destination, &mut source);",
        "destination = trusted take(&mut source);",
        "trusted destination.receive(&mut source);",
        "destination = trusted source.take();",
    ] {
        for clear in [false, true] {
            for expired in [false, true] {
                let provider = if clear {
                    provider.to_owned()
                } else {
                    provider.replace("source.pointer = core.memory.null<u32>();", "")
                };

                let payload = if expired {
                    "expired"
                } else {
                    "retained"
                };

                let body = format!(
                    "let retained: u32 = 1; let mut source = produce(&retained); let mut destination = empty(); {{ let expired: u32 = 0; source = produce(&{payload}); {operation} }} trusted observe(destination.pointer);"
                );

                let application = compilation(&format!(
                    r#"
                    {provider} func caller()
                    {{
                        {body}
                    }}
                "#
                ));

                let diagnostics = application.check_diagnostics();

                assert_eq!(
                    !diagnostics.has_errors(),
                    !expired,
                    "{operation}: clear={clear}, expired={expired}: {diagnostics:#?}"
                );

                if expired {
                    bray_testing::assert_goal_state_diagnostic_kind(
                        diagnostics,
                        DiagnosticKind::CheckingEscapingStorageDependency,
                    );
                }
            }
        }
    }
}
