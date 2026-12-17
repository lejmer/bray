use crate::Compilation;
use crate::test_support::source_function_body_key;

use super::fixtures::{compilation, compilation_from_sources, execution_consumer};

/// Compiles `caller` against the provider's interface, or beside `api` with the package prefix removed.
fn imported_or_source_consumer(provider: &Compilation, api: &str, caller: &str, imported: bool) -> Compilation {
    if imported {
        execution_consumer(provider, caller)
    } else {
        compilation_from_sources([api, &caller.replace("example.package.", "")])
    }
}

#[test]
fn allocation_producers_preserve_freshness_in_source_and_imported_calls() {
    let api = include_str!("../../../execution_guarantees/fixtures/fresh-allocation-returns.bray")
        .replace("trusted module app;", "trusted module api;");

    let provider = compilation(&api);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for imported in [false, true] {
        let prefix = if imported {
            "example.package.api"
        } else {
            "api"
        };

        let caller = r#"
            trusted module app;

            using core.memory;
            using API;

            trusted func probe(pos owner: &mut API.Owner)
                requires(trusted API.live(owner = &owner.marker))
                uses(manual_alloc)
            {
                let pointer = API.forward();

                trusted core.memory.deallocate(pointer, bytes = 8, align = 8);
                API.observe(&owner.*);
            }
        "#
        .replace("API", prefix);

        let consumer = imported_or_source_consumer(&provider, &api, &caller, imported);

        let diagnostics = consumer.check_diagnostics();

        assert!(!diagnostics.has_errors(), "imported={imported}: {diagnostics:#?}");

        let lowered = crate::test_support::source_function_lowering(&consumer, "probe");

        assert!(
            !lowered.diagnostics().has_errors(),
            "imported={imported}: {:?}",
            lowered.diagnostics()
        );
    }
}

#[test]
fn retiring_a_saved_pointer_preserves_the_replacement_in_source_and_imported_calls() {
    let api = r#"
        trusted module api;

        using core.memory;

        struct Slot
        {
            mut pointer: DataPointer<u8>;
        }

        trusted func fresh() -> DataPointer<u8>
            ensures(trusted core.memory.owned_allocation(pointer = result, bytes = 8, align = 8))
            uses(manual_alloc)
        {
            return core.memory.allocate(bytes = 8, align = 8);
        }

        trusted func replace_and_retire(pos original: DataPointer<u8>, pos replacement: DataPointer<u8>) -> Slot
            requires(trusted core.memory.owned_allocation(pointer = original, bytes = 8, align = 8))
            uses(manual_alloc)
        {
            let mut slot: Slot = { pointer = original };
            let saved = slot.pointer;
            slot.pointer = replacement;
            trusted core.memory.deallocate(saved, bytes = 8, align = 8);
            return slot;
        }
    "#;

    let provider = compilation(api);
    let diagnostics = provider.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for imported in [false, true] {
        let prefix = if imported {
            "example.package.api"
        } else {
            "api"
        };

        for repeat in [false, true] {
            let caller = r#"
                trusted module app;

                using core.memory;
                using API;

                trusted func probe()
                    uses(manual_alloc)
                {
                    let original = API.fresh();
                    let replacement = API.fresh();
                    let slot = trusted API.replace_and_retire(original, replacement);
                    trusted core.memory.deallocate(slot.pointer, bytes = 8, align = 8);
                    REPEAT_RETIREMENT
                }
            "#
            .replace("API", prefix)
            .replace(
                "REPEAT_RETIREMENT",
                if repeat {
                    "trusted core.memory.deallocate(original, bytes = 8, align = 8);"
                } else {
                    ""
                },
            );

            let consumer = imported_or_source_consumer(&provider, api, &caller, imported);

            let body = source_function_body_key(&consumer, "probe");

            let lowered = consumer
                .lowered_unit(body.clone())
                .expect("retirement probe is checked for lowering");

            let diagnostics = lowered.diagnostics();

            if repeat {
                let kind = bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven;

                bray_testing::assert_goal_state_diagnostic_kind(diagnostics, kind);

                assert!(
                    diagnostics
                        .iter()
                        .filter(|diagnostic| diagnostic.kind() == kind)
                        .all(|diagnostic| {
                            crate::test_support::diagnostic_at_call(
                                diagnostic,
                                body.source().syntax().source_id(),
                                &caller,
                                "core.memory.deallocate(original",
                            )
                        }),
                    "imported={imported}: {diagnostics:#?}"
                );
            } else {
                assert!(
                    !diagnostics.has_errors() && lowered.value().is_some(),
                    "imported={imported}: {diagnostics:#?}"
                );
            }
        }
    }
}

#[test]
fn returned_owners_preserve_siblings_of_nested_union_mutations() {
    let api = r#"
        trusted module api;

        struct Marker
        {
        }

        struct Counter
        {
            mut value: u32;
        }

        union Content
        {
            Value(pos mut counter: Counter);
            Empty;
        }

        struct Owner
        {
            marker: Marker;
            mut content: Content;
        }

        trusted predicate live(owner: &Marker);

        func update(pos mut owner: Owner) -> Owner
        {
            match &mut owner.content
            {
                case Content.Value(counter)
                {
                    counter.value = 2;
                }
                case Content.Empty
                {
                }
            };

            return owner;
        }

        func inspect(pos owner: &Owner)
            requires(trusted live(&owner.marker))
        {
        }
    "#;

    let provider = compilation(api);

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    for imported in [false, true] {
        let prefix = if imported {
            "example.package.api"
        } else {
            "api"
        };

        let caller = format!(
            r#"
            module app;

            using {prefix};

            func caller(pos owner: {prefix}.Owner)
                requires(trusted {prefix}.live(&owner.marker))
            {{
                let result = {prefix}.update(owner);

                {prefix}.inspect(&result);
            }}
        "#
        );

        let application = imported_or_source_consumer(&provider, api, &caller, imported);

        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "imported={imported}: {diagnostics:#?}");
    }
}

#[test]
fn owned_match_results_release_the_subject_loan() {
    let api = r#"
        module api;

        using core.memory;

        struct Control
        {
            value: usize;
        }

        struct Slot
        {
            mut control: Uninit<Control>?;
            generation: usize;
        }

        func clear(pos slot: &mut Slot)
        {
            slot.control = none;
        }
    "#;

    let provider = compilation(api);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for imported in [false, true] {
        let prefix = if imported {
            "example.package.api"
        } else {
            "api"
        };

        let caller = r#"
            module app;

            using core.memory;
            using API;

            func take_constructed(pos slot: &mut API.Slot) -> API.Control
            {
                let retired_control = match &mut slot.control
                {
                    case ?storage
                    {
                        yield API.Control
                        {
                            value = 1
                        };
                    }
                    case none
                    {
                        panic("missing control");
                    }
                };

                API.clear(slot);

                return retired_control;
            }

            func take_view(pos slot: &mut API.Slot) -> &Uninit<API.Control>
            {
                let seen = match &slot.control
                {
                    case ?storage
                    {
                        yield &storage;
                    }
                    case none
                    {
                        panic("missing control");
                    }
                };

                API.clear(slot);

                return seen;
            }
        "#
        .replace("API", prefix);

        let consumer = imported_or_source_consumer(&provider, api, &caller, imported);

        for (name, valid) in [("take_view", false), ("take_constructed", true)] {
            let checked = crate::test_support::source_function_lowering(&consumer, name);

            bray_testing::assert_goal_state_diagnostic_outcome(
                checked.diagnostics(),
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow),
                format_args!("{name}, imported={imported}"),
            );
        }
    }
}

#[test]
fn guarded_borrowed_fields_compose_through_construction_and_calls() {
    let api = r#"
        trusted module api;

        struct Marker
        {
        }

        struct Lease
        {
            marker: Marker;
            active: bool;

            trusted destruct()
                requires(trusted live(owner = &self.marker))
            {
            }
        }

        trusted predicate live(owner: &Marker);

        trusted extern func acquire() -> Lease
            ensures(trusted live(owner = &result.marker));

        extern func unproven() -> Lease;

        struct Anchor
        {
            lease: &Lease;
        }

        predicate access(owner: &Anchor) = owner.lease.active && live(owner = &owner.lease.marker);

        trusted func anchor(pos lease: &Lease) -> Anchor
            requires(assert(lease.active), trusted live(owner = &lease.marker))
            ensures(trusted live(owner = &lease.marker), trusted access(owner = &result))
            executes(pure, total)
        {
            return
            {
                lease = lease
            };
        }

        trusted func inspect(pos owner: &mut Anchor)
            requires(trusted access(owner = &owner.*))
            ensures(trusted access(owner = &owner.*))
        {
        }

    "#;

    let provider = compilation(api);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for imported in [false, true] {
        let prefix = if imported {
            "example.package.api"
        } else {
            "api"
        };

        for (producer, guarded, valid) in [
            ("acquire", true, true),
            ("acquire", false, true),
            ("unproven", true, false),
        ] {
            let guard = if guarded {
                r#"
                    if !lease.active
                    {
                        return;
                    }
                "#
            } else {
                ""
            };

            let caller = format!(
                r#"
                module app;

                using {prefix};

                func caller()
                {{
                    let lease = {prefix}.{producer}();
                    {guard}
                    let mut audit_lease_anchor = {prefix}.anchor(&lease);
                    {prefix}.inspect(&mut audit_lease_anchor);
                }}
            "#
            );

            let consumer = imported_or_source_consumer(&provider, api, &caller, imported);

            let checked = crate::test_support::source_function_lowering(&consumer, "caller");

            bray_testing::assert_error_free(
                checked.diagnostics(),
                valid,
                format_args!("imported={imported}, producer={producer}, guarded={guarded}"),
            );

            if !valid {
                assert!(
                    checked
                        .diagnostics()
                        .by_kind(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven)
                        .any(|diagnostic| diagnostic.primary_span().is_some_and(|span| {
                            crate::test_support::diagnostic_at_call(
                                diagnostic,
                                span.source_id(),
                                &caller,
                                "anchor(&lease)",
                            )
                        })),
                    "{:#?}",
                    checked.diagnostics()
                );
            }
        }
    }
}

