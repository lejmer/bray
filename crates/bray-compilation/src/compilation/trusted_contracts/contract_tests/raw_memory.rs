use bray_diagnostics::{DiagnosticKind};
use crate::compilation::result_dependencies::{callable_dependencies};
use crate::test_support::{compilation, source_function, source_function_body_key};
use super::fixtures::{diagnostic_at_call, production_sync_compilation};

#[test]
fn copied_addresses_keep_value_dependencies_without_the_container_loan() {
    for mutation in ["", "source = 1;"] {
        let source = format!(
            r#"
            trusted module app;
            using core.memory;
            struct Marker
            {{
            }}
            struct Reference
            {{
                acquisition: Marker;
                pointer: DataPointer<u32>;
            }}
            trusted predicate acquired(owner: &Marker);
            trusted func fresh(pos pointer: DataPointer<u32>) -> Reference
                ensures(trusted acquired(owner = &result.acquisition))
            {{
                return
                {{
                    acquisition = Marker {{}}, pointer = pointer
                }};
            }}
            const func borrow_reference(pos owner: &Reference) -> &Reference
                executes(pure, total)
            {{
                return owner;
            }}
            trusted func retain(pos owner: &Reference) -> Reference
                requires(trusted acquired(owner = &owner.acquisition))
                ensures(trusted acquired(owner = &result.acquisition))
            {{
                return
                {{
                    acquisition = Marker {{}}, pointer = owner.pointer
                }};
            }}
            func release_reference(pos owner: Reference)
                requires(trusted acquired(owner = &owner.acquisition))
            {{
            }}
            func caller()
            {{
                let mut source: u32 = 0;
                let first = fresh(core.memory.address_of<u32>(&source));
                let second = retain(borrow_reference(&first));
                release_reference(first);
                {mutation}
                release_reference(second);
            }}
            "#
        );

        let application = compilation(&source);

        assert!(
            !application.syntax_tree_result().diagnostics().has_errors(),
            "{source}: {:?}",
            application.syntax_tree_result().diagnostics()
        );

        let checked = application
            .lowered_unit(source_function_body_key(&application, "caller"))
            .expect("address retention keeps its checked producer contracts");

        assert!(
            !checked.diagnostics().has_errors(),
            "{source}: {checked:#?}"
        );
    }
}

#[test]
#[ignore = "tier:proof"]
fn returned_address_origin_is_independent_of_its_lifetime_anchor() {
    let application = production_sync_compilation(
        r#"
        trusted module app;

        using std.memory;
        trusted func exact(pos owner: &bool, pos payload: &bool) -> &bool
            uses(raw_memory, unchecked_alias)
        {
            let pointer = std.memory.address_of<bool>(payload);
            return trusted std.memory.borrow_from<bool, bool>(owner, pointer);
        }
    "#,
    );

    let checked = application
        .lowered_unit(source_function_body_key(&application, "exact"))
        .expect("fixture callable must lower successfully");

    assert!(
        !checked.diagnostics().has_errors(),
        "{:?}",
        checked.diagnostics()
    );

    let callable = crate::test_support::source_function(&application, "exact");

    let template = callable_dependencies(&application, callable.into());

    assert_eq!(
        template.borrows().as_ref(),
        &[bray_symbols::DependencyBorrowRelation::new(
            Some(bray_symbols::DependencySubject::root(
                bray_symbols::DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(1))
            )),
            bray_symbols::DependencySubject::root(bray_symbols::DependencySubjectRoot::Result),
            bray_symbols::DependencyReferenceKind::Borrow,
        )]
    );
}

