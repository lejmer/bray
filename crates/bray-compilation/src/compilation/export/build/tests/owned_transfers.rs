use super::fixtures::{compilation, compilation_from_sources, execution_consumer};

#[test]
fn matching_a_returned_choice_relies_only_on_its_proven_shape() {
    let declarations = r#"
        trusted module api;
        struct Marker {}
        union Choice<T> { Value(pos value: T); Empty; }
        trusted predicate held(owner: &Marker);
        trusted func make() -> Marker ensures(trusted held(&result)) executes(total) { return Marker {}; }
        func inspect(pos value: &Marker) requires(trusted held(value)) {}
        func empty(pos mut value: Choice<Marker>) -> Choice<Marker> ensures(result matches .Empty) executes(total)
        { value = .Empty; return value; }
        func replace(pos mut value: Choice<Marker>) -> Choice<Marker> requires(value matches .Empty)
        { value = .Value(Marker {}); return value; }
    "#;

    let provider = compilation(declarations);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (call, valid, ensures_empty) in [
        ("api.empty(.Value(api.make()))", true, true),
        ("api.replace(.Empty)", false, false),
    ] {
        let completion = if ensures_empty {
            "ensures(result == 73) executes(total)"
        } else {
            ""
        };

        let source = format!(
            r#"
            module app;
            using api;
            func caller(pos take: bool) -> i32 {completion}
            {{
                let result = {call};
                match consume result
                {{
                    case .Value(value) {{ trusted api.inspect(&value); return 19; }}
                    case .Empty {{ return 73; }}
                }}
            }}
        "#
        );

        for imported in [false, true] {
            let consumer = if imported {
                execution_consumer(
                    &provider,
                    &source
                        .replace("using api;", "using example.package.api;")
                        .replace("api.", "example.package.api."),
                )
            } else {
                compilation_from_sources([declarations, source.as_str()])
            };

            let diagnostics = consumer.check_diagnostics();

            assert_eq!(
                !diagnostics.has_errors(),
                valid,
                "{call}, imported={imported}: {}",
                super::fixtures::diagnostic_messages(diagnostics)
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
fn published_nullable_payloads_survive_consumed_results_and_opaque_calls() {
    let created = r#"
                let mut owner = match consume api.make(flag)
                {
                    case Ok(value) { yield value; }
                    case Error(status) { return status; }
                };
    "#;

    let branch = r#"
                if api.opaque() != 0
                {
                    trusted api.take(owner);
                    return 1;
                }

                trusted api.take(owner);
    "#;

    for guard in ["!(result matches Ok(_))", "result matches Error(_)"] {
        for (published, setup, body, valid) in [
            (
                false,
                created,
                "_ = api.opaque();\n                trusted api.take(owner);",
                true,
            ),
            (true, created, "trusted api.take(owner);", true),
            (
                true,
                created,
                "_ = api.opaque();\n                trusted api.take(owner);",
                true,
            ),
            (true, created, branch, true),
            (
                true,
                "let owner: api.Owner? = api.Owner\n                {\n                    value = 0\n                };",
                "trusted api.take(owner);",
                false,
            ),
            (
                true,
                created,
                "owner = api.Owner\n                {\n                    value = 1\n                };\n                trusted api.take(owner);",
                false,
            ),
            (true, "let owner: api.Owner? = none;", "trusted api.take(owner);", true),
        ] {
            let publication = if published {
                "publish(&owner);"
            } else {
                ""
            };

            let declarations = format!(
                r#"
            trusted module api;

            struct Owner
            {{
                value: u32;
            }}

            trusted predicate owned(owner: &Owner);

            predicate optional_owned(owner: &(Owner?)) = owner matches none || owned(owner = present(owner));

            const func present(pos owner: &(Owner?)) -> &Owner
                requires(owner matches ?_)
                executes(pure, total)
            {{
                return match owner
                {{
                    case ?value {{ yield &value; }}
                    case none {{ panic("missing owner"); }}
                }};
            }}

            const func created(pos owner: &Result<(Owner?), u32>) -> &(Owner?)
                requires(owner matches Ok(_))
                executes(pure, total)
            {{
                return match owner
                {{
                    case Ok(value) {{ yield &value; }}
                    case Error(_) {{ panic("failed creation"); }}
                }};
            }}

            trusted func publish(pos owner: &Owner)
                ensures(trusted owned(owner = owner))
                executes(pure, total)
            {{
            }}

            trusted func make(pos flag: bool) -> Result<(Owner?), u32>
                ensures({guard} || trusted optional_owned(owner = created(&result)))
            {{
                if flag
                {{
                    let owner: Owner =
                    {{
                        value = 0
                    }};

                    {publication}
                    return Ok(owner);
                }}

                return Error(1);
            }}

            func take(pos owner: Owner?)
                requires(trusted optional_owned(owner = &owner))
            {{
            }}

            @link(name = "native")
            @symbol(name = "opaque")
            extern func opaque() -> u32;
        "#
            );

            let provider = compilation(&declarations);

            assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

            let source = format!(
                r#"
            module app;

            using api;

            func caller(pos flag: bool) -> u32
            {{
                {setup}
                {body}
                return 0;
            }}
        "#
            );

            for imported in [false, true] {
                let application = if imported {
                    execution_consumer(
                        &provider,
                        &source
                            .replace("using api;", "using example.package.api;")
                            .replace("api.", "example.package.api."),
                    )
                } else {
                    compilation_from_sources([declarations.as_str(), &source])
                };

                let diagnostics = application.check_diagnostics();

                assert_eq!(
                    !diagnostics.has_errors(),
                    valid,
                    "guard={guard}, published={published}, imported={imported}: {source}\n{diagnostics:#?}"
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
}

#[test]
fn produced_owned_results_survive_enclosing_scope_cleanup() {
    for complex in [false, true] {
        for (region, transfer) in [("", "yield"), ("loop", "break"), ("return", "return")] {
            if complex && transfer == "return" {
                continue;
            }

            for (guard, cleanup, created, valid) in [
                ("", "", "api.create()", true),
                ("let guard = api.Guard\n{\n};", "", "api.create()", true),
                ("let guard = api.Guard\n{\n};", "release();", "api.create()", true),
                (
                    "let guard = api.Guard\n{\n};",
                    "release();",
                    "api.Worker\n{\n    marker = api.Marker {}\n}",
                    false,
                ),
            ] {
                let extra_variants = if complex {
                    "Created(pos owner: Worker);\nBacking;"
                } else {
                    ""
                };

                let declarations = format!(
                    r#"
            trusted module api;

            struct Marker
            {{
            }}

            struct Worker
            {{
                marker: Marker;
            }}

            trusted predicate live(owner: &Marker);

            trusted func create() -> Worker
                ensures(trusted live(owner = &result.marker))
            {{
                return
                {{
                    marker = Marker {{}}
                }};
            }}

            @link(name = "native")
            @symbol(name = "release")
            extern func release();

            struct Guard
            {{
                destruct()
                {{
                    {cleanup}
                }}
            }}

            union Choice
            {{
                Existing(pos owner: Worker);
                Empty;
                {extra_variants}
            }}

            func inspect(pos owner: &Worker)
                requires(trusted live(owner = &owner.marker))
            {{
            }}
        "#
                );

                let provider = compilation(&declarations);

                assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

                let source = format!(
                    r#"
            module app;

            using api;

            func caller(pos branch: bool, pos other: bool, pos third: bool)
            {{
                let selected: api.Choice = {region}
                {{
                    {guard}
                    {transfer} if branch
                    {{
                        yield api.Choice.Existing({created});
                    }}
                    else
                    {{
                        yield api.Choice.Empty;
                    }};
                }};

                match consume selected
                {{
                    case api.Choice.Existing(owner)
                    {{
                        trusted api.inspect(&owner);
                    }}
                    case api.Choice.Empty
                    {{
                    }}
                }}
            }}
        "#
                );

                let source = if complex {
                    source
                        .replace(
                            "yield api.Choice.Empty;",
                            &format!(
                                r#"
                yield if other
                {{
                    yield api.Choice.Created({created});
                }}
                else
                {{
                    yield if third
                    {{
                        yield api.Choice.Empty;
                    }}
                    else
                    {{
                        yield api.Choice.Backing;
                    }};
                }};
            "#
                            ),
                        )
                        .replace(
                            "case api.Choice.Empty",
                            r#"
                    case api.Choice.Created(owner)
                    {
                        trusted api.inspect(&owner);
                    }
                    case api.Choice.Backing
                    {
                    }
                    case api.Choice.Empty"#,
                        )
                } else {
                    source
                };

                let source = if transfer == "return" {
                    format!(
                        r#"
                module app;

                using api;

                func caller(pos branch: bool, pos other: bool, pos third: bool) -> api.Worker
                    ensures(trusted api.live(owner = &result.marker))
                {{
                    {guard}
                    return {created};
                }}
            "#
                    )
                } else {
                    source
                };

                for imported in [false, true] {
                    let application = if imported {
                        execution_consumer(
                            &provider,
                            &source
                                .replace("using api;", "using example.package.api;")
                                .replace("api.", "example.package.api."),
                        )
                    } else {
                        compilation_from_sources([declarations.as_str(), source.as_str()])
                    };

                    let diagnostics = application.check_diagnostics();

                    bray_testing::assert_error_free(
                        diagnostics,
                        valid,
                        format_args!(
                            "complex={complex}, region={region}, guard={guard}, cleanup={cleanup}, imported={imported}: {source}"
                        ),
                    );

                    if valid {
                        let lowered = crate::test_support::source_function_lowering(&application, "caller");

                        assert!(!lowered.diagnostics().has_errors(), "{lowered:#?}");
                        assert!(lowered.value().is_some(), "valid composition produces MIR: {lowered:#?}");
                    } else {
                        bray_testing::assert_goal_state_diagnostic_kind(
                            diagnostics,
                            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn caught_nullable_results_preserve_container_evidence() {
    for asynchronous in [false, true] {
        let declarations = r#"
        trusted module api;

        struct Marker
        {
        }

        struct Worker
        {
            marker: Marker;
        }

        trusted predicate optional(owner: &(Worker?));
        @link(name = "native")
        @symbol(name = "may_fail")
        extern func may_fail();

        trusted func create() -> Worker?
            ensures(trusted optional(owner = &result))
        {
            may_fail();

            let owner: Worker =
            {
                marker = Marker {}
            };

            return owner;
        }

        func take(pos owner: Worker?)
            requires(owner matches ?_, trusted optional(owner = &owner))
        {
        }
    "#;

        let declarations = if asynchronous {
            declarations.replace("trusted func create()", "trusted async func create()")
        } else {
            declarations.to_owned()
        };

        let provider = compilation(&declarations);

        assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

        for (name, setup, valid) in [
            ("direct", "let value = api.create();", true),
            (
                "caught",
                r#"
            let caught = catch api.create();
            let value = match consume caught
            {
                case Ok(owner)
                {
                    yield owner;
                }
                case Error(_)
                {
                    return;
                }
            };
        "#,
                true,
            ),
            (
                "fabricated",
                r#"
            let owner: api.Worker =
            {
                marker = api.Marker {}
            };
            let value: api.Worker? = owner;
        "#,
                false,
            ),
        ] {
            let source = format!(
                r#"
            module app;

            using api;

            func caller()
            {{
                {setup}
                if value matches none
                {{
                    return;
                }}

                trusted api.take(value);
            }}
        "#
            );

            let source = if asynchronous {
                source
                    .replace("func caller()", "async func caller()")
                    .replace("api.create()", "await api.create()")
            } else {
                source
            };

            for imported in [false, true] {
                let application = if imported {
                    execution_consumer(
                        &provider,
                        &source
                            .replace("using api;", "using example.package.api;")
                            .replace("api.", "example.package.api."),
                    )
                } else {
                    compilation_from_sources([declarations.as_str(), source.as_str()])
                };

                let diagnostics = application.check_diagnostics();

                bray_testing::assert_error_free(
                    diagnostics,
                    valid,
                    format_args!("{name}, asynchronous={asynchronous}, imported={imported}: {source}"),
                );

                if valid {
                    let lowered = crate::test_support::source_function_lowering(&application, "caller");

                    assert!(!lowered.diagnostics().has_errors(), "{lowered:#?}");
                    assert!(lowered.value().is_some(), "{lowered:#?}");
                } else {
                    bray_testing::assert_goal_state_diagnostic_kind(
                        diagnostics,
                        bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
                    );
                }
            }
        }
    }
}

#[test]
fn values_moved_out_of_a_consumed_owner_do_not_depend_on_it() {
    // The future moved out of `pending` carries only its own dependencies. Destroying the
    // consumed owner at exit must not count as storage that the future depends on.
    let source = r#"
        module app;

        using std.memory;

        struct Holder
        {
            mut pending: Future<unit>?;

            destruct() {}

            async consume mut func take() -> Future<unit>
            {
                match consume std.memory.replace(&mut self.pending, none)
                {
                    case ?pending { return pending; }
                    case none { panic("taken twice"); }
                }
            }
        }
    "#;

    let application = super::fixtures::memory_library_compilation([source]);

    assert!(
        application.check_diagnostics().is_empty(),
        "{:#?}",
        application.check_diagnostics()
    );
}

#[test]
fn ending_a_mutable_view_preserves_an_independent_borrowed_owner() {
    let declarations = r#"trusted module api;

struct Marker
{
}

struct Owner
{
    mut marker: Marker;
}

trusted predicate acquired(owner: &Marker);
predicate retained(owner: &Owner) = acquired(owner = &owner.marker);

trusted predicate held(owner: &Marker);

struct Lease
{
    marker: Marker;

    destruct()
    {
    }
}

trusted func acquire() -> Lease
    ensures(trusted held(owner = &result.marker))
{
    return
    {
        marker = Marker {}
    };
}

struct Entries
{
    mut counter: u32;
}

struct Anchor
{
    mut entries: Entries;
    owner: &Owner;
    lease: &Lease;
}

predicate access(owner: &Anchor) = retained(owner = owner.owner) && held(owner = &owner.lease.marker);

trusted func arena_anchor(pos owner: &Owner, pos lease: &Lease) -> Anchor
    requires(trusted retained(owner = owner), trusted held(owner = &lease.marker))
    ensures(trusted retained(owner = owner), trusted access(owner = &result))
{
    return
    {
        owner = owner,
        lease = lease,
        entries =
        {
            counter = 0
        }
    };
}

trusted func entries(pos anchor: &mut Anchor) -> &mut Entries
    requires(trusted access(owner = &anchor.*))
    ensures(trusted access(owner = &anchor.*))
{
    return &mut anchor.entries;
}

trusted func update(pos entries: &mut Entries, pos owner: &Owner)
    requires(trusted retained(owner = owner))
    ensures(trusted retained(owner = owner))
{
    entries.counter += 1;
}

func inspect(pos owner: &Owner)
    requires(trusted retained(owner = owner))
{
}

async func pause()
{
}
"#;

    let provider = compilation(declarations);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (repeats, mutation, asynchronous) in [
        (false, false, false),
        (true, false, false),
        (false, false, true),
        (true, false, true),
        (false, true, false),
        (false, true, true),
    ] {
        let repeat = if repeats {
            "while"
        } else {
            "if"
        };

        let mode = if mutation {
            "&mut "
        } else {
            "&"
        };

        let asynchronous = if asynchronous {
            "async "
        } else {
            ""
        };

        let suspension = if asynchronous.is_empty() {
            ""
        } else {
            "await api.pause();"
        };

        let mutate = if mutation {
            "owner.marker = api.Marker {};"
        } else {
            ""
        };

        let source = format!(
            r#"
            module app;

            using api;

            {asynchronous}func caller(pos owner: {mode}api.Owner, pos again: bool)
                requires(trusted api.retained(owner = &owner.*))
            {{
                {repeat} again
                {{
                    let request: u32 =
                    {{
                        let lease = api.acquire();
                        let mut anchor = trusted api.arena_anchor(&owner.*, &lease);
                        let current = trusted api.entries(&mut anchor);
                        trusted api.update(current, &owner.*);
                        {suspension}
                        yield 0;
                    }};

                    {mutate}
                    trusted api.inspect(&owner.*);
                }}
            }}
        "#
        );

        for imported in [false, true] {
            let application = if imported {
                execution_consumer(
                    &provider,
                    &source
                        .replace("using api;", "using example.package.api;")
                        .replace("api.", "example.package.api."),
                )
            } else {
                compilation_from_sources([declarations, source.as_str()])
            };

            let diagnostics = application.check_diagnostics();

            assert_eq!(
                !diagnostics.has_errors(),
                !mutation,
                "repeats={repeats}, mutation={mutation}, async={asynchronous}, imported={imported}: {source}\n{diagnostics:#?}"
            );

            if mutation {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
                );
            } else {
                let lowered = crate::test_support::source_function_lowering(&application, "caller");

                assert!(!lowered.diagnostics().has_errors(), "{lowered:#?}");
                assert!(lowered.value().is_some(), "{lowered:#?}");
            }
        }
    }
}