#[test]
fn observed_nullable_patterns_keep_their_subject_until_scope_exit() {
    let api = r#"
        trusted module api;

        callable Callback = func(pos value: usize) -> usize;

        struct Payload
        {
            value: usize;
            callback: Callback;
        }

        struct Container
        {
            payload: Payload?;
        }

        trusted func select(pos owner: &(Payload?)) -> &(Payload?)
        {
            return owner;
        }

        trusted func container(pos owner: &Container) -> &Container
        {
            return owner;
        }
    "#;

    let provider = compilation(api);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for imported in [false, true] {
        let prefix = if imported {
            "example.package.api"
        } else {
            "api"
        };

        let caller = format!(
            r#"
            module app;

            using {prefix};

            func project(pos owner: &({prefix}.Payload?)) -> usize
            {{
                if let ?binding = {prefix}.select(owner)
                {{
                    if binding.value != 0 && binding.value != 42
                    {{
                        return binding.callback(binding.value);
                    }}

                    return binding.callback(binding.value);
                }}

                return 0;
            }}

            func nested(pos owner: &{prefix}.Container) -> usize
            {{
                if let ?binding = ({prefix}.container(owner)).payload
                {{
                    if binding.value != 0 && binding.value != 42
                    {{
                        return binding.callback(binding.value);
                    }}

                    return binding.callback(binding.value);
                }}

                return 0;
            }}

            func escaping(pos callback: {prefix}.Callback) -> (&{prefix}.Payload)?
            {{
                let owner: {prefix}.Payload? =
                {{
                    value = 42,
                    callback = callback
                }};

                if let ?binding = {prefix}.select(&owner)
                {{
                    return &binding;
                }}

                return none;
            }}
        "#
        );

        let consumer = imported_or_source_consumer(&provider, api, &caller, imported);

        for name in ["project", "nested", "escaping"] {
            let checked = crate::test_support::source_function_lowering(&consumer, name);

            if name == "escaping" {
                bray_testing::assert_goal_state_diagnostic_kind(
                    checked.diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
                );
            } else {
                assert!(
                    !checked.diagnostics().has_errors(),
                    "{name}, imported={imported}: {:?}",
                    checked.diagnostics()
                );
            }
        }
    }
}

#[test]
fn borrowed_call_projections_outlive_their_retired_descriptors() {
    let api = r#"
        trusted module api;

        using core.memory;

        struct Marker
        {
        }

        struct Payload
        {
            marker: Marker;
        }

        struct Owner
        {
            pointer: DataPointer<Payload>;
        }

        trusted predicate held(owner: &Owner);
        trusted predicate live(marker: &Marker);

        trusted func borrow_payload(pos owner: &Owner) -> &Payload
            requires(trusted held(owner = owner))
            ensures(trusted held(owner = owner), trusted live(marker = &result.marker))
            executes(pure, total)
            uses(raw_memory, unchecked_alias)
        {
            let permit = trusted lambda(pos owner: &Owner)
                requires(trusted held(owner = owner))
                ensures(
                    trusted core.memory.valid_read<Payload>(pointer = owner.pointer, count = 1),
                    trusted core.memory.initialized_as<Payload>(pointer = owner.pointer),
                    trusted core.memory.aligned_for<Payload>(pointer = owner.pointer),
                    trusted core.memory.shared_alias_valid<Payload>(pointer = owner.pointer),
                    trusted core.memory.epoch_current<Payload>(pointer = owner.pointer),
                    trusted core.memory.synchronized_access<Payload>(pointer = owner.pointer),
                    trusted core.memory.movement_stable<Payload>(pointer = owner.pointer),
                    trusted core.memory.finalization_pending<Payload>(pointer = owner.pointer)
                )
                executes(pure, total)
            {
            };

            trusted permit(owner);
            return trusted core.memory.borrow_from<Payload, Owner>(owner, owner.pointer);
        }
    "#;

    let provider = compilation(api);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for imported in [false, true] {
        let prefix = if imported {
            "example.package.api"
        } else {
            "api"
        };

        let caller = format!(
            r#"
            module app;

            using {prefix};

            func project(pos owner: &{prefix}.Owner)
                requires(trusted {prefix}.held(owner = owner))
            {{
                let marker = &(trusted {prefix}.borrow_payload(owner)).marker;
                _ = marker;
            }}

            func escaping(pos owner: {prefix}.Owner) -> &{prefix}.Marker
                requires(trusted {prefix}.held(owner = &owner))
            {{
                return &(trusted {prefix}.borrow_payload(&owner)).marker;
            }}
        "#
        );

        let consumer = imported_or_source_consumer(&provider, api, &caller, imported);

        for name in ["project", "escaping"] {
            let checked = crate::test_support::source_function_lowering(&consumer, name);

            if name == "escaping" {
                bray_testing::assert_goal_state_diagnostic_kind(
                    checked.diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
                );
            } else {
                assert!(
                    !checked.diagnostics().has_errors(),
                    "imported={imported}: {:?}",
                    checked.diagnostics()
                );
            }
        }
    }
}

#[test]
fn borrowed_method_receivers_retain_the_returned_referent() {
    let api = r#"
        module api;

        struct Marker
        {
            func guard() -> Guard
            {
                return
                {
                    owner = &self
                };
            }
        }

        struct Guard
        {
            owner: &Marker;

            destruct()
            {
            }
        }

        static ROOT: Marker = Marker
        {
        };

        func owner() -> &Marker
        {
            return &ROOT;
        }

        func identity(pos value: &Marker) -> &Marker
        {
            return value;
        }

        func acquire() -> Guard
        {
            return owner().guard();
        }
    "#;

    let provider = compilation(api);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for imported in [false, true] {
        let prefix = if imported {
            "example.package.api"
        } else {
            "api"
        };

        let caller = format!(
            r#"
            module app;

            using {prefix};

            func global()
            {{
                let guard = {prefix}.acquire();
            }}

            func local()
            {{
                let marker = {prefix}.Marker
                {{
                }};
                let guard = {prefix}.identity(&marker).guard();
            }}

            func escaping() -> {prefix}.Guard
            {{
                let marker = {prefix}.Marker
                {{
                }};

                return {prefix}.identity(&marker).guard();
            }}
        "#
        );

        let consumer = imported_or_source_consumer(&provider, api, &caller, imported);

        for name in ["global", "local", "escaping"] {
            let checked = crate::test_support::source_function_lowering(&consumer, name);

            if name == "escaping" {
                bray_testing::assert_goal_state_diagnostic_kind(
                    checked.diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
                );
            } else {
                assert!(
                    !checked.diagnostics().has_errors(),
                    "{name}, imported={imported}: {:?}",
                    checked.diagnostics()
                );
            }
        }
    }
}

#[test]
fn independent_borrowed_results_do_not_claim_owned_marker_preservation() {
    let api = r#"
        trusted module api;
        using core.memory;
        using core.target;

        struct Marker {}
        struct Holder { marker: &Marker; }
        trusted predicate live(marker: &Marker);

        trusted const func make() -> Marker ensures(trusted live(&result))
        {
            return Marker {};
        }

        static TOKEN: Marker = make();

        func global_reference() -> &Marker ensures(trusted live(result))
        {
            return &TOKEN;
        }

        func input_reference(pos marker: &Marker) -> &Marker
            requires(trusted live(marker))
            ensures(trusted live(result))
        {
            return marker;
        }

        trusted func publish() -> usize uses(intrinsic)
        {
            return core.target.expose_address<Marker>(
                core.memory.address_of<Marker>(&TOKEN)
            );
        }

        trusted func publish_reference(pos marker: &Marker) -> usize uses(intrinsic)
        {
            return core.target.expose_address<Marker>(core.memory.address_of<Marker>(marker));
        }

        func observe(pos marker: &Marker)
            requires(trusted live(marker)) executes(pure, total)
        {}
    "#;

    let provider = compilation(api);
    let diagnostics = provider.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for imported in [false, true] {
        for owned in [false, true] {
            for (opaque, loan) in [
                (false, ""),
                (true, ""),
                (false, "slot"),
                (true, "slot"),
                (false, "referent"),
                (true, "referent"),
                (false, "carrier"),
                (true, "carrier"),
            ] {
                let prefix = if imported {
                    "example.package.api"
                } else {
                    "api"
                };

                let reference = if owned {
                    format!("{prefix}.input_reference(&owner)")
                } else {
                    format!("{prefix}.global_reference()")
                };

                let source = format!(
                    r#"
                    module app;
                    using {prefix};
                    extern func opaque();

                    func caller()
                    {{
                        let owner = {prefix}.make();
                        let reference = {reference};
                        {hold}
                        _ = {prefix}.publish();
                        {effect}
                        {prefix}.observe({observed});
                        {release}
                    }}
                    "#,
                    effect = if opaque {
                        "opaque();"
                    } else {
                        ""
                    },
                    observed = if loan == "carrier" {
                        "holder.marker"
                    } else {
                        "reference"
                    },
                    hold = match loan {
                        "carrier" => format!("let holder: {prefix}.Holder = {{ marker = reference }};"),
                        "slot" => format!("let loan: &&{prefix}.Marker = &reference;"),
                        "referent" => format!("let loan: &{prefix}.Marker = &reference.*;"),
                        _ => String::new(),
                    },
                    release = if loan.is_empty() || loan == "carrier" {
                        ""
                    } else {
                        "_ = loan;"
                    },
                );

                let application = imported_or_source_consumer(&provider, api, &source, imported);

                let diagnostics = application.check_diagnostics();

                assert!(
                    !diagnostics.has_errors(),
                    "imported={imported}, owned={owned}, opaque={opaque}, loan={loan}: {diagnostics:#?}"
                );
            }
        }
    }

    for imported in [false, true] {
        for published in [false, true] {
            let prefix = if imported {
                "example.package.api"
            } else {
                "api"
            };

            let source = format!(
                r#"
                module app;
                using {prefix};
                extern func opaque();

                func caller(pos holder: &{prefix}.Holder)
                    requires(trusted {prefix}.live(holder.marker))
                {{
                    {publication}
                    opaque();
                    {prefix}.observe(holder.marker);
                }}
            "#,
                publication = if published {
                    format!("_ = {prefix}.publish_reference(holder.marker);")
                } else {
                    String::new()
                }
            );

            let application = imported_or_source_consumer(&provider, api, &source, imported);

            let diagnostics = application.check_diagnostics();

            assert!(
                !diagnostics.has_errors(),
                "imported={imported}, published={published}: {diagnostics:#?}"
            );
        }
    }
}

