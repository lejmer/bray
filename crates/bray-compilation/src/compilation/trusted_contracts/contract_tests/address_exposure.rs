use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;

#[test]
fn publishing_a_static_address_keeps_what_is_known_about_statics() {
    for directive in ["", "@thread_local"] {
        for address in ["&TOKEN", "&owner.marker"] {
            for observed in ["TOKEN", "OTHER"] {
                let source = format!(
                    r#"
                    trusted module app;
                    using core.memory;
                    using core.target;
                    struct Marker
                    {{
                    }}
                    struct Owner
                    {{
                        marker: Marker;
                    }}
                    trusted predicate live(marker: &Marker);
                    trusted const func make_marker() -> Marker
                        ensures(trusted live(&result))
                    {{
                        return Marker
                        {{
                        }};
                    }}
                    trusted func create() -> Owner
                        ensures(trusted live(&result.marker))
                    {{
                        return
                        {{
                            marker = Marker {{}}
                        }};
                    }}
                    {directive} static TOKEN: Marker = make_marker();
                    {directive} static OTHER: Marker = make_marker();
                    trusted func publish(pos owner: &Owner) -> usize
                        uses(intrinsic)
                    {{
                        return trusted core.target.expose_address<Marker>(
                            core.memory.address_of<Marker>({address})
                        );
                    }}
                    trusted func relay(pos owner: &Owner) -> usize
                    {{
                        return publish(owner);
                    }}
                    @link(name = "native")
                    @symbol(name = "opaque")
                    extern func opaque();
                    trusted func observe(pos marker: &Marker)
                        requires(trusted live(marker)) executes(pure, total) {{}}
                    func caller()
                    {{
                        trusted observe(&TOKEN);
                        trusted observe(&OTHER);
                        let owner = create();
                        _ = relay(&owner);
                        opaque();
                        trusted observe(&{observed});
                    }}
                    "#,
                );

                let application = compilation(&source);
                let diagnostics = application.check_diagnostics();

                // Nothing may write through an address that comes from a shared borrow.
                assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
            }
        }
    }
}

