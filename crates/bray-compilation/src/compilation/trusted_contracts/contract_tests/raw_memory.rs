use super::fixtures::{assert_lowers_without_errors, diagnostic_at_call, production_sync_compilation};
use crate::test_support::CLEANUP_TAKEOVER_SOURCE;
use crate::test_support::{FixtureCases, compilation, source_function_body_key};
use bray_diagnostics::DiagnosticKind;

#[test]
fn copied_addresses_keep_value_dependencies_without_the_container_loan() {
    for (mutation, valid) in [("", true), ("source = 1;", false)] {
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
                borrows(owner.pointer)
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

        let checked = crate::test_support::source_function_lowering(&application, "caller");

        // The copied address still depends on `source`, but not on the borrow of the reference that it was copied from.
        bray_testing::assert_goal_state_diagnostic_outcome(
            checked.diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingConflictingBorrow),
            &source,
        );
    }
}

#[test]
fn raw_entry_addresses_do_not_replace_borrowed_owners_at_completion() {
    let cases = [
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
    ];

    let sources = cases.map(|(body, _)| {
        format!(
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
                        trusted core.memory.shared_alias_valid<Owner>(pointer = address, count = 1),
                        trusted core.memory.epoch_current<Owner>(pointer = address, count = 1),
                        trusted core.memory.synchronized_access<Owner>(pointer = address, count = 1),
                        trusted core.memory.movement_stable<Owner>(pointer = address, count = 1),
                        trusted core.memory.finalization_pending<Owner>(pointer = address, count = 1)
                    )
                    executes(pure, total) {{}};
                trusted permit(address);
                return trusted &address.*;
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
                        trusted core.memory.exclusive_alias_valid<Owner>(pointer = address, count = 1),
                        trusted core.memory.epoch_current<Owner>(pointer = address, count = 1),
                        trusted core.memory.synchronized_access<Owner>(pointer = address, count = 1),
                        trusted core.memory.movement_stable<Owner>(pointer = address, count = 1),
                        trusted core.memory.finalization_pending<Owner>(pointer = address, count = 1)
                    )
                    executes(pure, total) {{}};
                trusted permit(address);
                let borrowed = trusted &mut address.*;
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
        )
    });

    let fixture = FixtureCases::new(&production_sync_compilation("module app;"), sources);

    for (case, (_, valid)) in cases.into_iter().enumerate() {
        let checked = fixture.function_lowering(case, "caller");

        bray_testing::assert_error_free(checked.diagnostics(), valid, fixture.source(case));
    }
}

#[test]
fn typed_raw_transfers_keep_shared_borrowed_owners_but_not_their_pointees() {
    // Storage behind a borrow needs a value again after one moved out.
    const TRANSFER: &str = "let taken = trusted core.memory.read<$POINTEE>(address);
    trusted core.memory.write<$POINTEE>(address, taken);";

    for (field, valid) in [("u64", true), ("DataPointer<u8>", false)] {
        for (pointee, operation) in [
            ("Owner", TRANSFER),
            ("Other", TRANSFER),
            ("Containing", TRANSFER),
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
    return trusted native_pointer(core.memory.address_of<Owner>(owner));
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
    trusted observe(owner);
}
"#
            .replace(
                "$CAPABILITIES",
                if operation.contains(".write<") {
                    "raw_memory, unchecked_init"
                } else {
                    "raw_memory"
                },
            )
            .replace("$FIELD", field)
            .replace("$OPERATION", operation)
            .replace("$POINTEE", pointee);

            let application = super::fixtures::foreign_compilation(&source);
            let diagnostics = application.check_diagnostics();

            bray_testing::assert_error_free(diagnostics, valid, &source);
        }
    }
}