#[test]
fn imported_static_publication_keeps_what_is_known_about_statics() {
    for directive in ["", "@thread_local"] {
        for address in ["&TOKEN<N>", "&owner.marker"] {
            let provider = compilation(&format!(
                r#"
                trusted module api;
                using core.memory;
                using core.target;

                struct Marker {{}}
                struct Owner {{ marker: Marker; }}
                trusted predicate live(marker: &Marker);

                trusted const func make_marker() -> Marker
                    ensures(trusted live(&result))
                {{
                    return Marker {{}};
                }}

                trusted func create() -> Owner
                    ensures(trusted live(&result.marker))
                {{
                    return {{ marker = Marker {{}} }};
                }}

                {directive} static TOKEN<const N: u32>: Marker = make_marker();
                {directive} static OTHER: Marker = make_marker();

                trusted func publish<const N: u32>(pos owner: &Owner) -> usize uses(intrinsic)
                {{
                    return core.target.expose_address<Marker>(
                        core.memory.address_of<Marker>({address})
                    );
                }}

                trusted func relay<const N: u32>(pos owner: &Owner) -> usize
                {{
                    return publish<N>(owner);
                }}

                trusted func observe(pos marker: &Marker)
                    requires(trusted live(marker)) executes(pure, total)
                {{}}
                "#,
            ));

            for observed in ["TOKEN<1>", "TOKEN<2>", "OTHER"] {
                let consumer = execution_consumer(
                    &provider,
                    &format!(
                        r#"
                        module app;
                        using example.package.api;
                        extern func opaque();

                        func caller()
                        {{
                            example.package.api.observe(&example.package.api.TOKEN<1>);
                            example.package.api.observe(&example.package.api.TOKEN<2>);
                            example.package.api.observe(&example.package.api.OTHER);
                            let owner = example.package.api.create();
                            _ = example.package.api.relay<1>(&owner);
                            opaque();
                            example.package.api.observe(&example.package.api.{observed});
                        }}
                        "#,
                    ),
                );

                let diagnostics = consumer.check_diagnostics();

                // Nothing may write through an address that comes from a shared borrow.
                assert!(
                    !diagnostics.has_errors(),
                    "{directive}, {address}, {observed}: {diagnostics:#?}"
                );
            }
        }
    }
}

#[test]
fn accepts_returning_a_borrow_of_an_imported_static_field() {
    for (directive, exact_thread) in [("", false), ("@thread_local", true)] {
        let provider = compilation(&format!(
            r#"
            module api;
            struct Cell {{ value: u32; }}
            {directive} static STATE: Cell = {{ value = 7 }};
            func borrow(pos unrelated: &u32) -> &Cell {{ return &STATE; }}
            func forward(pos unrelated: &u32) -> &Cell {{ return borrow(unrelated); }}
        "#
        ));

        let consumer = execution_consumer(
            &provider,
            r#"
            module app;
            using example.package.api;
            func caller(pos unrelated: &u32) -> &u32 {
                return &example.package.api.forward(unrelated).value;
            }
        "#,
        );

        let diagnostics = consumer.check_diagnostics();

        assert!(!diagnostics.has_errors(), "exact_thread={exact_thread}: {diagnostics:#?}");
    }
}

#[test]
fn callers_keep_facts_about_storage_an_imported_call_does_not_write() {
    let provider = compilation(
        r#"
        module api;

        struct Cell
        {
            mut value: bool;
            mut visits: u32;
        }

        func same<T>(pos value: &T) -> &T
        {
            return value;
        }

        func rewrite(pos cell: &mut Cell)
        {
            cell.value = false;
        }

        func lend(pos cells: &mut [Cell], pos index: usize)
            requires(index < cells.length())
        {
            let entry = &mut cells[index];
            _ = entry.value;
        }

        func rewrite_at(pos cells: &mut [Cell], pos index: usize)
            requires(index < cells.length())
        {
            let entry = &mut cells[index];

            entry.value = false;
        }

        func choose(pos left: &mut Cell, pos right: &mut Cell, pos first: bool) -> &mut Cell
        {
            return if first
            {
                yield left;
            }
            else
            {
                yield right;
            };
        }

        func rewrite_choice(pos left: &mut Cell, pos right: &mut Cell, pos first: bool)
        {
            let selected = choose(left, right, first);

            let before = selected.value;

            selected.visits = 1;
            assert(selected.value == before);

            selected.value = false;
        }

        func rewrite_joined(pos left: &mut Cell, pos right: &mut Cell, pos first: bool)
        {
            let selected = if first
            {
                yield left;
            }
            else
            {
                yield right;
            };

            let before = selected.value;

            selected.visits = 1;
            assert(selected.value == before);

            selected.value = false;
        }
    "#,
    );

    for body in [
        r#"
            func caller(pos cell: &example.package.api.Cell) -> &example.package.api.Cell
            {
                return example.package.api.same(cell);
            }
            "#,
        r#"
            func caller(pos cell: &mut example.package.api.Cell)
            {
                example.package.api.rewrite(cell);
            }
            "#,
        r#"
            func caller(pos cells: &mut [example.package.api.Cell])
                requires(cells.length() > 0)
            {
                example.package.api.lend(cells, 0);
            }
            "#,
        r#"
            func caller(pos cells: &mut [example.package.api.Cell])
                requires(cells.length() > 0)
            {
                example.package.api.rewrite_at(cells, 0);
            }
            "#,
    ] {
        let source = format!(
            r#"
            module app;

            using example.package.api;

            {body}
            "#
        );

        let consumer = execution_consumer(&provider, &source);

        let diagnostics = consumer.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{body}: {diagnostics:#?}");
    }

    for function in ["rewrite_choice", "rewrite_joined"] {
        for (subject, valid) in [("stable", true), ("left", false), ("right", false)] {
            let caller = format!(
                r#"
                module app;

                using example.package.api;

                func caller(
                    pos left: &mut example.package.api.Cell,
                    pos right: &mut example.package.api.Cell,
                    pos stable: &example.package.api.Cell,
                    pos first: bool
                )
                    requires({subject}.value)
                    ensures({subject}.value)
                {{
                    example.package.api.{function}(left, right, first);
                }}
            "#
            );

            let consumer = execution_consumer(&provider, &caller);

            bray_testing::assert_goal_state_diagnostic_outcome(
                consumer.check_diagnostics(),
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingPostconditionNotProven),
                &caller,
            );
        }
    }
}

#[test]
fn returned_values_preserve_imported_generic_dependencies() {
    let provider = compilation(
        r#"
            module api;

            func same<T>(pos value: &T) -> &T
            {
                return value;
            }
        "#,
    );

    for (body, valid) in [
        (
            r#"
                func caller(pos value: &bool) -> &bool
                {
                    return example.package.api.same(value);
                }
            "#,
            true,
        ),
        (
            r#"
                func caller() -> &bool
                {
                    let value: bool = true;

                    return example.package.api.same(&value);
                }
            "#,
            false,
        ),
    ] {
        let source = format!(
            r#"
                module app;

                using example.package.api.same;

                {body}
            "#
        );

        let consumer = execution_consumer(&provider, &source);

        let flow = crate::test_support::source_function_lowering(&consumer, "caller");

        if valid {
            assert!(!flow.diagnostics().has_errors(), "{:?}", flow.diagnostics());
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                flow.diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
            );
        }
    }
}

#[test]
fn returned_assignments_and_errors_survive_interfaces() {
    let provider = compilation(
        r#"
            module api;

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

            struct OptionalHolder
            {
                value: (&bool)?;
            }

            func wrap(pos value: &bool) -> OptionalHolder
            {
                return { value = value };
            }

            func forward(pos input: Result<bool, &bool>) -> Result<bool, &bool>
            {
                let value = try input;

                return Ok(value);
            }
        "#,
    );

    for (result, call) in [
        ("example.package.api.Holder", "example.package.api.replace(caller, argument)"),
        ("example.package.api.OptionalHolder", "example.package.api.wrap(argument)"),
        ("Result<bool, &bool>", "example.package.api.forward(Error(argument))"),
    ] {
        for (argument, valid) in [("caller", true), ("&local", false)] {
            let call = call.replace("argument", argument);

            let source = format!(
                r#"
                    module app;

                    using example.package.api;

                    func caller(pos caller: &bool) -> {result}
                    {{
                        let local: bool = true;

                        return {call};
                    }}
                "#
            );

            let consumer = execution_consumer(&provider, &source);

            let flow = crate::test_support::source_function_lowering(&consumer, "caller");

            if valid {
                assert!(consumer.check_diagnostics().is_empty(), "{:?}", consumer.check_diagnostics());
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    flow.diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
                );
            }
        }
    }
}

#[test]
fn returned_borrow_alias_assignments_survive_interfaces() {
    let provider = compilation(
        r#"
            module api;

            func same<T>(pos value: &mut T) -> &mut T
            {
                return value;
            }
        "#,
    );

    for (argument, valid) in [("caller", true), ("&local", false)] {
        let source = format!(
            r#"
                module app;

                using example.package.api;

                struct Holder
                {{
                    mut value: &bool;
                }}

                func replace(pos mut result: Holder, pos second: &bool) -> Holder
                {{
                    let owner = example.package.api.same(&mut result);
                    owner.value = second;

                    return result;
                }}

                func caller(pos caller: &bool) -> Holder
                {{
                    let local: bool = true;

                    return replace(Holder {{ value = caller }}, {argument});
                }}
            "#
        );

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
            );
        }
    }
}

#[test]
fn implicit_call_reborrows_preserve_source_and_imported_parameter_modes() {
    let declaration = r#"
func touch<T>(pos value: &mut T)
{
}

func take<T>(pos value: T)
    with(disposable<T>())
{
}

func same(pos value: &mut bool) -> &mut bool
{
    return value;
}
"#;

    let provider = compilation(&format!("module api;\n{declaration}"));

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let moved = bray_diagnostics::DiagnosticKind::CheckingUseOfMovedStorage;
    let conflict = bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow;

    for (body, expected) in [
        (
            r#"let local: &mut bool = caller;

    touch(local);
    touch(local);"#,
            None,
        ),
        (
            r#"let local: &mut bool = same(caller);

    touch(local);
    touch(local);"#,
            None,
        ),
        (
            r#"let local: &mut bool = caller;

    take(local);
    touch(local);"#,
            Some(moved),
        ),
        (
            r#"let local: &mut bool = caller;
    let escaped: &mut bool = same(local);

    touch(local);
    touch(escaped);"#,
            Some(conflict),
        ),
    ] {
        let body = format!(
            r#"
func check(pos caller: &mut bool)
{{
    {body}
}}
"#
        );

        let source = compilation(&format!("module app;\n{declaration}\n{body}"));

        let imported_body = body
            .replace("touch(", "example.package.api.touch(")
            .replace("take(", "example.package.api.take(")
            .replace("same(", "example.package.api.same(");

        let imported =
            execution_consumer(&provider, &format!("module app;\nusing example.package.api;\n{imported_body}"));

        for consumer in [&source, &imported] {
            let diagnostics = consumer.check_diagnostics();

            if let Some(expected) = expected {
                bray_testing::assert_goal_state_diagnostic_kind(diagnostics, expected);
            } else {
                assert!(!diagnostics.has_errors(), "{body}: {diagnostics:?}");

                let key = source_function_body_key(consumer, "check");

                let lowered = consumer.lowered_unit(key).expect("source or imported call reborrow lowering");

                assert!(!lowered.diagnostics().has_errors(), "{body}: {:?}", lowered.diagnostics());
            }
        }
    }
}