#[test]
fn publishing_global_addresses_keeps_unpublished_input_ownership() {
    for directive in ["", "@thread_local"] {
        for (address, valid) in [("&TOKEN", true), ("&owner.marker", true)] {
            let source = format!(
                r#"
                trusted module app;
                using core.memory;
                using core.target;
                struct Marker
                {{
                }}
                struct Owner
                {{
                    marker: Marker;
                }}
                trusted predicate live(marker: &Marker);
                trusted func create() -> Owner
                    ensures(trusted live(&result.marker))
                {{
                    return
                    {{
                        marker = Marker {{}}
                    }};
                }}
                {directive} static TOKEN: Marker = Marker {{}};
                trusted func publish(pos owner: &Owner) -> usize
                    uses(intrinsic)
                {{
                    return trusted core.target.expose_address<Marker>(core.memory.address_of<Marker>({address}));
                }}
                @link(name = "native")
                @symbol(name = "opaque")
                extern func opaque();
                @link(name = "native")
                @symbol(name = "observe")
                extern trusted func observe(pos owner: Owner)
                    requires(trusted live(&owner.marker));
                func caller()
                {{
                    let owner = create();
                    _ = publish(&owner);
                    opaque();
                    trusted observe(owner);
                }}
                "#,
            );

            bray_testing::assert_goal_state_diagnostic_outcome(
                compilation(&source).check_diagnostics(),
                (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
                &source,
            );
        }
    }
}

#[test]
fn storing_address_bits_in_outer_storage_cannot_outlive_the_pointee() {
    let application = compilation(
        r#"
        trusted module app;
        using core.memory;
        trusted func caller()
            uses(raw_memory, unchecked_init)
        {
            let mut storage: DataPointer<u32> = core.memory.null<u32>();
            let slot = core.memory.address_of_mut<DataPointer<u32>>(&mut storage);
            {
                let payload: u32 = 7;
                let pointer = core.memory.address_of<u32>(&payload);
                trusted core.memory.write<DataPointer<u32>>(slot, pointer);
            }
            let bits = trusted core.memory.read<DataPointer<u32>>(slot);
            _ = bits;
        }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn address_retirement_preserves_only_independent_returned_guarantees() {
    let receipt_declarations = super::fixtures::RECEIPT_DECLARATIONS;

    for (after, valid) in [
        ("trusted observe_marker(&receipt);", false),
        ("trusted observe_address(&receipt);", false),
    ] {
        let source = format!(
            r#"
            trusted module app;
            {receipt_declarations}
            trusted func produce(pos payload: &u32) -> Receipt
                ensures(
                    trusted held(owner = &result.marker),
                    trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1)
                )
            {{
                return
                {{
                    marker = Marker {{}}, pointer = core.memory.address_of<u32>(payload)
                }};
            }}
            func observe_marker(pos receipt: &Receipt)
                requires(trusted held(owner = &receipt.marker)) {{}}
            func observe_address(pos receipt: &Receipt)
                requires(trusted core.memory.valid_read<u32>(pointer = receipt.pointer, count = 1)) {{}}
            func caller()
            {{
                let receipt =
                {{
                    let payload: u32 = 0;
                    yield produce(&payload);
                }};
                {after}
            }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingEscapingStorageDependency),
            &source,
        );
    }
}

#[test]
fn address_guarantees_follow_derived_values_without_revoking_independent_markers() {
    let receipt_declarations = super::fixtures::RECEIPT_DECLARATIONS;

    for (body, valid) in [
        (
            "let payload: u32 = 0; let receipt = trusted shifted(core.memory.address_of<u32>(&payload)); trusted observe(receipt.pointer);",
            true,
        ),
        (
            "let receipt = { let payload: u32 = 0; yield trusted shifted(core.memory.address_of<u32>(&payload)); }; trusted observe(receipt.pointer);",
            false,
        ),
        (
            "let receipt = { let payload: u32 = 0; yield trusted shifted(core.memory.address_of<u32>(&payload)); }; trusted observe_marker(&receipt);",
            false,
        ),
        (
            "let receipt = { let payload: u32 = 0; yield trusted shifted(core.memory.address_of<u32>(&payload)); }; let complete = receipt; trusted observe_marker(&complete);",
            false,
        ),
    ] {
        let application = compilation(&format!(
            r#"
            trusted module app;
            {receipt_declarations}
            trusted func shifted(pos pointer: DataPointer<u32>) -> Receipt
                requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
                ensures(
                    trusted held(owner = &result.marker),
                    trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1)
                )
            {{
                return
                {{
                    marker = Marker {{}}, pointer = core.memory.offset<u32>(pointer, elements = 0)
                }};
            }}
            func observe(pos pointer: DataPointer<u32>)
                requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1)) {{}}
            func observe_marker(pos receipt: &Receipt)
                requires(trusted held(owner = &receipt.marker)) {{}}
            func caller()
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
fn input_postconditions_expire_only_their_address_access() {
    for (setter, call) in [
        (
            r#"
                trusted func set(pos receipt: &mut Receipt, pos payload: &u32)
                    requires(trusted held(owner = &receipt.marker))
                    ensures(trusted held(owner = &receipt.marker), trusted core.memory.valid_read<u32>(pointer = receipt.pointer, count = 1))
                {
                    receipt.pointer = core.memory.address_of<u32>(payload);
                }
            "#,
            "trusted set(&mut receipt, &payload)",
        ),
        (
            r#"
                impl Receipt
                {
                    trusted mut func set(pos payload: &u32)
                        requires(trusted held(owner = &self.marker))
                        ensures(trusted held(owner = &self.marker), trusted core.memory.valid_read<u32>(pointer = self.pointer, count = 1))
                    {
                        self.pointer = core.memory.address_of<u32>(payload);
                    }
                }
            "#,
            "trusted receipt.set(&payload)",
        ),
        (
            r#"
                trusted func set(pos receipt: &mut Receipt, pos payload: &u32) -> Marker
                    requires(trusted held(owner = &receipt.marker))
                    ensures(trusted held(owner = &result) && trusted held(owner = &receipt.marker) && trusted core.memory.valid_read<u32>(pointer = receipt.pointer, count = 1))
                {
                    receipt.pointer = core.memory.address_of<u32>(payload);
                    return Marker {};
                }
            "#,
            "trusted set(&mut receipt, &payload)",
        ),
    ] {
        for (body, valid) in [
            (
                format!("let payload: u32 = 0; let returned = {call}; trusted observe(receipt.pointer);"),
                true,
            ),
            (
                format!("let returned = {{ let payload: u32 = 0; yield {call}; }}; trusted observe(receipt.pointer);"),
                false,
            ),
            (
                format!("let returned = {{ let payload: u32 = 0; yield {call}; }}; trusted observe_marker(&receipt);"),
                false,
            ),
        ] {
            let application = compilation(&format!(
                r#"
                trusted module app;
                using core.memory;
                struct Marker
                {{
                }}
                struct Receipt
                {{
                    marker: Marker;
                    mut pointer: DataPointer<u32>;
                }}
                trusted predicate held(owner: &Marker);
                trusted func produce() -> Receipt
                    ensures(trusted held(owner = &result.marker))
                {{
                    return
                    {{
                        marker = Marker {{}}, pointer = core.memory.null<u32>()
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
                {setter}
                func caller()
                {{
                    let mut receipt = produce();
                    {body}
                }}
            "#
            ));

            let diagnostics = application.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(DiagnosticKind::CheckingEscapingStorageDependency),
                format_args!("{setter}\n{body}"),
            );
        }
    }
}