#[test]
fn raw_write_admission_keeps_a_permit_that_names_only_the_pointer() {
    // The permit names only the pointer, so moving the state that it borrowed keeps it.
    for storage in [
        "trusted kept<State>(state)",
        "{ _ = trusted kept<State>(state); yield core.memory.uninit<State>(); }",
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
{CLEANUP_TAKEOVER_SOURCE}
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

        let lowered = crate::test_support::source_function_lowering(&application, "probe");

        let diagnostics = lowered.diagnostics();

        bray_testing::assert_error_free(diagnostics, true, &source);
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
                trusted observe(&access.lease);
                let pointer = core.memory.address_of_mut<{ty}>(&mut access.{field});
                let alias = pointer;
                trusted core.memory.write<{ty}>(alias, {value});
                trusted observe(&access.lease);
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

#[test]
fn raw_retirement_keeps_owned_and_shared_borrowed_storage() {
    for (parameter, observed, operation, capabilities, expected) in [
        ("Owner", "&owner", "", "manual_alloc", None),
        ("&Owner", "&owner.*", "", "manual_alloc", None),
        (
            "Owner",
            "&owner",
            "_ = trusted core.memory.read<u8>(owner.pointer);",
            "manual_alloc, raw_memory",
            Some(DiagnosticKind::CheckingTrustedObligationNotProven),
        ),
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
                    executes(total)
                {
                }
            }

            func observe(pos owner: &Owner)
                requires(trusted live(&owner.marker))
                executes(pure, total)
            {
            }

            trusted func probe(pos owner: PARAMETER, pos allocation: DataPointer<u8>)
                requires(
                    trusted live(&owner.marker),
                    trusted core.memory.owned_allocation(pointer = allocation, bytes = 1, align = 1),
                    trusted core.memory.cleanup_resolved(pointer = allocation, count = 1),
                    trusted core.memory.valid_read<u8>(pointer = owner.pointer, count = 1),
                    trusted core.memory.aligned_for<u8>(pointer = owner.pointer),
                    trusted core.memory.initialized_as<u8>(pointer = owner.pointer)
                )
                ensures(
                    !trusted core.memory.owned_allocation(pointer = allocation, bytes = 1, align = 1),
                    !trusted core.memory.cleanup_resolved(pointer = allocation, count = 1),
                    trusted core.memory.valid_read<u8>(pointer = owner.pointer, count = 1),
                    trusted core.memory.initialized_as<u8>(pointer = owner.pointer),
                )
                uses(CAPABILITIES)
            {
                trusted core.memory.deallocate(allocation, bytes = 1, align = 1);
                READ_POINTEE
                observe(OBSERVED);
            }
        "#
        .replace("PARAMETER", parameter)
        .replace("OBSERVED", observed)
        .replace("READ_POINTEE", operation)
        .replace("CAPABILITIES", capabilities);

        let application = compilation(&source);

        let checked = crate::test_support::source_function_lowering(&application, "probe");

        assert_eq!(
            !checked.diagnostics().has_errors(),
            expected.is_none(),
            "{parameter}, {operation}: {:?}",
            checked.diagnostics()
        );

        if let Some(expected) = expected {
            bray_testing::assert_goal_state_diagnostic_kind(checked.diagnostics(), expected);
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
            ensures(
                trusted core.memory.owned_allocation(
                    pointer = result.pointer,
                    bytes = 1,
                    align = 1
                ),
                !trusted core.memory.initialized_as<Value>(pointer = pointer),
            )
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
            ensures(
                !trusted core.memory.owned_allocation(
                    pointer = core.memory.byte_address<Value>(pointer),
                    bytes = 1,
                    align = 1
                ),
                !trusted core.memory.valid_read<Value>(pointer = pointer, count = 1),
                !trusted core.memory.valid_write<Value>(pointer = pointer, count = 1),
            )
            uses(raw_memory, unchecked_init)
        {
            trusted core.memory.write<Value>(pointer, { payload = 1 });
            _ = trusted take(pointer);
        }
    "#;

    let application = compilation(source);

    assert_lowers_without_errors(&application, "probe");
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

    assert_lowers_without_errors(&application, "probe");
}

#[test]
fn raw_extraction_moves_the_value_out_of_its_storage() {
    for (extra_read, use_owner, valid) in [
        ("", "touch(complete.pointer);", true),
        ("_ = trusted core.memory.read<T>(pointer);", "touch(complete.pointer);", false),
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

            trusted func exchange<T>(pos storage: &mut T, pos value: T) -> T
                uses(raw_memory, unchecked_init)
                with(disposable<T>())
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

        let expected = (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven);

        bray_testing::assert_goal_state_diagnostic_outcome(diagnostics, expected, &source);

        if let Some(expected) = expected {
            let source_id = source_function_body_key(&application, "caller").source().source_id();

            let site = "core.memory.read<T>(pointer)";

            assert!(
                diagnostics
                    .iter()
                    .filter(|diagnostic| diagnostic.kind() == expected)
                    .all(|diagnostic| diagnostic_at_call(&application, diagnostic, source_id, &source, site)),
                "the invalid operation must be rejected at its owning boundary: {diagnostics:#?}"
            );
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
        ("trusted core.memory.valid_read<u8>(pointer = pointer, count = 1)", false),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            trusted func read_byte(pos pointer: DataPointer<u8>) -> u8
                requires({requirements}) executes(pure, total) uses(raw_memory)
            {{
                return trusted core.memory.read<u8>(pointer);
            }}
        "#
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, &source);

        if !valid {
            assert!(
                diagnostics
                    .by_kind(DiagnosticKind::CheckingTrustedObligationNotProven)
                    .any(|diagnostic| {
                        diagnostic.primary_span().is_some_and(|span| {
                            crate::test_support::diagnostic_at_call(
                                &compilation,
                                diagnostic,
                                span.source_id(),
                                &source,
                                "core.memory.read<u8>(pointer)",
                            )
                        })
                    }),
                "{diagnostics:?}"
            );
        }
    }

    for (pointee, result, access, ended, capabilities, body) in [
        (
            "u8",
            "u8",
            "write",
            "",
            "raw_memory, unchecked_init",
            "trusted core.memory.write<u8>(pointer, 1); return 0;",
        ),
        (
            "Owner",
            "Owner",
            "read",
            "ensures(!trusted core.memory.initialized_as<Owner>(pointer = pointer))",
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
                {ended}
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
            return trusted core.memory.allocate(bytes = 1, align = 1);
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
        ("trusted observe_current(selected);", true),
        ("trusted observe_holder(holder);", false),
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
                ensures(result == 0, trusted armed(holder))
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

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
            &source,
        );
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
            _ = pointer;
            within_limit(count);
            within_bytes<T>(count);
        }
        trusted func aliased<T>(pos pointer: DataPointer<T>, pos count: usize)
            requires(trusted core.memory.shared_alias_valid<T>(pointer = pointer, count = count))
            executes(total)
        {
            _ = pointer;
            within_limit(count);
            within_bytes<T>(count);
        }
        trusted func allocated(pos pointer: DataPointer<u8>, pos bytes: usize, pos align: usize)
            requires(trusted core.memory.owned_allocation(pointer = pointer, bytes = bytes, align = align))
            executes(total)
        {
            _ = (pointer, align);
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
            ensures(!result || count <= 9223372036854775807)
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
        ("aliased", true),
        ("allocated", true),
        ("laid_out", true),
        ("unlimited", false),
        ("unread", false),
        // A branch on the same bound is no size-limit bound, so it keeps the guard on its outcome.
        ("branched", true),
        ("unbranched", false),
    ] {
        let checked = application
            .lowered_unit(source_function_body_key(&application, function))
            .expect("fixture callable must lower");

        assert_eq!(!checked.diagnostics().has_errors(), valid, "{function}: {checked:?}");

        if !valid {
            bray_testing::assert_goal_state_diagnostic_kind(
                checked.diagnostics(),
                DiagnosticKind::CheckingRequirementNotProven,
            );
        }
    }
}