#[test]
fn returned_values_preserve_default_wrapper_dependencies_in_interfaces() {
    let provider = compilation(
        r#"
            module api;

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
        "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (body, valid) in [
        (
            r#"
                func caller(pos anchor: &bool) -> example.package.api.Holder
                {
                    let transient: bool = true;

                    return example.package.api.choose(&transient, anchor);
                }
            "#,
            true,
        ),
        (
            r#"
                func caller() -> example.package.api.Holder
                {
                    let anchor: bool = true;

                    return example.package.api.choose(&anchor, &anchor);
                }
            "#,
            false,
        ),
    ] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
                    module app;

                    using example.package.api;

                    {body}
                "#
            ),
        );

        let flow = crate::test_support::source_function_lowering(&consumer, "caller");

        if valid {
            assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                flow.diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
            );
        }
    }
}

#[test]
fn imported_generic_projections_reject_returning_a_borrow_of_a_local() {
    for borrow in ["&", "&mut "] {
        let provider = compilation(
            &r#"
                module api;

                        func project<T>(pos value: BORROWbox T) -> BORROWT executes(pure, total)
                        {
                            return match value
                            {
                                case box(inner)
                                {
                                    yield BORROWinner;
                                }
                            };
                        }
            "#
            .replace("BORROW", borrow),
        );

        assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

        let consumer = execution_consumer(
            &provider,
            &r#"
                module app;
                        using example.package.api.project;

                        func root(pos value: BORROWbox bool) -> BORROWbool executes(pure, total)
                        {
                            return example.package.api.project<bool>(value);
                        }
            "#
            .replace("BORROW", borrow),
        );

        assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());

        let escaping = execution_consumer(
            &provider,
            &r#"
                module app;

                using example.package.api.project;

                func root() -> BORROWbool
                {
                    let mut value = box(true);

                    return example.package.api.project<bool>(BORROWvalue);
                }
            "#
            .replace("BORROW", borrow),
        );

        let flow = crate::test_support::source_function_lowering(&escaping, "root");

        bray_testing::assert_goal_state_diagnostic_kind(
            flow.diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
        );
    }
}

#[test]
fn imported_generic_addresses_retain_authority_only_while_the_owner_lives() {
    let provider = compilation(
        r#"
        module api;
        func forward<T>(pos pointer: DataPointer<T>) -> DataPointer<T>
            executes(pure, total)
        { return pointer; }
    "#,
    );

    for (body, valid) in [
        (
            r#"
            let value: u8 = 1;
            let pointer = example.package.api.forward<u8>(core.memory.address_of<u8>(&value));
            return core.memory.read<u8>(pointer);
        "#,
            true,
        ),
        (
            r#"
            let mut pointer = core.memory.null<u8>();
            {
                let value: u8 = 1;
                pointer = example.package.api.forward<u8>(core.memory.address_of<u8>(&value));
            };
            return core.memory.read<u8>(pointer);
        "#,
            false,
        ),
    ] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
            trusted module app;

            using core.memory;
            using example.package.api;

            trusted func caller() -> u8 uses(raw_memory) {{ {body} }}
        "#
            ),
        );

        let diagnostics = consumer.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            body,
        );
    }
}

#[test]
fn imported_reference_replacements_reject_borrows_of_locals() {
    let provider = compilation(
        r#"
        module api;
        struct Holder<T> { mut reference: &T; }
        func replace<T>(pos target: &mut Holder<T>, pos input: &T) { target.reference = input; }
        func forward<T>(pos first: &T, pos second: &T) -> Holder<T> {
            let mut result: Holder<T> = { reference = first };
            replace(&mut result, second);
            return result;
        }
        func choose<T>(pos first: &T, pos second: &T, pos select: bool) -> Holder<T> {
            let mut result: Holder<T> = { reference = first };
            if select { replace(&mut result, second); }
            return result;
        }
        func set_choice<T>(pos target: &mut Holder<T>, pos first: &T, pos second: &T, pos select: bool) {
            if select { target.reference = first; }
            else { target.reference = second; }
        }
        func forward_choice<T>(pos first: &T, pos second: &T, pos select: bool) -> Holder<T> {
            let mut result: Holder<T> = { reference = first };
            set_choice(&mut result, first, second, select);
            return result;
        }
    "#,
    );

    let consumer = execution_consumer(
        &provider,
        r#"
        module app;
        using example.package.api;
        func caller(pos first: &bool, pos second: &bool) -> example.package.api.Holder<bool> {
            let mut result: example.package.api.Holder<bool> = { reference = first };
            example.package.api.replace(&mut result, second);
            return result;
        }
    "#,
    );

    let diagnostics = consumer.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    let escaping = execution_consumer(
        &provider,
        r#"
        module app;
        using example.package.api;
        func bad(pos caller: &bool) -> example.package.api.Holder<bool> {
            let local = true;
            return example.package.api.forward(caller, &local);
        }
    "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        escaping.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
    );

    for function in ["choose", "forward_choice"] {
        let caller = format!(
            r#"
            module app;
            using example.package.api;
            func bad(pos caller: &bool, pos select: bool) -> example.package.api.Holder<bool> {{
                let local = true;
                return example.package.api.{function}(caller, &local, select);
            }}
        "#
        );

        let escaping = execution_consumer(&provider, &caller);

        bray_testing::assert_goal_state_diagnostic_kind(
            escaping.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
        );
    }
}

#[test]
fn imported_union_payload_dependencies_resolve_at_the_owning_boundary() {
    let provider = compilation(
        r#"
        module api;
        union Choice { Value(pos item: &bool); }
        func get(pos choice: Choice) -> &bool {
            match choice { case .Value(item) { return item; } }
        }
    "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (body, valid) in [
        (
            "func caller(pos value: &bool) -> &bool { return example.package.api.get(example.package.api.Choice.Value(value)); }",
            true,
        ),
        (
            "func caller() -> &bool { let value = true; return example.package.api.get(example.package.api.Choice.Value(&value)); }",
            false,
        ),
    ] {
        let source = format!("module app; using example.package.api.Choice; using example.package.api.get; {body}");

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
            );
        }
    }
}

#[test]
fn generic_owner_forwarding_preserves_only_the_transferred_witness() {
    let forwarding = r#"
        module api;
        extern func fail() -> never;
        struct Box<T> { value: T; }
        struct Cell { mut flag: bool; }
        func scalar(pos value: bool) -> bool { return value; }
        func borrow<T>(pos value: &T) -> &T { return value; }
        func changed(pos value: Cell) -> Cell {
            let mut owner = value;
            owner.flag = false;
            return owner;
        }
        func identity<T>(pos value: T) -> T { return value; }
        func unwrap<T>(pos value: Box<T>) -> T { return value.value; }
        func present<T>(pos value: T?) -> T {
            match consume value {
                case ?item { return item; }
                case none { panic("absent"); }
            }
        }
        func success<T>(pos value: Result<T, bool>) -> T {
            match consume value {
                case Ok(item) { return item; }
                case Error(_) { fail(); }
            }
        }
        func choose<T>(pos first: T, pos second: T, pos choice: bool) -> T with(disposable<T>()) {
            if choice { return first; }
            return second;
        }
    "#;

    let provider = compilation(forwarding);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (body, failure) in [
        ("let owner = api.identity<Owner>(create()); observe(&owner);", None),
        (
            "let owner = api.identity<Owner>(api.identity<Owner>(create())); observe(&owner);",
            None,
        ),
        (
            "let wrapped: api.Box<Owner> = { value = create() }; let owner = api.unwrap<Owner>(wrapped); observe(&owner);",
            None,
        ),
        ("let owner = api.present<Owner>(create()); observe(&owner);", None),
        (
            "let wrapped: Result<Owner, bool> = Ok(create()); let owner = api.success<Owner>(wrapped); observe(&owner);",
            None,
        ),
        ("let owner = api.success<Owner>(create_result(true)); observe(&owner);", None),
        ("let owner = api.present<Owner>(create_optional(true)); observe(&owner);", None),
        (
            "let owner = api.identity<Owner>(Owner { marker = Marker {} }); observe(&owner);",
            Some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
        ),
        (
            "let owner = create(); let forged = api.identity<Owner>(Owner { marker = owner.marker }); observe(&forged);",
            Some(bray_diagnostics::DiagnosticKind::CheckingTrustedWitnessTransferNotProven),
        ),
        ("let owner = api.unwrap<Owner>(create_box()); observe(&owner);", None),
        (
            "let owner = api.unwrap<Owner>(create_box_carrier()); observe(&owner);",
            Some(bray_diagnostics::DiagnosticKind::CheckingTrustedWitnessTransferNotProven),
        ),
        (
            "let owner = api.choose<Owner>(create(), Owner { marker = Marker {} }, false); observe(&owner);",
            Some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
        ),
    ] {
        let declarations = format!(
            r#"
            trusted module app;
            using api;
            struct Marker {{}}
            struct Owner {{ marker: Marker; destruct() {{}} }}
            trusted predicate live(value: &Marker);
            trusted func create() -> Owner ensures(trusted live(&result.marker)) {{
                return Owner {{ marker = Marker {{}} }};
            }}
            func create_result(pos succeeds: bool) -> Result<Owner, bool>
                ensures(!(result matches Ok(_)) || trusted live(result_marker(&result))) {{
                if succeeds {{ return Ok(create()); }}
                return Error(false);
            }}
            const func result_marker(pos value: &Result<Owner, bool>) -> &Marker
                requires(value matches Ok(_)) executes(pure, total) {{
                match value {{
                    case Ok(owner) {{ return &owner.marker; }}
                    case Error(_) {{ panic("absent"); }}
                }}
            }}
            func create_optional(pos succeeds: bool) -> Owner?
                ensures(!(result matches ?_) || trusted live(optional_marker(&result))) {{
                if succeeds {{ let owner = create(); return owner; }}
                return none;
            }}
            const func optional_marker(pos value: &(Owner?)) -> &Marker
                requires(value matches ?_) executes(pure, total) {{
                match value {{
                    case ?owner {{ return &owner.marker; }}
                    case none {{ panic("absent"); }}
                }}
            }}
            trusted func create_box() -> api.Box<Owner>
                ensures(trusted live(&result.value.marker)) {{
                return {{ value = Owner {{ marker = Marker {{}} }} }};
            }}
            trusted predicate boxed(value: &api.Box<Owner>);
            trusted func create_box_carrier() -> api.Box<Owner>
                ensures(trusted boxed(&result)) {{
                return {{ value = Owner {{ marker = Marker {{}} }} }};
            }}
            func observe(pos value: &Owner)
                requires(trusted live(&value.marker))
                ensures(trusted live(&value.marker)) executes(pure, total) {{}}
            func caller() {{ {body} }}
        "#
        );

        for imported in [false, true] {
            let consumer = if imported {
                execution_consumer(
                    &provider,
                    &declarations
                        .replace("using api;", "using example.package.api;")
                        .replace("api.", "example.package.api."),
                )
            } else {
                compilation_from_sources([forwarding, &declarations])
            };

            let diagnostics = consumer.check_diagnostics();

            if let Some(failure) = failure {
                assert!(diagnostics.has_errors(), "imported={imported}, {body}: {diagnostics:#?}");
                bray_testing::assert_goal_state_diagnostic_kind(diagnostics, failure);
            } else {
                assert!(!diagnostics.has_errors(), "imported={imported}, {body}: {diagnostics:#?}");
            }
        }
    }
}