#[test]
fn raw_entry_addresses_do_not_replace_borrowed_owners_at_completion() {
    for (body, valid) in [
        (
            r#"
            let recognize = trusted lambda(pos input: &DataPointer<Owner>, pos address: DataPointer<Owner>)
                requires(trusted slot(pointer = address))
                ensures(trusted borrowed_slot(input = input))
                executes(pure, total) {};
            let observe = lambda(pos input: &DataPointer<Owner>)
                requires(trusted borrowed_slot(input = input))
                executes(pure, total) {};
            trusted recognize(&pointer, pointer);
            observe(&pointer);
            "#,
            true,
        ),
        (
            "let owner = borrow_owner(&pointer, pointer); visit(owner, callback); visit(owner, callback);",
            true,
        ),
        (
            "let owner = borrow_owner(&pointer, pointer); loop { visit(owner, callback); if !again { return; } }",
            true,
        ),
        (
            "let owner = borrow_owner(&pointer, pointer); clear_slot(capability, pointer); visit(owner, callback);",
            true,
        ),
        (
            "let owner = borrow_owner(&pointer, pointer); pointer = std.memory.null<Owner>(); visit(owner, callback);",
            false,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;
            using core.memory;
            struct Marker
            {{
            }}
            struct Owner
            {{
                marker: Marker;
                backing: DataPointer<u8>;
                mut slot: u32?;
            }}
            callable Callback = @abi(c) trusted func();
            trusted predicate slot(pointer: DataPointer<Owner>);
            trusted predicate borrowed_slot(input: &DataPointer<Owner>);
            trusted predicate held(marker: &Marker);
            trusted func borrow_owner(pos input: &DataPointer<Owner>, pos address: DataPointer<Owner>) -> &Owner
                requires(trusted slot(pointer = address))
                ensures(trusted held(marker = &result.marker))
                executes(pure, total)
                uses(raw_memory, unchecked_alias)
            {{
                let permit = trusted lambda(pos address: DataPointer<Owner>)
                    requires(trusted slot(pointer = address))
                    ensures(
                        trusted core.memory.valid_read<Owner>(pointer = address, count = 1),
                        trusted core.memory.aligned_for<Owner>(pointer = address),
                        trusted core.memory.initialized_as<Owner>(pointer = address),
                        trusted core.memory.shared_alias_valid<Owner>(pointer = address),
                        trusted core.memory.epoch_current<Owner>(pointer = address),
                        trusted core.memory.synchronized_access<Owner>(pointer = address),
                        trusted core.memory.movement_stable<Owner>(pointer = address),
                        trusted core.memory.finalization_pending<Owner>(pointer = address)
                    )
                    executes(pure, total) {{}};
                trusted permit(address);
                return trusted std.memory.borrow_from<Owner, DataPointer<Owner>>(input, address);
            }}
            trusted func clear_slot(pos capability: &mut bool, pos address: DataPointer<Owner>)
                requires(trusted slot(pointer = address))
                uses(raw_memory, unchecked_alias)
            {{
                let permit = trusted lambda(pos address: DataPointer<Owner>)
                    requires(trusted slot(pointer = address))
                    ensures(
                        trusted core.memory.valid_write<Owner>(pointer = address, count = 1),
                        trusted core.memory.aligned_for<Owner>(pointer = address),
                        trusted core.memory.initialized_as<Owner>(pointer = address),
                        trusted core.memory.exclusive_alias_valid<Owner>(pointer = address),
                        trusted core.memory.epoch_current<Owner>(pointer = address),
                        trusted core.memory.synchronized_access<Owner>(pointer = address),
                        trusted core.memory.movement_stable<Owner>(pointer = address),
                        trusted core.memory.finalization_pending<Owner>(pointer = address)
                    )
                    executes(pure, total) {{}};
                trusted permit(address);
                let borrowed = trusted std.memory.borrow_mut_from<Owner, bool>(capability, address);
                borrowed.slot = none;
            }}
            trusted func visit(pos owner: &Owner, pos callback: Callback)
                requires(trusted held(marker = &owner.marker))
                ensures(trusted held(marker = &owner.marker))
                uses(foreign_call)
            {{
                callback();
            }}
            func caller(pos mut pointer: DataPointer<Owner>, pos callback: Callback, pos again: bool, pos capability: &mut bool)
                requires(trusted slot(pointer = pointer))
            {{
                {body}
            }}
        "#
        );

        let application = production_sync_compilation(&source);

        let checked = application
            .lowered_unit(source_function_body_key(&application, "caller"))
            .expect("fixture callable must lower successfully");

        assert_eq!(
            !checked.diagnostics().has_errors(),
            valid,
            "{source}: {:?}",
            checked.diagnostics()
        );
    }
}

