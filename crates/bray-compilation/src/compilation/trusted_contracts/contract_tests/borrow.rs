use super::fixtures::assert_lowers_without_errors;
use crate::test_support::CLEANUP_TAKEOVER_SOURCE;
use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;

#[test]
fn typed_data_transfers_preserve_borrowed_ownership_markers() {
    let mut failures = Vec::new();

    for (pointee, value) in [
        ("u32", "1"),
        ("(u32?)", "none"),
        ("Data", "Data { value = 1 }"),
        ("OtherPayload", "OtherPayload { marker = OtherMarker {}, value = 1 }"),
        ("[u32; 2]", "[1, 2]"),
        ("Uninit<[u32; 2]>", "kept<[u32; 2]>([1, 2])"),
        ("Uninit<Payload>", "kept<Payload>(Payload { marker = Marker {}, value = 1 })"),
        ("Payload", "Payload { marker = Marker {}, value = 1 }"),
    ] {
        for (operation, capabilities, ended) in [
            (
                format!("trusted core.memory.write<{pointee}>(destination, {value});"),
                "raw_memory, unchecked_init",
                String::new(),
            ),
            (
                format!("_ = trusted core.memory.read<{pointee}>(destination);"),
                "raw_memory",
                format!("ensures(!trusted core.memory.initialized_as<{pointee}>(pointer = destination))"),
            ),
        ] {
            let exposed_routes: &[_] = &[("owner", None), ("trusted forward(owner)", None)];

            let hidden_routes: &[_] = &[
                ("trusted forward(owner)", None),
                ("trusted forward(owner)", Some("trusted transfer(destination);")),
                ("trusted forward(owner)", Some("trusted forward_transfer(borrowed);")),
                ("trusted forward(owner)", Some("transfer_external();")),
                ("trusted forward(owner)", Some("trusted transfer_unresolved(address);")),
            ];

            for (mutable, expose, routes) in [
                ("mut ", "_ = core.memory.address_of<Owner>(owner);", exposed_routes),
                ("", "", hidden_routes),
            ] {
                let callers = routes
                    .iter()
                    .enumerate()
                    .map(|(route, &(borrowed, call))| {
                        let invoke = call.unwrap_or(operation.as_str());

                        let caller_capabilities = if call.is_some() {
                            String::new()
                        } else {
                            format!("uses({capabilities})")
                        };

                        format!(
                            r#"
            trusted func caller_{route}(pos owner: &Owner, pos address: usize)
                requires(trusted held(&owner.marker), trusted known_address(address))
                {caller_capabilities}
            {{
                {expose}
                let borrowed = {borrowed};
                let destination = trusted pointer(borrowed);
                {invoke}
                trusted observe(borrowed);
            }}
            "#
                        )
                    })
                    .collect::<String>();

                let source = format!(
                    r#"
            trusted module app;
            using core.memory;
{CLEANUP_TAKEOVER_SOURCE}
            using core.target;
            struct Marker
            {{
            }}
            struct OtherMarker
            {{
            }}
            struct Data
            {{
                value: u32;
            }}
            struct Payload
            {{
                marker: Marker;
                value: u32;
            }}
            struct OtherPayload
            {{
                marker: OtherMarker;
                value: u32;
            }}
            struct Owner
                requires(trusted held(&self.marker))
            {{
                marker: Marker;
                {mutable}data: u64;
                trusted destruct() requires(trusted held(&self.marker)) executes(total)
                {{
                }}
            }}
            trusted predicate held(marker: &Marker);
            @abi(c)
            @link(name = "native")
            @symbol(name = "pointer")
            extern trusted func native_pointer(pos owner: DataPointer<Owner>) -> DataPointer<{pointee}>
                executes(pure, total) uses(foreign_call);
            trusted func pointer(pos owner: &Owner) -> DataPointer<{pointee}>
                requires(trusted held(&owner.marker))
                ensures(
                    trusted held(&owner.marker),
                    trusted core.memory.valid_write<{pointee}>(pointer = result, count = 1),
                    trusted core.memory.valid_read<{pointee}>(pointer = result, count = 1),
                    trusted core.memory.initialized_as<{pointee}>(pointer = result),
                    trusted core.memory.aligned_for<{pointee}>(pointer = result)
                )
                executes(pure, total) uses(foreign_call)
            {{
                return trusted native_pointer(core.memory.address_of<Owner>(owner));
            }}
            trusted predicate known_address(address: usize);
            @abi(c)
            @link(name = "native")
            @symbol(name = "external_pointer")
            extern trusted func external_pointer() -> DataPointer<{pointee}>
                ensures(
                    trusted core.memory.valid_write<{pointee}>(pointer = result, count = 1),
                    trusted core.memory.valid_read<{pointee}>(pointer = result, count = 1),
                    trusted core.memory.initialized_as<{pointee}>(pointer = result),
                    trusted core.memory.aligned_for<{pointee}>(pointer = result)
                ) executes(pure, total) uses(foreign_call);
            trusted func transfer_external()
                uses(foreign_call, {capabilities})
            {{
                let destination = trusted external_pointer();
                {operation}
            }}
            trusted func transfer_unresolved(pos address: usize)
                requires(trusted known_address(address))
                uses(intrinsic, {capabilities})
            {{
                let destination = trusted core.target.from_exposed_address<{pointee}>(address = address);
                let permit = trusted lambda(pos destination: DataPointer<{pointee}>, pos address: usize)
                    requires(trusted known_address(address))
                    ensures(
                        trusted core.memory.valid_write<{pointee}>(pointer = destination, count = 1),
                        trusted core.memory.valid_read<{pointee}>(pointer = destination, count = 1),
                        trusted core.memory.initialized_as<{pointee}>(pointer = destination),
                        trusted core.memory.aligned_for<{pointee}>(pointer = destination)
                    ) executes(pure, total) {{}};
                trusted permit(destination, address);
                {operation}
            }}
            trusted func transfer(pos destination: DataPointer<{pointee}>)
                requires(
                    trusted core.memory.valid_write<{pointee}>(pointer = destination, count = 1),
                    trusted core.memory.valid_read<{pointee}>(pointer = destination, count = 1),
                    trusted core.memory.initialized_as<{pointee}>(pointer = destination),
                    trusted core.memory.aligned_for<{pointee}>(pointer = destination)
                ) {ended} uses({capabilities}) {{ {operation} }}
            trusted func transfer_owner(pos owner: &Owner)
                requires(trusted held(&owner.marker))
                uses({capabilities})
            {{
                let destination = trusted pointer(owner);
                {operation}
            }}
            trusted func forward_transfer(pos owner: &Owner)
                requires(trusted held(&owner.marker))
            {{
                trusted transfer_owner(owner);
            }}
            func forward(pos owner: &Owner) -> &Owner
                requires(trusted held(&owner.marker))
                ensures(trusted held(&result.marker)) executes(pure, total)
            {{
                return owner;
            }}
            func observe(pos owner: &Owner)
                requires(trusted held(&owner.marker)) executes(pure, total) {{}}
            {callers}
            "#
                );

                let application = super::fixtures::foreign_compilation(&source);
                let diagnostics = application.check_diagnostics();

                if diagnostics.has_errors() {
                    failures.push(format!("{source}: {diagnostics:#?}"));
                }
            }
        }
    }

    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn borrowed_payload_writes_preserve_marker_evidence_without_retiring_the_carrier() {
    for (ty, result, argument, valid) in [
        ("Marker", "&result.marker", "&guard.marker", true),
        ("Guard", "&result", "guard", false),
    ] {
        for mutation in [
            "guard.payload.value = true;",
            "if flag { guard.payload.value = true; } else { guard.payload.value = false; }",
            "let index: usize = if flag { yield 0; } else { yield 1; }; guard.payload.counts[index] += 1; opaque();",
        ] {
            let source = format!(
                r#"
                trusted module app;
                struct Marker
                {{
                }}
                struct Payload
                {{
                    mut value: bool;
                    mut counts: [u32; 2];
                }}
                struct Guard
                {{
                    marker: Marker;
                    payload: &mut Payload;
                }}
                trusted predicate held(value: &{ty});
                trusted func acquire(pos payload: &mut Payload) -> Guard
                    ensures(trusted held({result})) executes(pure, total)
                {{
                    return
                    {{
                        marker = Marker {{}}, payload = payload
                    }};
                }}
                func observe(pos guard: &Guard)
                    requires(trusted held({argument})) executes(pure, total) {{}}
                @link(name = "native")
                @symbol(name = "opaque")
                extern func opaque();
                func caller(pos flag: bool)
                {{
                    let zero: u32 = 0;
                    let mut payload: Payload = {{ value = false, counts = [zero, zero] }};
                    let mut guard = acquire(&mut payload);
                    {mutation}
                    trusted observe(&guard);
                }}
            "#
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
fn consuming_wrapper_transfers_a_forwarded_stored_borrow() {
    let application = compilation(
        r#"
        module app;
        func forward(pos value: &u32) -> &u32
        {
            return value;
        }
        struct Wrapper
        {
            value: &u32;
            consume func get() -> &u32
            {
                return forward(self.value);
            }
        }
        func caller()
        {
            let value: u32 = 7;
            let wrapper: Wrapper = { value = &value };
            let borrowed = wrapper.get();
        }
    "#,
    );

    assert_lowers_without_errors(&application, "caller");
}