#[test]
fn imported_task_owners_retain_dependencies_through_cleanup_and_consumption() {
    let provider = compilation(
        r#"
        module api;
        async func work(pos value: &u32)
        {
            if value == 2
            {
                panic("unexpected input");
            }
        }
        func pending(pos value: &u32) -> Future<unit> {
            return work(value);
        }
    "#,
    );

    for (body, valid) in [
        ("let owner = example.package.api.pending(&value).start(); value = 1;", false),
        ("_ = example.package.api.pending(&value).start(); value = 1;", false),
        (
            "let owner = example.package.api.pending(&value).start(); let moved = owner; value = 1;",
            false,
        ),
        (
            "let owner = example.package.api.pending(&value).start(); try await owner.join(); value = 1;",
            true,
        ),
        ("{ let owner = example.package.api.pending(&value).start(); } value = 1;", true),
    ] {
        let source = format!(
            r#"
            module app;
            using example.package.api.pending;
            async func caller() {{
                let mut value: u32 = 0;
                {body}
            }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);

        let checked = crate::test_support::source_function_lowering(&consumer, "caller");

        bray_testing::assert_goal_state_diagnostic_outcome(
            checked.diagnostics(),
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow),
            body,
        );
    }
}

#[test]
fn terminal_destructor_checks_imported_generic_replacement_types() {
    let provider = compilation(
        r#"
        module api;

        func replace<T>(pos destination: &mut T, pos value: T)
            with(disposable<T>())
        {
            destination = value;
        }
        "#,
    );

    let provider_diagnostics = provider.check_diagnostics();

    assert!(!provider_diagnostics.has_errors(), "{provider_diagnostics:?}");

    for (declaration, value, rejected) in [
        ("struct Child { finalize() {} }", "Child {}", true),
        ("struct Child { destruct() {} }", "Child {}", false),
    ] {
        let source = format!(
            r#"
            module app;
            using example.package.api.replace;

            {declaration}

            struct Owner
            {{
                mut child: Child;

                destruct()
                {{
                    example.package.api.replace(&mut self.child, {value});
                }}
            }}
            "#
        );

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        if rejected {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                bray_diagnostics::DiagnosticKind::CheckingDestructorOwnershipIntroduction,
            );
        } else {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        }
    }
}

#[test]
fn a_destructor_may_pass_a_scalar_field_to_an_imported_opaque_write() {
    let provider = compilation(
        r#"
        module api;

        extern func alter<T>(pos value: &mut T);

        func forward<T>(pos value: &mut T)
        {
            alter(value);
        }
        "#,
    );

    let consumer = execution_consumer(
        &provider,
        r#"
        module app;

        using example.package.api.forward;

        struct Owner
        {
            mut value: i32;

            finalize() {}

            destruct()
            {
                example.package.api.forward(&mut self.value);
            }
        }
        "#,
    );

    // The call can write only an `i32` into the receiver, which needs no cleanup.
    let diagnostics = consumer.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn terminal_destructor_can_clear_an_owner_through_an_imported_generic_helper() {
    let provider = compilation(
        r#"
        module api;

        func clear<T>(pos destination: &mut T?)
            with(disposable<T>())
        {
            destination = none;
        }
        "#,
    );

    let consumer = execution_consumer(
        &provider,
        r#"
        module app;

        using example.package.api.clear;

        struct Child
        {
            finalize() {}
        }

        struct Owner
        {
            mut child: Child?;

            destruct()
            {
                example.package.api.clear(&mut self.child);
            }
        }
        "#,
    );

    let diagnostics = consumer.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn imported_escape_effects_distinguish_retained_arguments_from_opaque_execution() {
    let provider = compilation(
        r#"
        trusted module api;

        using core.memory;

        struct Marker
        {
        }

        struct Owner
        {
            marker: Marker;
            mut value: u32;
        }

        trusted predicate live(value: &Marker);

        extern trusted func opaque();

        extern trusted func publish(pos pointer: DataPointer<Owner>);

        trusted func make() -> Owner
            ensures(trusted live(&result.marker))
        {
            return
            {
                marker = Marker
                {
                },
                value = 0
            };
        }

        trusted func inspect(pos owner: &Owner)
            requires(trusted live(&owner.marker))
            ensures(trusted live(&owner.marker))
        {
            opaque();

            let certify = trusted lambda(pos marker: &Marker)
                ensures(trusted live(marker))
                executes(pure, total) {};

            certify(&owner.marker);
        }

        trusted func mutate(pos owner: &mut Owner)
            requires(trusted live(&owner.marker))
            ensures(trusted live(&owner.marker))
            uses(raw_memory, unchecked_init)
        {
            let pointer = core.memory.address_of_mut<u32>(&mut owner.value);

            trusted core.memory.write<u32>(pointer, 1);
        }

        trusted func expose(pos owner: &Owner)
            requires(trusted live(&owner.marker))
            ensures(trusted live(&owner.marker))
        {
            publish(core.memory.address_of<Owner>(owner));

            let certify = trusted lambda(pos marker: &Marker)
                ensures(trusted live(marker))
                executes(pure, total) {};

            certify(&owner.marker);
        }

        func observe(pos owner: &Owner)
            requires(trusted live(&owner.marker))
            executes(pure, total) {}
        "#,
    );

    let diagnostics = provider.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");

    for (operation, valid) in [("inspect", true), ("mutate", true), ("expose", false)] {
        let borrow = if operation == "mutate" {
            "&mut owner"
        } else {
            "&owner"
        };

        let source = format!(
            r#"
            module app;
            using example.package.api.make;
            using example.package.api.{operation};
            using example.package.api.opaque;
            using example.package.api.observe;

            func caller()
            {{
                let mut owner = example.package.api.make();
                example.package.api.{operation}({borrow});
                example.package.api.opaque();
                example.package.api.observe(&owner);
            }}
            "#
        );

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            operation,
        );
    }
}

#[test]
fn returned_union_payload_addresses_remain_bounded_after_extraction() {
    let provider = compilation(
        r#"
        trusted module api;

        struct Marker
        {
        }

        struct Owner
        {
            marker: Marker;
            pointer: DataPointer<u32>;
        }

        trusted predicate live(marker: &Marker);

        extern func pointer() -> DataPointer<u32>;

        extern func touch(pos pointer: DataPointer<u32>);

        func make() -> Result<Owner, bool>
            ensures(!(result matches Ok(_)) || trusted live(result_marker(&result)))
        {
            let make_owner = trusted lambda(pos pointer: DataPointer<u32>) -> Owner
                ensures(trusted live(&result.marker))
            {
                return Owner
                {
                    marker = Marker
                    {
                    },
                    pointer = pointer
                };
            };

            return Ok(make_owner(pointer()));
        }

        const func result_marker(pos value: &Result<Owner, bool>) -> &Marker
            requires(value matches Ok(_))
            executes(pure, total)
        {
            match value
            {
                case Ok(owner) { return &owner.marker; }
                case Error(_) { panic("absent"); }
            }
        }

        func copy_pointer(pos owner: &Owner) -> DataPointer<u32>
        {
            return owner.pointer;
        }

        func observe(pos owner: &Owner)
            requires(trusted live(&owner.marker))
            executes(pure, total) {}
        "#,
    );

    let diagnostics = provider.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");

    let consumer = execution_consumer(
        &provider,
        r#"
        module app;

        using example.package.api;

        func caller() -> Result<unit, bool>
        {
            let owner = try example.package.api.make();

            example.package.api.touch(example.package.api.copy_pointer(&owner));
            example.package.api.observe(&owner);
            return Ok(unit);
        }
        "#,
    );

    let diagnostics = consumer.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");
}

#[test]
fn destructors_accept_compound_assignments_with_opaque_operator_effects() {
    let declarations = r#"
        module api;

        struct Child
        {
            finalize() {}
        }

        struct Value
        {
            child: DataPointer<Child>;
            fail: bool;
        }

        extern func replace(pos child: DataPointer<Child>);

        impl ValueAdd = Value(Add<Value>)
        {
            type Output = Value;

            func add(pos rhs: &Value) -> Value
            {
                replace(self.child);

                if rhs.fail
                {
                    assert(false);
                }

                return Value
                {
                    child = rhs.child,
                    fail = false
                };
            }
        }

        struct Container
        {
            mut value: Value;
        }

        func update(pos container: &mut Container)
        {
            container.value += container.value;
        }
    "#;

    let provider = compilation(declarations);
    let diagnostics = provider.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");

    for imported in [false, true] {
        for operation in [
            "self.container.value += self.container.value;",
            "update(&mut self.container);",
        ] {
            let owner = format!(
                r#"
                struct Owner
                {{
                    mut container: Container;

                    finalize() {{}}

                    destruct()
                    {{
                        {operation}
                    }}
                }}
            "#
            );

            let consumer = if imported {
                let owner = owner
                    .replace("Container", "example.package.api.Container")
                    .replace("update(", "example.package.api.update(");

                execution_consumer(
                    &provider,
                    &format!(
                        r#"
                    module app;
                    using example.package.api.Container;
                    using example.package.api.update;
                    using example.package.api.ValueAdd;

                    {owner}
                "#
                    ),
                )
            } else {
                compilation(&format!("{declarations}\n{owner}"))
            };

            let diagnostics = consumer.check_diagnostics();

            // Nothing that the call can write into the container needs cleanup. A child behind a raw pointer isn't a
            // part of the receiver, so the destructor stays terminal.
            assert!(!diagnostics.has_errors(), "{diagnostics:?}");
        }
    }
}

/// Whether the caller proves the asserted precondition of its one `require_true` call, so that no runtime check of it
/// remains in the lowered caller.
#[test]
fn callers_keep_the_values_a_call_writes_through_distinct_exclusive_borrows() {
    let api = r#"
        module api;

        struct Cell { mut value: bool; }

        func set_both(pos left: &mut Cell, pos right: &mut Cell)
            ensures(left.value, !right.value)
        {
            left.value = true;
            right.value = false;
        }
    "#;

    let source = r#"
        module app;
        using example.package.api;

        func require_true(pos value: bool) requires(value) {}

        func both(pos left: &mut example.package.api.Cell, pos right: &mut example.package.api.Cell)
        {
            example.package.api.set_both(left, right);
            require_true(left.value && !right.value);
        }
    "#;

    let provider = compilation(api);

    for imported in [false, true] {
        let consumer = imported_or_source_consumer(&provider, api, source, imported);

        assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());
    }
}