#[test]
fn typed_raw_transfers_keep_shared_borrowed_owners_but_not_their_pointees() {
    for (field, valid) in [("u64", true), ("DataPointer<u8>", false)] {
        for (pointee, operation) in [
            ("Owner", "let taken = trusted core.memory.read<$POINTEE>(address);"),
            ("Other", "let taken = trusted core.memory.read<$POINTEE>(address);"),
            ("Containing", "let taken = trusted core.memory.read<$POINTEE>(address);"),
            ("u64", "trusted core.memory.write<u64>(address, 0);"),
        ] {
        let source = r#"trusted module app;
using core.memory;
struct Owner
{
    address: $FIELD;
}
struct Other
{
    value: u64;
}
struct Containing
{
    owner: Owner;
}
trusted predicate live(owner: &Owner);
@abi(c)
@link(name = "native")
@symbol(name = "pointer")
extern trusted func native_pointer(pos owner: DataPointer<Owner>) -> DataPointer<$POINTEE>
    executes(pure, total) uses(foreign_call);
trusted func pointer(pos owner: &Owner) -> DataPointer<$POINTEE>
    requires(trusted live(owner))
    ensures(
        trusted live(owner),
        trusted core.memory.valid_read<$POINTEE>(pointer = result, count = 1),
        trusted core.memory.valid_write<$POINTEE>(pointer = result, count = 1),
        trusted core.memory.initialized_as<$POINTEE>(pointer = result),
        trusted core.memory.aligned_for<$POINTEE>(pointer = result)
    )
    executes(pure, total) uses(foreign_call)
{
    return native_pointer(core.memory.address_of<Owner>(owner));
}
func observe(pos owner: &Owner)
    requires(trusted live(owner))
    executes(pure, total)
{
}
trusted func caller(pos owner: &Owner)
    requires(trusted live(owner))
    uses($CAPABILITIES)
{
    let address = trusted pointer(owner);
    $OPERATION
    observe(owner);
}
"#.replace("$CAPABILITIES", if operation.contains(".write<") { "raw_memory, unchecked_init" } else { "raw_memory" }).replace("$FIELD", field).replace("$OPERATION", operation).replace("$POINTEE", pointee);

        let application = super::fixtures::foreign_compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert_eq!(!diagnostics.has_errors(), valid, "{source}: {diagnostics:#?}");
        }
    }
}

#[test]
fn raw_write_admission_retains_the_permit_of_an_initialized_payload() {
    for (storage, retained) in [
        ("core.memory.uninit_from<State>(state)", true),
        ("{ _ = core.memory.uninit_from<State>(state); yield core.memory.uninit<State>(); }", false),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            using core.target;

            struct State
            {{
                address: usize;
            }}

            struct Context
            {{
                storage: Uninit<State>;
            }}

            trusted predicate owns(state: &State);

            trusted func probe(pos state: State)
                requires(trusted owns(&state))
                uses(intrinsic, raw_memory, unchecked_init)
            {{
                let pointer = trusted core.target.from_exposed_address<Context>(address = state.address);
                let permit = trusted lambda(pos state: &State, pos pointer: DataPointer<Context>)
                    requires(trusted owns(state))
                    ensures(
                        trusted core.memory.valid_write<Context>(pointer = pointer, count = 1),
                        trusted core.memory.aligned_for<Context>(pointer = pointer)
                    )
                    executes(pure, total) {{}};

                trusted permit(&state, pointer);
                trusted core.memory.write<Context>(pointer, {{ storage = {storage} }});
            }}
        "#
        );

        let application = compilation(&source);

        let lowered = application
            .lowered_unit(source_function_body_key(&application, "probe"))
            .expect("protected storage probe can be lowered");

        let diagnostics = lowered.diagnostics();

        assert_eq!(!diagnostics.has_errors(), retained, "{source}: {diagnostics:#?}");

        if !retained {
            assert!(diagnostics.by_kind(DiagnosticKind::CheckingTrustedObligationNotProven).any(|diagnostic| {
                diagnostic.primary_span().is_some_and(|span|
                    diagnostic_at_call(diagnostic, span.source_id(), &source, "core.memory.write<Context>"))
            }), "{diagnostics:#?}");
        }
    }
}

