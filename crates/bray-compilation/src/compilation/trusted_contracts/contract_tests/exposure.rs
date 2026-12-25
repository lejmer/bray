use super::fixtures::assert_lowers_without_errors;
use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;

#[test]
fn opaque_carrier_predicates_are_revoked_by_referent_mutation() {
    for (acquire, mutation, valid) in [
        ("make(&mut payload)", "", true),
        ("make(&mut payload)", "carrier.payload.value = 1;", false),
        ("forward(forward(make(&mut payload)))", "carrier.payload.value = 1;", false),
        ("change(make(&mut payload))", "", false),
    ] {
        let source = format!(
            r#"
            trusted module app;
            struct Payload
            {{
                mut value: u8;
            }}
            struct Carrier
            {{
                payload: &mut Payload;
            }}
            func forward<T>(pos value: T) -> T
            {{
                return value;
            }}
            func change(pos mut value: Carrier) -> Carrier
            {{
                value.payload.value = 1;
                return value;
            }}
            trusted predicate live(carrier: &Carrier);
            trusted func make(pos payload: &mut Payload) -> Carrier
                ensures(trusted live(&result)) executes(pure, total)
            {{
                return
                {{
                    payload = payload
                }};
            }}
            func observe(pos carrier: &Carrier)
                requires(trusted live(carrier)) executes(pure, total)
            {{
            }}
            func caller()
            {{
                let mut payload: Payload = {{ value = 0 }};
                let mut carrier = {acquire};
                {mutation}
                trusted observe(&carrier);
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
fn opaque_callback_preserves_only_unexposed_complete_marker_carriers() {
    for (observation, after, valid) in [
        ("&result.marker", "trusted observe(&guard);", true),
        ("&result.marker", "let marker = guard.marker;", false),
        ("&result", "trusted observe(&guard);", true),
    ] {
        let ty = if observation == "&result" {
            "Guard"
        } else {
            "Marker"
        };

        let argument = if ty == "Guard" {
            "guard"
        } else {
            "&guard.marker"
        };

        let source = format!(
            r#"
            trusted module app;
            struct Marker
            {{
            }}
            struct Payload
            {{
                mut value: bool;
            }}
            struct Guard
            {{
                marker: Marker;
                payload: &mut Payload;
            }}
            trusted predicate held(value: &{ty});
            trusted func acquire(pos payload: &mut Payload) -> Guard
                ensures(trusted held({observation})) executes(pure, total)
            {{
                return
                {{
                    marker = Marker {{}}, payload = payload
                }};
            }}
            func observe(pos guard: &Guard)
                requires(trusted held({argument})) executes(pure, total) {{}}
            func caller(pos callback: func() -> unit)
            {{
                let mut payload: Payload = {{ value = false }};
                let guard = acquire(&mut payload);
                callback();
                {after}
            }}
        "#
        );

        let application = compilation(&source);

        let checked = crate::test_support::source_function_lowering(&application, "caller");

        bray_testing::assert_error_free(checked.diagnostics(), valid, &source);
    }
}

#[test]
fn opaque_execution_preserves_only_unexposed_shared_carrier_references() {
    for (body, valid) in [
        (
            "let owner = make(); trusted observe(&owner); opaque(); trusted observe(&owner);",
            true,
        ),
        (
            "let mut owner = make(); replace_owner(&mut owner); trusted observe(&owner);",
            false,
        ),
        (
            "let mut owner = make(); let holder: Holder = { owner = &mut owner }; replace_holder(holder); trusted observe(&owner);",
            false,
        ),
        (
            "let mut owner = make(); let address = core.memory.address_of_mut<Owner>(&mut owner); opaque(); trusted observe(&owner);",
            true,
        ),
        (
            "let mut owner = make(); let address = core.memory.address_of_mut<Owner>(&mut owner); publish(address); opaque(); trusted observe(&owner);",
            false,
        ),
        (
            "let owner = make(); let mut borrowed = borrow(&owner); replace(&mut borrowed); trusted observe(borrowed);",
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

            struct Owner
            {{
                instance: Marker;
            }}

            trusted predicate live(marker: &Marker);

            trusted func make() -> Owner
                ensures(trusted live(&result.instance))
            {{
                return
                {{
                    instance = Marker {{}}
                }};
            }}

            func borrow(pos owner: &Owner) -> &Owner
            {{
                return owner;
            }}

            func observe(pos owner: &Owner)
                requires(trusted live(&owner.instance)) {{}}

            @link(name = "native")
            @symbol(name = "opaque")
            extern trusted func opaque();
            @link(name = "native")
            @symbol(name = "replace")
            extern trusted func replace(pos owner: &mut &Owner);
            @link(name = "native")
            @symbol(name = "replace_owner")
            extern trusted func replace_owner(pos owner: &mut Owner);
            @link(name = "native")
            @symbol(name = "publish")
            extern trusted func publish(pos pointer: DataPointer<Owner>);
            struct Holder
            {{
                owner: &mut Owner;
            }}

            @link(name = "native")
            @symbol(name = "replace_holder")
            extern trusted func replace_holder(pos holder: Holder);

            trusted func caller()
            {{
                {body}
            }}
        "#
        ));

        let checked = crate::test_support::source_function_lowering(&application, "caller");

        bray_testing::assert_error_free(checked.diagnostics(), valid, body);
    }
}

#[test]
fn unresolved_structured_escapes_do_not_publish_other_arguments() {
    let source = r#"
        trusted module app;

        using core.memory;

        struct Marker
        {
        }

        struct Previous
        {
            resource: DataPointer<u8>;
        }

        struct Current
        {
            marker: Marker;
            previous: Uninit<(Previous?)>;
        }

        trusted predicate live(marker: &Marker);

        trusted func make() -> Current
            ensures(trusted live(&result.marker))
        {
            return
            {
                marker = Marker {},
                previous = core.memory.uninit<(Previous?)>()
            };
        }

        @link(name = "native")
        @symbol(name = "previous")
        extern trusted func previous() -> Previous?;
        @link(name = "native")
        @symbol(name = "opaque")
        extern trusted func opaque();

        trusted func install(pos owner: &Current, pos previous: Previous?)
            requires(trusted live(&owner.marker))
            ensures(trusted live(&owner.marker))
            uses(raw_memory, unchecked_init)
        {
            let pointer = core.memory.uninit_pointer<(Previous?)>(&owner.previous);

            let permit = trusted lambda(
                pos owner: &Current,
                pos pointer: DataPointer<(Previous?)>
            )
                requires(trusted live(&owner.marker))
                ensures(
                    trusted core.memory.valid_write<(Previous?)>(pointer = pointer, count = 1),
                    trusted core.memory.aligned_for<(Previous?)>(pointer = pointer)
                )
                executes(pure, total) {};

            trusted permit(owner, pointer);
            trusted core.memory.write<(Previous?)>(pointer, previous);
        }

        func observe(pos owner: &Current)
            requires(trusted live(&owner.marker))
            executes(pure, total)
        {
        }

        trusted func caller()
        {
            let owner = make();

            trusted install(&owner, trusted previous());
            trusted opaque();
            trusted observe(&owner);
        }
    "#;

    let application = compilation(source);

    assert_lowers_without_errors(&application, "caller");
}

#[test]
fn opaque_calls_preserve_unexposed_scalar_values_only() {
    for (effect, valid) in [
        ("opaque();", true),
        ("signal();", true),
        ("replace(&mut value);", false),
        (
            "let pointer = core.memory.address_of_mut<u32>(&mut value); publish(pointer); opaque();",
            false,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            using core.atomic;
            @link(name = "native")
            @symbol(name = "opaque")
            extern trusted func opaque();
            static WORD: core.atomic.Atomic<u32> = core.atomic.initialize<u32>(0);
            func signal()
            {{
                core.atomic.store<u32, 2>(&WORD, 1);
            }}
            @link(name = "native")
            @symbol(name = "replace")
            extern trusted func replace(pos value: &mut u32);
            @link(name = "native")
            @symbol(name = "publish")
            extern trusted func publish(pos pointer: DataPointer<u32>);
            trusted func caller(pos initial: u32) -> u32
                ensures(result == initial)
            {{
                let mut value = initial;
                {effect}
                return value;
            }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, effect);
    }
}

#[test]
fn opaque_returned_borrows_revoke_possible_inputs_but_not_unpassed_owners() {
    for (observed, valid) in [("first", false), ("second", false), ("third", true)] {
        let application = compilation(&format!(
            r#"
            trusted module app;
            struct Marker
            {{
            }}
            struct Owner
            {{
                marker: Marker;
            }}
            trusted predicate live(marker: &Marker);
            trusted func make() -> Owner
                ensures(trusted live(&result.marker))
            {{
                return
                {{
                    marker = Marker {{}}
                }};
            }}
            @link(name = "native")
            @symbol(name = "choose")
            extern trusted func choose(pos first: &mut Owner, pos second: &mut Owner) -> &mut Owner;
            @link(name = "native")
            @symbol(name = "replace")
            extern trusted func replace(pos owner: &mut Owner);
            func observe(pos owner: &Owner)
                requires(trusted live(&owner.marker))
            {{
            }}
            func caller()
            {{
                let mut first = make();
                let mut second = make();
                let third = make();
                {{
                    let selected = choose(&mut first, &mut second);
                    replace(selected);
                }}
                observe(&{observed});
            }}
        "#
        ));

        let checked = crate::test_support::source_function_lowering(&application, "caller");

        bray_testing::assert_error_free(checked.diagnostics(), valid, observed);
    }
}

#[test]
fn opaque_returned_owners_keep_their_carrier_inside_optional_result_payloads() {
    for (body, valid) in [
        ("release(owner);", true),
        (
            "let fake: Owner = { storage = core.memory.uninit<[u64; 16]>(), finish = finish }; release(fake);",
            false,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;
            using core.memory;
            callable Native = @abi(c) func();
            @abi(c) func finish()
            {{
            }}
            struct Owner
            {{
                storage: Uninit<[u64; 16]>;
                finish: Native;
            }}
            trusted predicate held(owner: &Owner);
            @link(name = "native")
            @symbol(name = "fill")
            extern func fill(pos storage: &mut Uninit<[u64; 16]>);
            trusted func mark(pos owner: &Owner)
                ensures(trusted held(owner))
                executes(pure, total)
            {{
            }}
            const func present(pos owner: &(Owner?)) -> &Owner
                requires(owner matches ?_) executes(pure, total)
            {{
                return match owner
                {{
                    case ?value
                    {{
                        yield &value;
                    }}
                    case none
                    {{
                        panic("missing owner");
                    }}
                }};
            }}
            predicate optional_held(owner: &(Owner?)) = owner matches none || held(present(owner));
            const func successful(pos owner: &Result<(Owner?), u32>) -> &(Owner?)
                requires(owner matches Ok(_)) executes(pure, total)
            {{
                return match owner
                {{
                    case Ok(value) {{ yield &value; }}
                    case Error(_) {{ panic("missing success"); }}
                }};
            }}
            trusted func create(pos mode: u8) -> Result<(Owner?), u32>
                ensures(!(result matches Ok(_)) || trusted optional_held(successful(&result)))
            {{
                if mode == 1
                {{
                    return Ok(none);
                }}
                if mode == 2
                {{
                    return Error(1);
                }}
                let native: Native = finish;
                let mut storage = core.memory.uninit<[u64; 16]>();
                fill(&mut storage);
                let owner: Owner = {{ storage = storage, finish = native }};
                mark(&owner);
                return Ok(owner);
            }}
            func release(pos owner: Owner)
                requires(trusted held(&owner))
            {{
            }}
            func caller(pos mode: u8)
            {{
                match consume create(mode)
                {{
                    case Ok(optional)
                    {{
                        match consume optional
                        {{
                            case ?owner {{ {body} }}
                            case none {{}}
                        }}
                    }}
                    case Error(_) {{}}
                }}
            }}
        "#
        );

        let application = compilation(&source);

        assert!(!application.syntax_tree_result().diagnostics().has_errors(), "{source}");

        let producer = crate::test_support::source_function_lowering(&application, "create");

        assert!(!producer.diagnostics().has_errors(), "{source}: {producer:#?}");

        let checked = crate::test_support::source_function_lowering(&application, "caller");

        assert_eq!(!checked.diagnostics().has_errors(), valid, "{source}: {checked:#?}");
    }
}

#[test]
fn protected_nullable_results_carry_only_their_live_owner_witness() {
    let source = r#"
        trusted module app;
        using core.memory;

        callable Native = @abi(c) func();
        struct Owner
        {
            storage: Uninit<[u64; 16]>;
            finish: Native;
        }
        struct Envelope
        {
            mut payload: Uninit<(Owner?)>;
        }
        trusted predicate held(owner: &Owner);
        trusted func mark(pos owner: &Owner)
            ensures(trusted held(owner)) executes(pure, total)
        {
        }
        func use_owner(pos owner: Owner)
            requires(trusted held(&owner))
        {
        }
        trusted func marked(pos owner: Owner) -> Envelope
        {
            trusted mark(&owner);
            return { payload = trusted kept<(Owner?)>(owner) };
        }
        trusted func unmarked(pos owner: Owner) -> Envelope
        {
            return { payload = trusted kept<(Owner?)>(owner) };
        }
        trusted func caller_marked(pos owner: Owner)
            uses(unchecked_init)
        {
            let envelope = marked(owner);
            let optional = trusted core.memory.assume_initialized<(Owner?)>(envelope.payload);
            match consume optional
            {
                case ?value { trusted use_owner(value); }
                case none {}
            }
        }
        trusted func caller_unmarked(pos owner: Owner)
            uses(unchecked_init)
        {
            let envelope = unmarked(owner);
            let optional = trusted core.memory.assume_initialized<(Owner?)>(envelope.payload);
            match consume optional
            {
                case ?value { trusted use_owner(value); }
                case none {}
            }
        }
        trusted func caller_move_marked(pos owner: Owner)
            uses(unchecked_init)
        {
            let mut envelope = marked(owner);
            let optional = trusted core.memory.move_initialized<(Owner?)>(&mut envelope.payload);
            match consume optional
            {
                case ?value { trusted use_owner(value); }
                case none {}
            }
        }
        trusted func caller_move_unmarked(pos owner: Owner)
            uses(unchecked_init)
        {
            let mut envelope = unmarked(owner);
            let optional = trusted core.memory.move_initialized<(Owner?)>(&mut envelope.payload);
            match consume optional
            {
                case ?value { trusted use_owner(value); }
                case none {}
            }
        }
    "#;

    let application = compilation(&[source, crate::test_support::CLEANUP_TAKEOVER_SOURCE].concat());

    for (name, valid) in [("caller_unmarked", false), ("caller_move_unmarked", false)] {
        let checked = crate::test_support::source_function_lowering(&application, name);

        bray_testing::assert_error_free(checked.diagnostics(), valid, name);

        if !valid {
            assert!(
                checked
                    .diagnostics()
                    .by_kind(DiagnosticKind::CheckingTrustedObligationNotProven)
                    .next()
                    .is_some(),
                "{name}: {:#?}",
                checked.diagnostics()
            );
        }
    }
}

#[test]
fn returned_shared_views_do_not_freeze_mutable_referents() {
    for (input, subject) in [("Owner", "borrowed"), ("Holder", "&borrowed.current")] {
        let observed = subject.replace("borrowed", "result");

        let source = format!(
            r#"
            trusted module app;
            using core.atomic;
            struct Owner
            {{
                value: core.atomic.Atomic<u32>;
            }}
            struct Holder
            {{
                current: Owner;
                label: u32;
            }}
            trusted predicate observed(owner: &Owner);
            @link(name = "native")
            @symbol(name = "selected")
            extern trusted func selected(pos owner: &{input}) -> &{input}
                ensures(trusted observed({observed})) executes(pure, total);
            @link(name = "native")
            @symbol(name = "change")
            extern func change();
            func observe(pos owner: &Owner)
                requires(trusted observed(owner)) executes(pure, total) {{}}
            func caller(pos owner: &{input})
            {{
                let borrowed = selected(owner);
                change();
                trusted observe({subject});
            }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::CheckingTrustedObligationNotProven,
        );
    }
}

#[test]
fn opaque_calls_preserve_whole_unexposed_values_only_without_indirect_storage() {
    for (field, exposure, parameter, argument, valid) in [
        ("u64", "", "", "", true),
        ("(u64, bool)", "", "", "", true),
        ("u64", "", "pos owner: &mut Owner", "&mut owner", false),
        (
            "u64",
            "let escaped = core.memory.address_of_mut<Owner>(&mut owner); publish(escaped);",
            "",
            "",
            false,
        ),
        ("DataPointer<u8>", "", "", "", false),
        ("Uninit<u64>", "", "", "", true),
        ("core.atomic.Atomic<u64>", "", "", "", true),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.atomic;

            using core.memory;
            struct Owner
            {{
                mut value: {field};
            }}
            trusted predicate acquired(owner: &Owner);
            @link(name = "native")
            @symbol(name = "acquire")
            trusted extern func acquire() -> Owner
                ensures(trusted acquired(&result));
            @link(name = "native")
            @symbol(name = "opaque")
            extern func opaque({parameter});
            @link(name = "native")
            @symbol(name = "publish")
            extern func publish(pos pointer: DataPointer<Owner>);
            func inspect(pos owner: &Owner)
                requires(trusted acquired(owner))
                executes(pure, total)
            {{
            }}
            trusted func run()
            {{
                let mut owner = acquire();
                {exposure}
                opaque({argument});
                trusted inspect(&owner);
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

#[test]
fn opaque_calls_change_atomic_storage_behind_input_shared_borrows() {
    for (field, call, valid) in [
        ("core.atomic.Atomic<u32>", "change();", false),
        ("core.atomic.Atomic<u32>", "", true),
        ("u32", "change();", true),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.atomic;

            struct Owner
            {{
                value: {field};
            }}

            trusted predicate observed(owner: &Owner);

            @link(name = "native")
            @symbol(name = "change")
            extern func change();

            func observe(pos owner: &Owner)
                requires(trusted observed(owner)) {{}}

            func caller(pos owner: &Owner)
                requires(trusted observed(owner))
            {{
                {call}
                trusted observe(owner);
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