#[test]
fn total_destructor_has_no_failure_continuation() {
    let api = r#"
        module api;

        struct TotalGuard { destruct() executes(total) {} }
        struct PanickingGuard { destruct() { panic("cleanup"); } }
        struct Pair { keep: PanickingGuard; discard: TotalGuard; }
    "#;

    let source = r#"
        module app;
        using example.package.api;

        func release_total(pos guard: example.package.api.TotalGuard) {}
        func release_panicking(pos guard: example.package.api.PanickingGuard) {}
        func release_pair(pos pair: example.package.api.Pair) {}

        func transfer(pos keep: example.package.api.PanickingGuard, pos discard: example.package.api.TotalGuard)
            -> example.package.api.PanickingGuard
        {
            return keep;
        }

        func transfer_part(pos pair: example.package.api.Pair) -> example.package.api.PanickingGuard
        {
            return pair.keep;
        }

        func recover_total() -> Result<i32, PanicReport>
        {
            return catch { let guard = example.package.api.TotalGuard {}; yield 7; };
        }

        func recover_panicking() -> Result<i32, PanicReport>
        {
            return catch { let guard = example.package.api.PanickingGuard {}; yield 7; };
        }

        func recover_transfer() -> Result<example.package.api.PanickingGuard, PanicReport>
        {
            return catch
            {
                let guard = example.package.api.PanickingGuard {};
                yield guard;
            };
        }
    "#;

    let provider = compilation(api);

    for imported in [false, true] {
        let consumer = imported_or_source_consumer(&provider, api, source, imported);

        let diagnostics = consumer.check_diagnostics();

        assert!(!diagnostics.has_errors(), "imported={imported}: {diagnostics:?}");

        let variants = consumer
            .available_compiler_known_symbols()
            .result_representation()
            .expect("fixture has the Result representation");

        // Admitting the transferred guard's cleanup capacity can fail before it is published.
        for (name, may_panic) in [
            ("recover_total", false),
            ("recover_transfer", true),
            ("recover_panicking", true),
        ] {
            let key = source_function_body_key(&consumer, name);
            let result = consumer.lowered_unit(key).expect("catch around cleanup lowers");

            let mir = result
                .value()
                .as_ref()
                .and_then(bray_lowering::LoweredUnit::mir)
                .expect("catch around cleanup produces MIR");

            let reached = bray_ir::reachable_blocks(mir, [mir.entry()], &Default::default());

            let constructed = reached
                .iter()
                .filter_map(|id| mir.block(*id))
                .flat_map(|block| block.operations())
                .filter_map(|id| mir.operation(*id))
                .filter_map(|operation| match operation.kind() {
                    bray_ir::MirOperationKind::Construct(construction) => match construction.target() {
                        bray_bound_tree::ConstructionTarget::UnionVariant(variant) => Some(variant),
                        _ => None,
                    },
                    _ => None,
                })
                .collect::<Vec<_>>();

            if may_panic {
                assert!(constructed.contains(&variants.error_variant()), "{name}, imported={imported}");
            } else {
                assert_eq!(constructed, [variants.success_variant()], "{name}, imported={imported}");
            }
        }
    }
}

#[test]
fn accepts_cleanup_failures_whose_reports_borrow_the_abandoned_result() {
    let compilation = compilation(
        r#"
        module app;
        struct Incident { value: &bool; }
        struct Resource
        {
            value: &bool;
            enter() -> &bool { return self.value; }
            exit(pos lease: &bool) -> Result<unit, Incident>
            {
                return Error(Incident { value = lease });
            }
        }
        struct Returned
        {
            value: &bool;
            destruct()
            {
                let resource = Resource { value = self.value };
                _ = with _ = resource { panic("abandoned result"); };
            }
        }
        struct Guard { destruct() { panic("lexical cleanup"); } }
        struct Broken
        {
            enter() -> bool { return true; }
            exit(pos lease: bool) { panic("scoped cleanup"); }
        }
        struct Items {}
        struct PendingCursor
        {
            mut pending: bool;
            destruct() { panic("cursor cleanup"); }
        }
        impl &Items(Iterable)
        {
            type Element = bool;
            type Cursor = PendingCursor;
            consume func iterate() -> PendingCursor { return PendingCursor { pending = true }; }
        }
        impl PendingCursor(Iterator)
        {
            type Element = bool;
            mut func next() -> bool?
            {
                if !self.pending { return none; }
                self.pending = false;
                return true;
            }
        }
        func lexical(pos dependency: &bool) -> Returned
        {
            let guard = Guard {};
            return Returned { value = dependency };
        }
        func scoped(pos dependency: &bool) -> Returned
        {
            let resource = Broken {};
            with _ = resource { return Returned { value = dependency }; }
        }
        func propagated(pos dependency: &bool) -> Result<unit, Returned>
        {
            let resource = Broken {};
            with _ = resource
            {
                let failed: Result<unit, Returned> = Error(Returned { value = dependency });
                try failed;
            }
            panic("unreachable");
        }
        func iterated(pos dependency: &bool) -> Returned
        {
            let items = Items {};
            return for _ in items
            {
                break Returned { value = dependency };
            }
            else { break Returned { value = dependency }; };
        }
        func after_abandonment(pos left: &bool, pos right: &bool) -> (&bool, Result<bool, PanicReport>)
        {
            let outcome: Result<bool, PanicReport> = catch
            {
                let resource = Broken {};
                with _ = resource { return (left, Ok(false)); }
                yield true;
            };
            return (right, outcome);
        }
        func delivered(pos dependency: &bool) -> Returned
        {
            return Returned { value = dependency };
        }
    "#,
    );

    for name in [
        "lexical",
        "scoped",
        "propagated",
        "iterated",
        "after_abandonment",
        "delivered",
    ] {
        let key = crate::test_support::source_function_body_key(&compilation, name);
        let lowered = compilation.lowered_unit(key).expect("return reaches lowering");

        assert!(
            lowered.value().is_some() && !lowered.diagnostics().has_errors(),
            "{name}: {lowered:#?}"
        );
    }
}

#[test]
fn owned_computations_retain_checked_effects_without_granting_authority() {
    let source = r#"
        trusted module api;
        using core.memory;

        struct Marker {}
        struct Owner { marker: Marker; }

        trusted predicate live(value: &Marker);
        extern trusted func opaque();
        extern trusted func publish(pos pointer: DataPointer<Owner>);

        trusted func make() -> Owner
            ensures(trusted live(&result.marker))
        {
            return { marker = Marker {} };
        }

        async func work(pos owner: &Owner)
            requires(trusted live(&owner.marker))
        {
            opaque();
        }

        async func escaping(pos owner: &Owner)
            requires(trusted live(&owner.marker))
        {
            publish(core.memory.address_of<Owner>(owner));
        }

        struct Guard
        {
            owner: &Owner;

            destruct()
            {
                publish(core.memory.address_of<Owner>(self.owner));
            }
        }

        async func retained_result(pos owner: &Owner) -> Guard
        {
            return { owner = owner };
        }

        async func retained_input(pos guard: Guard) -> Guard
        {
            return guard;
        }

        async func pause() {}

        async func retained_suspended_result(pos owner: &Owner) -> Guard
        {
            let guard = Guard { owner = owner };
            await pause();
            return guard;
        }

        func leaked(pos owner: &Owner) -> &Owner
        {
            publish(core.memory.address_of<Owner>(owner));
            return owner;
        }

        func inspect(pos owner: &Owner)
            requires(trusted live(&owner.marker))
            executes(pure, total)
        {
        }
    "#;

    let provider = compilation(source);

    for (body, valid) in [
        ("let held = api.leaked(&owner); api.opaque(); api.inspect(held);", false),
        ("let held = &owner; api.leaked(held); api.opaque(); api.inspect(held);", false),
        ("let guard = await api.retained_suspended_result(&owner);", true),
        (
            "let task = api.retained_suspended_result(&owner).start(); let outcome = await task.join();",
            true,
        ),
        (
            "let task = api.retained_suspended_result(&owner).start(); let outcome = await task.cancel();",
            true,
        ),
        ("let task = api.work(&owner).start(); try await task.join();", true),
        (
            "let task = api.work(&owner).start(); let moved = task; try await moved.join();",
            true,
        ),
        ("let task = api.work(&owner).start(); await task.cancel();", true),
        ("{ let task = api.work(&owner).start(); await api.work(&owner); }", true),
        (
            "let task = api.work(&owner).start(); await api.work(&owner); try await task.join();",
            true,
        ),
        ("{ let future = api.work(&owner); }", true),
        ("api.work(&owner);", true),
        ("api.retained_result(&owner);", true),
        ("{ let task = api.retained_result(&owner).start(); }", false),
        (
            "let guard = api.Guard { owner = &owner }; { let task = api.retained_input(guard).start(); }",
            false,
        ),
        ("let task = api.escaping(&owner).start(); try await task.join();", false),
    ] {
        let caller = format!(
            r#"
            module app;
            using api;

            async func caller()
            {{
                let owner = api.make();
                {body}
                api.opaque();
                api.inspect(&owner);
            }}
        "#
        );

        for imported in [false, true] {
            let consumer = if imported {
                execution_consumer(
                    &provider,
                    &caller
                        .replace("using api;", "using example.package.api;")
                        .replace("api.", "example.package.api."),
                )
            } else {
                compilation_from_sources([source, &caller])
            };

            let diagnostics = consumer.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                format_args!("imported={imported}, {body}"),
            );
        }
    }
}