#[test]
fn raw_writes_invalidate_only_the_reached_witness_observations() {
    for (field, ty, value, valid) in [
        ("payload", "u64", "1", true),
        ("lease.active", "bool", "false", false),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            trusted predicate live(value: &Lease);
            struct Lease
            {{
                mut active: bool;
            }}
            struct Access
            {{
                mut payload: u64;
                mut lease: Lease;
            }}
            trusted func acquire() -> Access
                ensures(trusted live(&result.lease))
            {{
                return
                {{
                    payload = 0, lease =
                    {{
                        active = true
                    }}
                }};
            }}
            func observe(pos lease: &Lease)
                requires(trusted live(lease))
                ensures(trusted live(lease)) executes(pure, total) {{}}
            trusted func caller()
                uses(raw_memory, unchecked_init)
            {{
                let mut access = acquire();
                observe(&access.lease);
                let pointer = core.memory.address_of_mut<{ty}>(&mut access.{field});
                let alias = pointer;
                trusted core.memory.write<{ty}>(alias, {value});
                observe(&access.lease);
            }}
        "#
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert_eq!(
            !diagnostics.has_errors(),
            valid,
            "{source}: {diagnostics:#?}"
        );

        if !valid {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingTrustedObligationNotProven,
            );
        }
    }
}

#[test]
fn raw_retirement_keeps_owned_and_shared_borrowed_storage() {
    for (parameter, operation, expected) in [
        ("Owner", "", None),
        ("&Owner", "", None),
        ("Owner", "_ = trusted core.memory.read<u8>(owner.pointer);", Some(DiagnosticKind::CheckingMemoryOperationAfterDeallocation)),
    ] {
        let source = r#"
            trusted module app;

            using core.memory;

            struct Marker
            {
            }

            trusted predicate live(marker: &Marker);

            struct Owner
            {
                marker: Marker;
                pointer: DataPointer<u8>;

                trusted destruct()
                    requires(trusted live(&self.marker))
                {
                }
            }

            func observe(pos owner: &Owner)
                requires(trusted live(&owner.marker))
            {
            }

            trusted func probe(pos owner: PARAMETER, pos allocation: DataPointer<u8>)
                requires(
                    trusted live(&owner.marker),
                    trusted core.memory.owned_allocation(pointer = allocation, bytes = 1, align = 1),
                    trusted core.memory.valid_read<u8>(pointer = owner.pointer, count = 1),
                    trusted core.memory.aligned_for<u8>(pointer = owner.pointer),
                    trusted core.memory.initialized_as<u8>(pointer = owner.pointer)
                )
                uses(manual_alloc, raw_memory)
            {
                trusted core.memory.deallocate(allocation, bytes = 1, align = 1);
                READ_POINTEE
                observe(&owner);
            }
        "#.replace("PARAMETER", parameter).replace("READ_POINTEE", operation);

        let application = compilation(&source);

        let checked = application.lowered_unit(source_function_body_key(&application, "probe"))
            .expect("raw retirement probe lowers");

        assert_eq!(!checked.diagnostics().has_errors(), expected.is_none(), "{parameter}, {operation}: {:?}", checked.diagnostics());

        if let Some(expected) = expected {
            bray_testing::assert_goal_state_diagnostic_kind(checked.diagnostics(), expected);
        }
    }
}

#[test]
fn nested_raw_retirement_carries_only_definite_prior_consumption() {
    for (body, capabilities, valid) in [
        (
            "let value = trusted core.memory.read<Value>(pointer); _ = value;",
            "manual_alloc, raw_memory, unchecked_init",
            true,
        ),
        (
            "if should_consume { _ = trusted core.memory.read<Value>(pointer); }",
            "manual_alloc, raw_memory, unchecked_init",
            false,
        ),
        (
            "let value = trusted core.memory.read<Value>(pointer); trusted core.memory.write<Value>(pointer, value);",
            "manual_alloc, raw_memory, unchecked_init",
            false,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            struct Value
            {{
                payload: u64;

                destruct() executes(pure, total)
                {{
                }}
            }}

            trusted func retire(pos pointer: DataPointer<u8>)
                requires(trusted core.memory.owned_allocation(
                    pointer = pointer,
                    bytes = 1,
                    align = 1
                ))
                uses(manual_alloc)
            {{
                trusted core.memory.deallocate(
                    pointer,
                    bytes = 1,
                    align = 1
                );
            }}

            trusted func probe(pos pointer: DataPointer<Value>, pos should_consume: bool)
                requires(
                    trusted core.memory.owned_allocation(
                        pointer = core.memory.byte_address<Value>(pointer),
                        bytes = 1,
                        align = 1
                    ),
                    trusted core.memory.valid_read<Value>(pointer = pointer, count = 1),
                    trusted core.memory.valid_write<Value>(pointer = pointer, count = 1),
                    trusted core.memory.aligned_for<Value>(pointer = pointer)
                )
                uses({capabilities})
            {{
                trusted core.memory.write<Value>(pointer, {{ payload = 1 }});
                {body}
                trusted retire(core.memory.byte_address<Value>(pointer));
            }}
            "#
        );

        let application = compilation(&source);

        let checked = application
            .lowered_unit(source_function_body_key(&application, "probe"))
            .expect("nested retirement fixture lowers");

        assert_eq!(
            !checked.diagnostics().has_errors(),
            valid,
            "{source}: {:?}",
            checked.diagnostics()
        );

        if !valid {
            bray_testing::assert_goal_state_diagnostic_kind(
                checked.diagnostics(),
                DiagnosticKind::CheckingDeallocationWithOutstandingObligations,
            );
        }
    }
}