#[test]
fn independent_pointer_origins_survive_calls_without_publishing_other_inputs() {
    let source = r#"
        trusted module api;
        using core.memory;
        struct Marker {}
        struct Owner { marker: Marker; }
        trusted predicate live(value: &Marker);
        extern trusted func opaque();
        extern trusted func external() -> DataPointer<Owner>;
        extern trusted func publish(pos pointer: DataPointer<Owner>);
        trusted func make() -> Owner
            ensures(trusted live(&result.marker))
        {
            return { marker = Marker {} };
        }
        func independent(pos anchor: &Owner) -> DataPointer<Owner>
        {
            return external();
        }
        func direct(pos owner: &Owner) -> DataPointer<Owner>
        {
            return core.memory.address_of<Owner>(owner);
        }
        func mixed(pos owner: &Owner, pos choose_input: bool) -> DataPointer<Owner>
        {
            if choose_input { return direct(owner); }
            return independent(owner);
        }
        async func independent_async(pos anchor: &Owner) -> DataPointer<Owner>
        {
            return independent(anchor);
        }
        async func mixed_async(pos owner: &Owner, pos choose_input: bool) -> DataPointer<Owner>
        {
            return mixed(owner, choose_input);
        }
        func inspect(pos owner: &Owner)
            requires(trusted live(&owner.marker))
            executes(pure, total)
        {
        }
    "#;

    let provider = compilation(source);

    for (pointer, valid) in [
        ("api.independent(&owner)", true),
        ("api.direct(&owner)", false),
        ("api.mixed(&owner, choose_input)", false),
        ("await api.independent_async(&owner)", true),
        ("await api.mixed_async(&owner, choose_input)", false),
    ] {
        let caller = format!(
            r#"
            module app;
            using api;
            async func caller(pos choose_input: bool)
            {{
                let owner = api.make();
                api.publish({pointer});
                api.opaque();
                api.inspect(&owner);
            }}
        "#
        );

        for imported in [false, true] {
            let consumer = if imported {
                execution_consumer(
                    &provider,
                    &caller
                        .replace("using api;", "using example.package.api;")
                        .replace("api.", "example.package.api."),
                )
            } else {
                compilation_from_sources([source, &caller])
            };

            let diagnostics = consumer.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                format_args!("imported={imported}, {pointer}"),
            );
        }
    }
}

#[test]
fn publishing_a_view_into_an_owner_loses_its_trusted_guarantee() {
    let source = r#"
        trusted module api;
        using core.memory;
        struct Marker {}
        struct Owner { marker: Marker; }
        struct View { pointer: DataPointer<Owner>; }
        struct DeferredView { pointer: DataPointer<Owner>; computation: Future<View>; }
        trusted predicate live(value: &Marker);
        extern trusted func opaque();
        extern trusted func external() -> DataPointer<Owner>;
        extern trusted func publish(pos value: View);
        extern trusted func publish_deferred(pos value: DeferredView);
        trusted func make() -> Owner
            ensures(trusted live(&result.marker))
        {
            return { marker = Marker {} };
        }
        func independent(pos anchor: &mut Owner) -> View
        {
            return { pointer = external() };
        }
        func direct(pos owner: &mut Owner) -> View
        {
            return { pointer = core.memory.address_of_mut<Owner>(owner) };
        }
        async func independent_async(pos anchor: &mut Owner) -> View
        {
            return independent(anchor);
        }
        async func direct_async(pos owner: &mut Owner) -> View
        {
            return direct(owner);
        }
        func deferred(pos owner: &mut Owner) -> Future<View>
        {
            return direct_async(owner);
        }

        func inspect(pos owner: &Owner)
            requires(trusted live(&owner.marker))
            executes(pure, total)
        {
        }
    "#;

    let provider = compilation(source);

    for (body, valid) in [
        ("api.publish(api.independent(&mut owner));", true),
        ("api.publish(api.direct(&mut owner));", false),
        ("api.publish(await api.independent_async(&mut owner));", true),
        ("api.publish(await api.direct_async(&mut owner));", false),
        (
            "let pending = api.independent_async(&mut owner); let moved = pending; api.publish(await moved);",
            true,
        ),
        (
            "let pending = api.direct_async(&mut owner); let moved = pending; api.publish(await moved);",
            false,
        ),
        (
            "api.publish_deferred(api.DeferredView { pointer = api.external(), computation = api.deferred(&mut owner) });",
            false,
        ),
    ] {
        let caller = format!(
            r#"
            module app;
            using api;
            async func caller()
            {{
                let mut owner = api.make();
                {body}
                api.opaque();
                api.inspect(&owner);
            }}
        "#
        );

        for imported in [false, true] {
            let consumer = if imported {
                execution_consumer(
                    &provider,
                    &caller
                        .replace("using api;", "using example.package.api;")
                        .replace("api.", "example.package.api."),
                )
            } else {
                compilation_from_sources([source, &caller])
            };

            let diagnostics = consumer.check_diagnostics();

            assert_eq!(
                !diagnostics.has_errors(),
                valid,
                "imported={imported}, {body}: {diagnostics:#?}"
            );

            if !valid {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
                );
            }
        }
    }
}

#[test]
fn indexed_protected_writes_preserve_siblings_without_initializing_other_elements() {
    let api = r#"
        trusted module api;
        using core.memory;

        trusted func put<T>(pos storage: &mut [Uninit<T>; 2], pos index: usize, pos value: T)
            requires(index < 2)
        {
            _ = core.memory.uninit_write<T>(&mut storage[index], value);
        }
    "#;

    let provider = compilation(api);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for imported in [false, true] {
        for read_other in [false, true] {
            let prefix = if imported {
                "example.package.api"
            } else {
                "api"
            };

            let read_index = if read_other {
                "1 - index"
            } else {
                "index"
            };

            let source = format!(
                r#"
                trusted module app;
                using core.memory;
                using {prefix}.put;
                struct Marker {{}}
                struct Owner {{ marker: Marker; mut slots: [Uninit<u8>; 2]; }}
                trusted predicate live(marker: &Marker);
                func observe(pos marker: &Marker) requires(trusted live(marker)) executes(pure, total) {{}}
                trusted func caller(pos owner: &mut Owner, pos index: usize)
                    requires(index < 2, trusted live(&owner.marker))
                    uses(unchecked_init)
                {{
                    {prefix}.put<u8>(&mut owner.slots, index, 7);
                    observe(&owner.marker);
                    _ = core.memory.move_initialized<u8>(&mut owner.slots[{read_index}]);
                }}
            "#
            );

            let consumer = imported_or_source_consumer(&provider, api, &source, imported);

            let diagnostics = consumer.check_diagnostics();

            assert_eq!(
                !diagnostics.has_errors(),
                !read_other,
                "imported={imported}, read_other={read_other}: {diagnostics:#?}"
            );

            if read_other {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
                );

                let source_id = source_function_body_key(&consumer, "caller").source().syntax().source_id();

                assert!(
                    diagnostics.iter().any(|diagnostic| {
                        diagnostic.kind() == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven
                            && crate::test_support::diagnostic_at_call(
                                diagnostic,
                                source_id,
                                &source,
                                "core.memory.move_initialized<u8>(&mut owner.slots[1 - index])",
                            )
                    }),
                    "{diagnostics:#?}"
                );
            }
        }
    }
}

#[test]
fn exclusive_inputs_preserve_guarantees_through_protected_storage_writes() {
    let api = r#"
        trusted module api;
        using core.memory;

        struct Cell
        {
            mut value: bool;
        }

        trusted func overwrite(pos storage: &mut Uninit<u8>, pos independent: &mut Cell)
            requires(independent.value)
            ensures(independent.value)
        {
            _ = core.memory.uninit_write<u8>(storage, 0);
        }
    "#;

    let provider = compilation(api);
    let diagnostics = provider.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for imported in [false, true] {
        let prefix = if imported {
            "example.package.api"
        } else {
            "api"
        };

        let source = format!(
            r#"
            trusted module app;
            using core.memory;
            using {prefix};

            trusted func caller(pos storage: &mut Uninit<u8>, pos independent: &mut {prefix}.Cell)
                requires(independent.value)
                ensures(independent.value)
            {{
                {prefix}.overwrite(storage, independent);
            }}
        "#
        );

        let consumer = imported_or_source_consumer(&provider, api, &source, imported);

        let diagnostics = consumer.check_diagnostics();

        assert!(!diagnostics.has_errors(), "imported={imported}: {diagnostics:#?}");
    }
}

#[test]
fn copied_handle_fields_do_not_retain_returned_view_loans() {
    let source = r#"
        module api;

        struct Handle
        {
            pointer: DataPointer<u32>;
        }

        @copy
        struct Link
        {
            pointer: DataPointer<u32>;
        }

        struct LinkOwner
        {
            link: Link;
        }

        func link_view(pos owner: &LinkOwner) -> &LinkOwner
        {
            return owner;
        }

        func copy_link_from_view(pos owner: &LinkOwner) -> Link
        {
            return link_view(owner).link;
        }

        struct Execution
        {
            handle: Handle;
        }

        struct Service
        {
            handle: Handle;
            execution: Execution;
        }

        struct View
        {
            handle: &Handle;
        }

        func reference(pos owner: &Execution) -> &Handle
        {
            return &owner.handle;
        }

        func retain(pos owner: &Handle) -> Handle
        {
            return
            {
                pointer = owner.pointer
            };
        }

        func borrow(pos owner: &Handle) -> View
        {
            return
            {
                handle = owner
            };
        }

        func assemble(pos execution: Execution) -> Service
        {
            let handle = retain(reference(&execution));

            return
            {
                handle = handle,
                execution = execution
            };
        }
    "#;

    let provider = compilation(source);
    let diagnostics = provider.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for (result, body, valid) in [
        (
            "Service",
            r#"
                let handle = api.retain(api.reference(&execution));

                return
                {
                    handle = handle,
                    execution = execution
                };
            "#,
            true,
        ),
        ("Service", "return api.assemble(execution);", true),
        ("Link", "return api.copy_link_from_view(&links);", true),
        ("View", "return api.borrow(api.reference(&execution));", false),
        (
            "Handle",
            r#"
                let value: u32 = 7;

                let local: api.Execution =
                {
                    handle =
                    {
                        pointer = core.memory.address_of<u32>(&value)
                    }
                };

                return api.retain(api.reference(&local));
            "#,
            // Raw addresses carry no access authority or borrow lifetime.
            true,
        ),
    ] {
        let caller = format!(
            r#"
            module app;
            using example.package.api;
            using core.memory;

            func caller(pos execution: api.Execution, pos links: api.LinkOwner) -> api.{result}
            {{
                {body}
            }}
            "#
        )
        .replace("api.", "example.package.api.");

        for imported in [false, true] {
            let consumer = imported_or_source_consumer(&provider, source, &caller, imported);

            let diagnostics = consumer.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency),
                format_args!("{result}, imported={imported}"),
            );
        }
    }
}