#[test]
fn returned_raw_allocation_retains_the_exact_preceding_discharge() {
    let source = r#"
        trusted module app;

        using core.memory;

        struct Value
        {
            payload: u64;

            destruct() executes(pure, total)
            {
            }
        }

        struct Allocation
        {
            pointer: DataPointer<u8>;

            trusted destruct()
                uses(manual_alloc)
            {
                trusted core.memory.deallocate(self.pointer, bytes = 1, align = 1);
            }
        }

        trusted func take(pos pointer: DataPointer<Value>) -> Allocation
            requires(
                trusted core.memory.owned_allocation(
                    pointer = core.memory.byte_address<Value>(pointer),
                    bytes = 1,
                    align = 1
                ),
                trusted core.memory.valid_read<Value>(pointer = pointer, count = 1),
                trusted core.memory.initialized_as<Value>(pointer = pointer),
                trusted core.memory.aligned_for<Value>(pointer = pointer)
            )
            ensures(trusted core.memory.owned_allocation(
                pointer = result.pointer,
                bytes = 1,
                align = 1
            ))
            uses(raw_memory)
        {
            let value = trusted core.memory.read<Value>(pointer);
            _ = value;

            return
            {
                pointer = core.memory.byte_address<Value>(pointer)
            };
        }

        trusted func probe(pos pointer: DataPointer<Value>)
            requires(
                trusted core.memory.owned_allocation(
                    pointer = core.memory.byte_address<Value>(pointer),
                    bytes = 1,
                    align = 1
                ),
                trusted core.memory.valid_read<Value>(pointer = pointer, count = 1),
                trusted core.memory.valid_write<Value>(pointer = pointer, count = 1),
                trusted core.memory.aligned_for<Value>(pointer = pointer)
            )
            uses(manual_alloc, raw_memory, unchecked_init)
        {
            trusted core.memory.write<Value>(pointer, { payload = 1 });
            _ = trusted take(pointer);
        }
    "#;

    let application = compilation(source);

    let checked = application
        .lowered_unit(source_function_body_key(&application, "probe"))
        .expect("returned raw allocation probe lowers");

    assert!(!checked.diagnostics().has_errors(), "{:?}", checked.diagnostics());
}

#[test]
fn nullable_allocation_publication_uses_its_declared_result_owner() {
    let source = r#"
        trusted module app;

        using core.memory;

        struct Allocation
        {
            pointer: DataPointer<u8>;

            trusted destruct()
                requires(trusted core.memory.owned_allocation(
                    pointer = self.pointer,
                    bytes = 1,
                    align = 1
                ))
                uses(manual_alloc)
            {
                trusted core.memory.deallocate(self.pointer, bytes = 1, align = 1);
            }
        }

        trusted func allocate() -> DataPointer<u8>
            ensures(trusted core.memory.owned_allocation(
                pointer = result,
                bytes = 1,
                align = 1
            ))
            uses(manual_alloc)
        {
            return trusted core.memory.allocate(bytes = 1, align = 1);
        }

        const func allocation_value(pos owner: &(Allocation?)) -> &Allocation
            requires(owner matches ?_)
            executes(pure, total)
        {
            return match owner
            {
                case ?value { yield &value; }
                case none { panic("missing allocation"); }
            };
        }

        trusted func try_allocation(pos present: bool) -> Allocation?
            ensures(
                result matches none || trusted core.memory.owned_allocation(
                    pointer = allocation_value(&result).pointer,
                    bytes = 1,
                    align = 1
                )
            )
            uses(manual_alloc)
        {
            if !present
            {
                return none;
            }

            return
            {
                pointer = trusted allocate()
            };
        }

        trusted func release(pos allocation: Allocation)
            requires(trusted core.memory.owned_allocation(
                pointer = allocation.pointer,
                bytes = 1,
                align = 1
            ))
            uses(manual_alloc)
        {
            _ = allocation;
        }

        extern trusted func opaque();

        func caller(pos present: bool, pos other_present: bool)
            uses(manual_alloc)
        {
            let allocation = match consume trusted try_allocation(present)
            {
                case ?value { yield value; }
                case none { return; }
            };

            trusted opaque();

            let other = match consume trusted try_allocation(other_present)
            {
                case ?value { yield value; }
                case none
                {
                    trusted release(allocation);
                    return;
                }
            };

            trusted release(allocation);
            trusted release(other);
        }
    "#;

    let application = compilation(source);
    let producer = callable_dependencies(&application, source_function(&application, "try_allocation").into());

    assert!(
        producer.captured_values().iter().flat_map(|row| row.carriers.iter()).any(|carrier| {
            carrier.path().first() == Some(&bray_symbols::DependencyProjection::NullableValue)
        }),
        "the trusted producer publishes its declared nullable allocation owner: {producer:#?}"
    );

    let checked = application
        .lowered_unit(source_function_body_key(&application, "caller"))
        .expect("nullable allocation consumer lowers");

    assert!(!checked.diagnostics().has_errors(), "{:?}", checked.diagnostics());
}

#[test]
fn copyable_access_from_an_owner_survives_the_temporary_loan() {
    let source = r#"
        trusted module app;

        using core.memory;

        struct Value
        {
            payload: u64;
        }

        struct Owner
        {
            pointer: DataPointer<Value>;
        }

        trusted predicate retained(owner: &Owner);

        trusted func probe(pos owner: Owner)
            requires(trusted retained(owner = &owner))
            uses(raw_memory, unchecked_init)
        {
            let pointer = owner.pointer;

            let permit = trusted lambda(pos owner: &Owner, pos pointer: DataPointer<Value>)
                requires(trusted retained(owner = owner))
                ensures(
                    trusted core.memory.valid_write<Value>(pointer = pointer, count = 1),
                    trusted core.memory.aligned_for<Value>(pointer = pointer)
                )
                executes(pure, total) {};

            trusted permit(&owner, pointer);
            trusted core.memory.write<Value>(pointer, { payload = 1 });
        }
    "#;

    let application = compilation(source);

    let checked = application
        .lowered_unit(source_function_body_key(&application, "probe"))
        .expect("copyable access probe lowers");

    assert!(!checked.diagnostics().has_errors(), "{:?}", checked.diagnostics());
}