#[test]
fn resource_acquisitions_survive_pointee_writes_but_not_resource_replacement() {
    let source = r#"
        trusted module api;

        using core.memory;

        struct Acquisition
        {
        }

        struct Resources
        {
            acquisition: Acquisition;
            pointer: DataPointer<u32>;
        }

        struct Registration
        {
            mut resources: Resources;
            mut next: usize;
        }

        trusted predicate acquired(owner: &Acquisition);

        predicate owned(owner: &Resources) = acquired(&owner.acquisition);

        trusted predicate contents_valid(owner: &Resources);

        trusted func update(pos owner: &mut Registration)
            requires(trusted owned(&owner.resources))
            ensures(trusted owned(&owner.resources))
            uses(raw_memory, unchecked_init)
        {
            let pointer = owner.resources.pointer;

            let permit = trusted lambda(pos owner: &Resources, pos pointer: DataPointer<u32>)
                requires(trusted owned(owner))
                ensures(
                    trusted core.memory.valid_write<u32>(pointer = pointer, count = 1),
                    trusted core.memory.aligned_for<u32>(pointer = pointer)
                )
                executes(pure, total) {};

            trusted permit(&owner.resources, pointer);
            trusted core.memory.write<u32>(pointer, 7);
            owner.next = 1;
        }

        func replace(pos owner: &mut Registration, pos replacement: Resources)
        {
            owner.resources = replacement;
        }

        func publish(pos owner: Registration)
            requires(trusted owned(&owner.resources))
        {
        }

        func publish_contents(pos owner: Registration)
            requires(trusted contents_valid(&owner.resources))
        {
        }
    "#;

    let provider = compilation(source);
    let diagnostics = provider.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for (operation, check, valid) in [
        ("trusted api.update(&mut owner)", "publish", true),
        ("trusted api.update(&mut owner)", "publish_contents", false),
        ("api.replace(&mut owner, replacement)", "publish", false),
    ] {
        let caller = format!(
            r#"
            trusted module app;
            using example.package.api;

            trusted func caller(pos mut owner: api.Registration, pos replacement: api.Resources)
                requires(trusted api.owned(&owner.resources), trusted api.contents_valid(&owner.resources))
            {{
                {operation};
                api.{check}(owner);
            }}
        "#
        )
        .replace("api.", "example.package.api.");

        for imported in [false, true] {
            let consumer = imported_or_source_consumer(&provider, source, &caller, imported);

            let diagnostics = consumer.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                format_args!("{operation}, {check}, imported={imported}"),
            );
        }
    }
}

#[test]
fn disjunctive_variant_requirements_exclude_incompatible_match_arms() {
    let source = r#"
        module api;

        union Choice
        {
            First(pos value: u32);
            Second(pos value: u32);
            Third;
        }

        const func read(pos owner: &Choice) -> u32
            requires(owner matches Choice.First(_) || owner matches Choice.Second(_))
        {
            return match owner
            {
                case Choice.First(value) { yield value; }
                case Choice.Second(value) { yield value; }
                case Choice.Third { panic("unreachable variant"); }
            };
        }
    "#;

    let provider = compilation(source);
    let diagnostics = provider.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for (variant, valid) in [("First(7)", true), ("Second(9)", true), ("Third", false)] {
        let caller = format!(
            r#"
            module app;
            using example.package.api;

            const func caller() -> u32
            {{
                let owner = api.Choice.{variant};
                return api.read(&owner);
            }}
        "#
        )
        .replace("api.", "example.package.api.");

        for imported in [false, true] {
            let consumer = imported_or_source_consumer(&provider, source, &caller, imported);

            let diagnostics = consumer.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingRequirementNotProven),
                format_args!("{variant}, imported={imported}"),
            );
        }
    }
}

#[test]
fn entry_union_observations_preserve_sibling_owner_values() {
    let source = r#"
        trusted module api;

        struct Acquisition
        {
        }

        struct Owner
        {
            acquisition: Acquisition;
            pointer: DataPointer<u32>;
        }

        union Target
        {
            First(pos owner: Owner);
            Second(pos owner: Owner);
        }

        struct Resources
        {
            target: Target;
            other: Owner;
        }

        trusted predicate acquired(owner: &Acquisition);

        trusted predicate authorized(owner: &Acquisition);

        predicate retained(owner: &Owner) = acquired(&owner.acquisition);

        predicate permitted(owner: &Owner) = authorized(&owner.acquisition);

        const func first(pos target: &Target) -> &Owner
            requires(target matches Target.First(_))
        {
            return match target
            {
                case Target.First(owner) { yield &owner; }
                case Target.Second(_) { panic("missing first owner"); }
            };
        }

        const func second(pos target: &Target) -> &Owner
            requires(target matches Target.Second(_))
        {
            return match target
            {
                case Target.Second(owner) { yield &owner; }
                case Target.First(_) { panic("missing second owner"); }
            };
        }

        predicate owned(owner: &Resources) = retained(&owner.other) && permitted(&owner.other) &&
            (owner.target matches Target.First(_) && retained(first(&owner.target)) && permitted(first(&owner.target)) ||
             owner.target matches Target.Second(_) && retained(second(&owner.target)) && permitted(second(&owner.target)));

        func inspect(pos owner: &Owner)
            requires(trusted retained(owner), trusted permitted(owner))
        {
        }

        func borrowed(pos owner: &Resources)
            requires(trusted owned(owner))
        {
            match owner.target
            {
                case Target.First(payload) { inspect(&payload); }
                case Target.Second(payload) { inspect(&payload); }
            }
        }

        func split(pos owner: Resources) -> Owner
            requires(trusted owned(&owner))
            ensures(trusted acquired(&result.acquisition))
        {
            let other = owner.other;

            match owner.target
            {
                case Target.First(payload) { inspect(&payload); }
                case Target.Second(payload) { inspect(&payload); }
            }

            inspect(&other);

            return other;
        }

        func forward(pos owner: Owner) -> Owner
            requires(trusted acquired(&owner.acquisition))
            ensures(trusted acquired(&result.acquisition))
        {
            return owner;
        }

        func project(pos owner: Resources) -> Owner
            requires(trusted owned(&owner))
            ensures(trusted acquired(&result.acquisition))
        {
            return owner.other;
        }
    "#;

    let provider = compilation(source);
    let diagnostics = provider.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for (operation, valid) in [
        ("split(owner)", true),
        ("project(owner)", true),
        ("project(replacement)", false),
    ] {
        let caller = format!(
            r#"
            module app;
            using example.package.api;

            func caller(pos owner: api.Resources, pos replacement: api.Resources) -> api.Owner
                requires(trusted api.owned(&owner))
                ensures(trusted api.acquired(&result.acquisition))
            {{
                return api.{operation};
            }}
        "#
        )
        .replace("api.", "example.package.api.");

        for imported in [false, true] {
            let consumer = imported_or_source_consumer(&provider, source, &caller, imported);

            let diagnostics = consumer.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                format_args!("{operation}, imported={imported}"),
            );
        }
    }
}

#[test]
fn conditional_component_guarantees_survive_complete_union_consumption() {
    let source = r#"
        trusted module api;

        struct Acquisition
        {
        }

        struct Owner
        {
            acquisition: Acquisition;
            pointer: DataPointer<u32>;
        }

        union Target
        {
            First(pos owner: Owner);
            Second(pos owner: Owner, pos callback: Owner);
            Third(pos owner: Owner);
        }

        struct Registration
        {
            resources: Resources;
            mut next: usize;
        }

        struct Resources
        {
            target: Target;
            other: Owner;
        }

        trusted predicate acquired(owner: &Acquisition);

        trusted predicate ready();

        trusted predicate authorized(owner: &Acquisition);

        predicate retained(owner: &Owner) = acquired(&owner.acquisition);

        predicate permitted(owner: &Owner) = authorized(&owner.acquisition);

        const func first(pos target: &Target) -> &Owner
            requires(target matches Target.First(_))
        {
            return match target
            {
                case Target.First(owner) { yield &owner; }
                case Target.Second(_, _) | Target.Third(_) { panic("missing first owner"); }
            };
        }

        const func second(pos target: &Target) -> &Owner
            requires(target matches Target.Second(_, _))
        {
            return match target
            {
                case Target.Second(owner, _) { yield &owner; }
                case Target.First(_) | Target.Third(_) { panic("missing second owner"); }
            };
        }

        predicate owned(owner: &Resources) = retained(&owner.other) && permitted(&owner.other) &&
            (
                owner.target matches Target.First(_) && retained(first(&owner.target)) && permitted(first(&owner.target)) ||
                owner.target matches Target.Second(_, _) && retained(second(&owner.target)) && permitted(second(&owner.target)) &&
                    retained(callback_owner(&owner.target)) && permitted(callback_owner(&owner.target)) ||
                owner.target matches Target.Third(_) && retained(third(&owner.target)) && permitted(third(&owner.target))
            );

        func inspect(pos owner: &Owner)
            requires(trusted retained(owner), trusted permitted(owner))
        {
        }

        func borrowed(pos owner: &Resources)
            requires(trusted owned(owner))
        {
            match owner.target
            {
                case Target.First(payload) { inspect(&payload); }
                case Target.Second(payload, _) { inspect(&payload); }
                case Target.Third(payload) { inspect(&payload); }
            }
        }

        func split(pos owner: Registration) -> Owner
            requires(trusted owned(&owner.resources), trusted ready())
            ensures(trusted acquired(&result.acquisition))
        {
            let other = owner.resources.other;

            match consume owner.resources.target
            {
                case Target.First(payload) { retire(payload); }
                case Target.Second(payload, callback) { retire(callback); retire(payload); }
                case Target.Third(payload) { retire(payload); }
            }

            inspect(&other);
            return other;
        }

        func retire(pos owner: Owner)
            requires(trusted retained(&owner), trusted permitted(&owner), trusted ready())
        {
        }

        const func third(pos target: &Target) -> &Owner
            requires(target matches Target.Third(_))
        {
            return match target
            {
                case Target.Third(owner) { yield &owner; }
                case Target.First(_) | Target.Second(_, _) { panic("missing third owner"); }
            };
        }

        const func callback_owner(pos target: &Target) -> &Owner
            requires(target matches Target.Second(_, _))
        {
            return match target
            {
                case Target.Second(_, callback) { yield &callback; }
                case Target.First(_) | Target.Third(_) { panic("missing callback"); }
            };
        }
    "#;

    let provider = compilation(source);
    let diagnostics = provider.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for (argument, valid) in [("owner", true), ("replacement", false)] {
        let caller = format!(
            r#"
            module app;
            using example.package.api;

            func caller(pos owner: api.Registration, pos replacement: api.Registration) -> api.Owner
                requires(trusted api.owned(&owner.resources), trusted api.ready())
                ensures(trusted api.acquired(&result.acquisition))
            {{
                return api.split({argument});
            }}
        "#
        )
        .replace("api.", "example.package.api.");

        for imported in [false, true] {
            let consumer = imported_or_source_consumer(&provider, source, &caller, imported);

            let diagnostics = consumer.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                format_args!("{argument}, imported={imported}"),
            );
        }
    }
}