#[test]
fn raw_extraction_transfers_a_complete_nullable_witness() {
    for (extra_read, use_owner, valid) in [
        ("", "observe(&complete);", true),
        ("", "if owner matches none
                    {
                        touch(complete.pointer);
                        require_empty(&owner);
                    }", true),
        ("", "touch(complete.pointer);

                    observe(&complete);", false),
        ("", "let fabricated: Owner =
                    {
                        epoch = complete.epoch,
                        pointer = complete.pointer
                    };

                    observe(&fabricated);", false),
        ("_ = trusted core.memory.read<T>(pointer);", "observe(&complete);", false),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            struct Owner
            {{
                epoch: u64;
                pointer: DataPointer<u64>;
            }}

            trusted predicate live(owner: &Owner);

            trusted func acquire(pos pointer: DataPointer<u64>) -> Owner
                ensures(trusted live(owner = &result))
            {{
                return
                {{
                    epoch = 1,
                    pointer = pointer
                }};
            }}

            func observe(pos owner: &Owner)
                requires(trusted live(owner = owner))
            {{
            }}

            trusted func exchange<T>(pos storage: &mut T, pos value: T) -> T
                uses(raw_memory, unchecked_init)
            {{
                let pointer = core.memory.address_of_mut<T>(storage);
                let previous = trusted core.memory.read<T>(pointer);
                {extra_read}
                trusted core.memory.write<T>(pointer, value);
                return previous;
            }}

            func require_empty(pos owner: &(Owner?))
                requires(owner matches none)
                executes(pure, total)
            {{
            }}

            func caller(
                pos present: bool,
                pos pointer: DataPointer<u64>,
                pos touch: func(pos pointer: DataPointer<u64>) -> unit
            )
            {{
                let mut owner: Owner? = if present
                {{
                    yield acquire(pointer);
                }}
                else
                {{
                    yield none;
                }};

                let moved = exchange<(Owner?)>(&mut owner, none);

                if let ?complete = moved
                {{
                    {use_owner}
                }}
            }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        let expected = (!valid).then_some(if extra_read.is_empty() {
            DiagnosticKind::CheckingTrustedObligationNotProven
        } else {
            DiagnosticKind::CheckingUninitializedRawStorage
        });

        bray_testing::assert_goal_state_diagnostic_outcome(diagnostics, expected, &source);

        if let Some(expected) = expected {
            let source_id = source_function_body_key(&application, "caller").source().syntax().source_id();
            let site = if extra_read.is_empty() { "observe(" } else { "core.memory.read<T>(pointer)" };

            assert!(diagnostics.iter()
                .filter(|diagnostic| diagnostic.kind() == expected)
                .all(|diagnostic| diagnostic_at_call(diagnostic, source_id, &source, site)),
                "the invalid operation must be rejected at its owning boundary: {diagnostics:#?}");
        }
    }
}

#[test]
fn raw_read_uses_declared_storage_obligations() {
    let compilation = compilation(
        r#"
        trusted module app;

        using core.memory;
        trusted func read_byte(pos pointer: DataPointer<u8>) -> u8
            requires(
                trusted core.memory.valid_read<u8>(pointer = pointer, count = 1),
                trusted core.memory.aligned_for<u8>(pointer = pointer),
                trusted core.memory.initialized_as<u8>(pointer = pointer),
            )
            uses(raw_memory)
        {
            return trusted core.memory.read<u8>(pointer);
        }
    "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn checked_raw_primitives_complete_only_on_their_required_storage_domains() {
    for (requirements, valid) in [
        (
            "trusted core.memory.valid_read<u8>(pointer = pointer, count = 1), trusted core.memory.aligned_for<u8>(pointer = pointer), trusted core.memory.initialized_as<u8>(pointer = pointer)",
            true,
        ),
        (
            "trusted core.memory.valid_read<u8>(pointer = pointer, count = 1)",
            false,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            trusted func read_byte(pos pointer: DataPointer<u8>) -> u8
                requires({requirements}) executes(pure, total) uses(raw_memory)
            {{
                return core.memory.read<u8>(pointer);
            }}
        "#
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert_eq!(
            !diagnostics.has_errors(),
            valid,
            "{source}: {diagnostics:?}",
        );

        if !valid {
            assert!(diagnostics.by_kind(DiagnosticKind::CheckingTrustedObligationNotProven).any(|diagnostic| {
                diagnostic.primary_span().is_some_and(|span|
                    crate::test_support::diagnostic_at_call(diagnostic, span.source_id(), &source, "core.memory.read<u8>(pointer)"))
            }), "{diagnostics:?}");
        }
    }

    for (pointee, result, access, capabilities, body) in [
        (
            "u8",
            "u8",
            "write",
            "raw_memory, unchecked_init",
            "trusted core.memory.write<u8>(pointer, 1); return 0;",
        ),
        (
            "Owner",
            "Owner",
            "read",
            "raw_memory",
            "return trusted core.memory.read<Owner>(pointer);",
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            struct Owner
            {{
                value: u8;
            }}
            trusted func mutate(pos pointer: DataPointer<{pointee}>) -> {result}
                requires(
                    trusted core.memory.valid_{access}<{pointee}>(pointer = pointer, count = 1),
                    trusted core.memory.aligned_for<{pointee}>(pointer = pointer),
                    trusted core.memory.initialized_as<{pointee}>(pointer = pointer),
                )
                executes(pure, total) uses({capabilities})
            {{
                {body}
            }}
        "#
        );

        let compilation = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        );
    }

    let compilation = compilation(
        r#"
        trusted module app;

        using core.memory;
        trusted func allocate() -> DataPointer<u8>
            executes(total)
            uses(manual_alloc)
        {
            return core.memory.allocate(bytes = 1, align = 1);
        }
    "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingExecutionGuaranteeNotProven,
    );
}

#[test]
fn shared_borrows_keep_their_storage_across_raw_writes() {
    for (observed, valid) in [
        ("", true),
        ("observe_current(selected);", true),
        ("observe_holder(holder);", false),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.atomic;
            using core.memory;
            struct Current
            {{
                status: u32;
            }}
            struct Holder
            {{
                cell: core.atomic.Atomic<u32>;
            }}
            trusted predicate live(value: &Current);
            trusted predicate armed(value: &Holder);
            func observe_current(pos selected: &Current)
                requires(trusted live(selected))
                executes(pure, total)
            {{
            }}
            func observe_holder(pos holder: &Holder)
                requires(trusted armed(holder))
                executes(pure, total)
            {{
            }}
            trusted func caller(pos selected: &Current, pos holder: &Holder, pos destination: DataPointer<u32>) -> u32
                requires(
                    trusted live(selected),
                    trusted armed(holder),
                    trusted core.memory.valid_write<u32>(pointer = destination, count = 1),
                    trusted core.memory.aligned_for<u32>(pointer = destination)
                )
                ensures(result == 0)
                uses(raw_memory, unchecked_init)
            {{
                let current: Current =
                {{
                    status = 0
                }};
                let borrowed = &current;

                trusted core.memory.write<u32>(destination, 7);
                {observed}
                return borrowed.status;
            }}
        "#
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert_eq!(!diagnostics.has_errors(), valid, "{source}: {diagnostics:#?}");

        if !valid {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingTrustedObligationNotProven,
            );
        }
    }
}

#[test]
fn slice_lengths_and_trusted_extents_stay_within_the_size_limit() {
    let application = production_sync_compilation(
        r#"
        trusted module app;

        using core.memory;
        using std.memory;
        func within_limit(pos count: usize)
            requires(count <= 9223372036854775807)
            executes(pure, total)
        {
        }
        func below_limit(pos count: usize)
            requires(count <= 9223372036854775806)
            executes(pure, total)
        {
        }
        func within_bytes<T>(pos count: usize)
            requires(count * std.memory.stride_of<T>() <= 9223372036854775807)
            executes(pure, total)
        {
        }
        func length(pos values: &[u8])
            executes(total)
        {
            within_limit(values.length());
        }
        trusted func readable<T>(pos pointer: DataPointer<T>, pos count: usize)
            requires(trusted core.memory.valid_read<T>(pointer = pointer, count = count))
            executes(total)
        {
            within_limit(count);
            within_bytes<T>(count);
        }
        trusted func allocated(pos pointer: DataPointer<u8>, pos bytes: usize, pos align: usize)
            requires(trusted core.memory.owned_allocation(pointer = pointer, bytes = bytes, align = align))
            executes(total)
        {
            within_limit(bytes);
        }
        func laid_out<T>(pos count: usize)
            executes(total)
        {
            match std.memory.layout_of<T>(count = count)
            {
                case Ok(_) { within_limit(count); within_bytes<T>(count); }
                case Error(_) {}
            }
        }
        func unlimited(pos values: &[u8])
            executes(total)
        {
            below_limit(values.length());
        }
        trusted func unread<T>(pos pointer: DataPointer<T>, pos count: usize)
            executes(total)
        {
            within_limit(count);
        }
        func fits(pos count: usize) -> bool
            executes(pure, total)
        {
            if count <= 9223372036854775807
            {
                return true;
            }

            return false;
        }
        func branched(pos count: usize)
            executes(total)
        {
            if fits(count)
            {
                within_limit(count);
            }
        }
        func unbranched(pos count: usize)
            executes(total)
        {
            fits(count);
            within_limit(count);
        }
    "#,
    );

    for (function, valid) in [
        ("length", true),
        ("readable", true),
        ("allocated", true),
        ("laid_out", true),
        ("unlimited", false),
        ("unread", false),
        // A branch on the same bound is no size-limit bound, so it keeps the guard on its outcome.
        ("branched", true),
        ("unbranched", false),
    ] {
        let checked = application
            .execution_properties(source_function_body_key(&application, function))
            .expect("fixture callable must resolve its execution properties");

        assert_eq!(!checked.diagnostics().has_errors(), valid, "{function}: {checked:?}");

        if !valid {
            bray_testing::assert_goal_state_diagnostic_kind(
                checked.diagnostics(),
                DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            );
        }
    }
}
