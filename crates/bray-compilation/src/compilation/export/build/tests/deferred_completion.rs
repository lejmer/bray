use super::fixtures::execution_consumer;

const API: &str = r"
    trusted module api;

    using core.memory;

    struct Marker {}

    extern func external();

    struct Cell
    {
        mut value: u32;
    }

    func opaque_cell(pos value: &Cell) -> Future<&Cell>
    {
        return pass<&Cell>(value);
    }

    struct State
    {
        mut count: u32;
    }

    struct StateIncident
    {
        state: &State;
    }

    struct ReportOnExit
    {
        state: &State;

        enter() -> &State
        {
            return self.state;
        }

        exit(pos state: &State) -> Result<unit, StateIncident>
        {
            return Error(StateIncident { state = state });
        }
    }

    async func retain_state_in_report(pos state: &State, pos cell: &Cell) -> Result<&Cell, bool>
    {
        let reporter = ReportOnExit { state = state };

        _ = with loan = reporter
        {
            return Ok(cell);
        };

        return Ok(cell);
    }

    trusted predicate unchanged(owner: &State);

    trusted func marked_state() -> State
        ensures(trusted unchanged(owner = &result))
    {
        return { count = 0 };
    }

    func observe_state(pos value: &State)
        requires(trusted unchanged(owner = value))
    {
    }

    async func change_state(pos mut value: State) -> State
    {
        value.count += 1;
        return value;
    }

    extern func mutate_state(pos value: &mut State);

    async func opaque_change_state(pos mut value: State) -> State
    {
        mutate_state(&mut value);
        return value;
    }

    struct Permit
    {
        id: u32;
    }

    trusted predicate permitted(id: u32);

    trusted func permission() -> Permit
        ensures(trusted permitted(id = result.id))
    {
        return { id = 1 };
    }

    func inspect_permission(pos id: u32)
        requires(trusted permitted(id = id))
    {
    }

    async func discard<T>(pos value: T)
        with(disposable<T>())
    {
    }

    async func maybe<T>(pos value: T, pos keep: bool) -> T?
        with(disposable<T>())
    {
        if keep
        {
            return value;
        }

        return none;
    }

    async func maybe_fresh(pos value: Permit, pos keep: bool) -> Permit?
    {
        if keep
        {
            return value;
        }

        let fresh: Permit = { id = 2 };

        return fresh;
    }

    trusted predicate held(owner: &Marker);

    trusted func make() -> Marker
        ensures(trusted held(owner = &result))
    {
        return Marker {};
    }

    func observe(pos value: &Marker)
        requires(trusted held(owner = value))
    {
    }

    async func pass<T>(pos value: T) -> T
    {
        return value;
    }

    async func task_result<T>(pos value: T, pos cancel: bool) -> RunResult<T>
    {
        let task = pass<T>(value).start();

        if cancel
        {
            return await task.cancel();
        }

        return await task.join();
    }

    func opaque(pos value: Marker) -> Future<Marker>
    {
        return pass<Marker>(value);
    }

    async func fresh_result() -> Marker
    {
        return make();
    }

    func returned_fresh_frame() -> Future<Marker>
    {
        return fresh_result();
    }

    async func other<T>(pos value: T) -> T
    {
        return value;
    }

    async func touch<T>(pos value: T, pos state: &mut State) -> T
    {
        state.count += 1;
        return value;
    }

    func forward<T>(pos value: T) -> T
    {
        return value;
    }

    async func choose_pending<T>(pos left: Future<T>, pos right: Future<T>, pos first: bool) -> Future<T>
    {
        if first
        {
            return left;
        }

        return right;
    }

    func stop() -> never
    {
        loop {}
    }

    async func only<T>(pos value: T, pos run: bool) -> T
    {
        if run
        {
            return value;
        }

        stop();
    }

    func observe_reference(pos value: &u32) {}

    struct Address
    {
        marker: Marker;
        pointer: DataPointer<u32>;
    }

    trusted func address(pos value: &u32) -> Address
        ensures(
            trusted held(owner = &result.marker),
            trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1)
        )
    {
        return
        {
            marker = Marker {},
            pointer = core.memory.address_of<u32>(value)
        };
    }

    func observe_address(pos value: &Address)
        requires(trusted core.memory.valid_read<u32>(pointer = value.pointer, count = 1))
    {
    }

    func observe_independent(pos value: &Address)
        requires(trusted held(owner = &value.marker))
    {
    }
    struct Box<T>
    {
        value: T;
    }

    func boxed<T>(pos value: T) -> Box<T>
    {
        return
        {
            value = value
        };
    }

    async func swap<T>(pos left: T, pos right: T) -> (T, T)
    {
        return (right, left);
    }

    trusted predicate sealed(owner: &Box<Marker>);

    trusted func seal() -> Box<Marker>
        ensures(trusted sealed(owner = &result))
    {
        return
        {
            value = Marker {}
        };
    }

    async func optional_extract(pos value: Box<Marker>, pos take: bool) -> Marker?
        ensures(take || result matches none)
    {
        if take
        {
            return value.value;
        }

        return none;
    }

    async func code_extract(pos value: Box<Marker>, pos code: u32) -> Marker?
        ensures(code == 0 || result matches none)
    {
        if code == 0
        {
            return value.value;
        }

        return none;
    }

    trusted async func real_marker(pos value: r64) -> Marker
        when(value == value)
        {
            ensures(trusted held(owner = &result))
        }
    {
        return Marker {};
    }

    trusted async func real_pair(pos left: r64, pos right: r64) -> Marker
        when(left == right)
        {
            ensures(trusted held(owner = &result))
        }
    {
        return Marker {};
    }

    union Envelope<T>
    {
        Stored(pos value: T);
        Empty;
    }

    func staged<T>(pos value: T, ignored: bool = false) -> T
    {
        return value;
    }

    struct Flag
    {
        value: bool;
    }

    async func flag_marker(pos flag: Flag) -> Marker
        requires(flag.value)
        ensures(trusted held(owner = &result))
    {
        return make();
    }

";

const CASES: &[(&str, &str, bool)] = &[
    (
        "task_opaque_body_mutation_retires_input_evidence",
        r"let task = api.opaque_change_state(api.marked_state()).start(); let value = try await task.join(); api.observe_state(&value);",
        false,
    ),
    (
        "forwarded_task_cannot_create_witness",
        r"let task = api.pass<api.Marker>(api.Marker {}).start(); let forwarded = api.forward<Task<api.Marker>>(task); let value = try await forwarded.join(); api.observe(&value);",
        false,
    ),
    (
        "normal_reference_releases_frame_borrow",
        r"let cell: api.Cell = { value = 1 }; let result = { let mut state: api.State = { count = 0 }; let pending = if choice { yield api.touch<&api.Cell>(&cell, &mut state); } else { yield api.pass<&api.Cell>(&cell); }; yield await pending; }; _ = result.value;",
        true,
    ),
    (
        "task_reference_releases_frame_borrow",
        r"let cell: api.Cell = { value = 1 }; let outcome = { let mut state: api.State = { count = 0 }; let pending = if choice { yield api.touch<&api.Cell>(&cell, &mut state); } else { yield api.opaque_cell(&cell); }; let task = pending.start(); yield await task.join(); }; match consume outcome { case Completed(value) { _ = value.value; } case Panicked(report) {} case Cancelled {} }",
        true,
    ),
    (
        "opaque_await_preserves_report_borrow",
        r"
            let cell: api.Cell = { value = 1 };

            let result =
            {
                let state: api.State = { count = 0 };

                let pending = if choice
                {
                    yield api.retain_state_in_report(&state, &cell);
                }
                else
                {
                    yield api.pass<Result<&api.Cell, bool>>(Ok(&cell));
                };

                yield await pending;
            };

            _ = result;
        ",
        false,
    ),
    (
        "task_pending_permission_unavailable",
        r"let permit = api.permission(); let id = permit.id; let pending = if choice { yield api.pass<api.Permit>(permit); } else { yield api.other<api.Permit>(api.Permit { id = id }); }; let task = pending.start(); if choice { api.inspect_permission(id); }",
        false,
    ),
    (
        "task_join_opaque_reference_live",
        r"let cell: api.Cell = { value = 1 }; let task = api.opaque_cell(&cell).start(); let result = try await task.join(); _ = result.value;",
        true,
    ),
    (
        "task_join_opaque_reference_mutation",
        r"let mut cell: api.Cell = { value = 1 }; let task = api.opaque_cell(&cell).start(); let result = try await task.join(); cell.value = 2; _ = result.value;",
        false,
    ),
    (
        "task_cancel_opaque_reference_live",
        r"let cell: api.Cell = { value = 1 }; let task = api.opaque_cell(&cell).start(); let result = try await task.cancel(); _ = result.value;",
        true,
    ),
    (
        "task_cancel_opaque_reference_mutation",
        r"let mut cell: api.Cell = { value = 1 }; let task = api.opaque_cell(&cell).start(); let result = try await task.cancel(); cell.value = 2; _ = result.value;",
        false,
    ),
    (
        "task_join_reference_escape",
        r"let result = { let cell: api.Cell = { value = 1 }; let task = api.pass<&api.Cell>(&cell).start(); yield try await task.join(); }; _ = result.value;",
        false,
    ),
    (
        "task_join_reference_mutation",
        r"let mut cell: api.Cell = { value = 1 }; let task = api.pass<&api.Cell>(&cell).start(); let result = try await task.join(); cell.value = 2; _ = result.value;",
        false,
    ),
    (
        "task_join_reference_live",
        r"let cell: api.Cell = { value = 1 }; let task = api.pass<&api.Cell>(&cell).start(); let result = try await task.join(); _ = result.value;",
        true,
    ),
    (
        "task_join_reference_match_escape",
        r"let outcome = { let cell: api.Cell = { value = 1 }; let task = api.pass<&api.Cell>(&cell).start(); yield await task.join(); }; match consume outcome { case Completed(result) { _ = result.value; } case Panicked(report) {} case Cancelled {} }",
        false,
    ),
    (
        "task_join_opaque_reference_escape",
        r"let result = { let cell: api.Cell = { value = 1 }; let task = api.opaque_cell(&cell).start(); yield try await task.join(); }; _ = result.value;",
        false,
    ),
    (
        "task_cancel_reference_escape",
        r"let result = { let cell: api.Cell = { value = 1 }; let task = api.pass<&api.Cell>(&cell).start(); yield try await task.cancel(); }; _ = result.value;",
        false,
    ),
    (
        "task_cancel_reference_mutation",
        r"let mut cell: api.Cell = { value = 1 }; let task = api.pass<&api.Cell>(&cell).start(); let result = try await task.cancel(); cell.value = 2; _ = result.value;",
        false,
    ),
    (
        "task_cancel_reference_live",
        r"let cell: api.Cell = { value = 1 }; let task = api.pass<&api.Cell>(&cell).start(); let result = try await task.cancel(); _ = result.value;",
        true,
    ),
    (
        "task_cancel_reference_match_escape",
        r"let outcome = { let cell: api.Cell = { value = 1 }; let task = api.pass<&api.Cell>(&cell).start(); yield await task.cancel(); }; match consume outcome { case Completed(result) { _ = result.value; } case Panicked(report) {} case Cancelled {} }",
        false,
    ),
    (
        "task_cancel_opaque_reference_escape",
        r"let result = { let cell: api.Cell = { value = 1 }; let task = api.opaque_cell(&cell).start(); yield try await task.cancel(); }; _ = result.value;",
        false,
    ),
    (
        "task_forwarded_reference_escape",
        r"let outcome = { let cell: api.Cell = { value = 1 }; yield await api.task_result<&api.Cell>(&cell, choice); }; match consume outcome { case Completed(result) { _ = result.value; } case Panicked(report) {} case Cancelled {} }",
        false,
    ),
    (
        "task_forwarded_reference_live",
        r"let cell: api.Cell = { value = 1 }; let outcome = await api.task_result<&api.Cell>(&cell, choice); match consume outcome { case Completed(result) { _ = result.value; } case Panicked(report) {} case Cancelled {} }",
        true,
    ),
    (
        "opaque_future_fabricated_after_completion",
        r"let pending = if choice { yield api.pass<api.Marker>(api.make()); } else { yield api.opaque(api.Marker {}); };let value = await pending;if !choice { api.observe(&value); }",
        false,
    ),
    (
        "opaque_task_fabricated_after_completion",
        r"let pending = if choice { yield api.pass<api.Marker>(api.make()); } else { yield api.opaque(api.Marker {}); };let task = pending.start(); let value = try await task.join();if !choice { api.observe(&value); }",
        false,
    ),
    (
        "returned_task_outcome_fabricated",
        r"let result = await api.task_result(api.Marker {}, choice);
            if let RunResult.Completed(value) = result { api.observe(&value); }",
        false,
    ),
    (
        "unknown_alternative",
        r"let pending = if choice { yield api.pass<api.Marker>(api.make()); } else { yield api.opaque(api.Marker {}); }; let value = await pending; api.observe(&value);",
        false,
    ),
    (
        "unknown_selected",
        r"let pending = if choice { yield api.pass<api.Marker>(api.make()); } else { yield api.opaque(api.Marker {}); }; if !choice { let value = await pending; api.observe(&value); }",
        false,
    ),
    (
        "unknown_mutated_selector",
        r"let mut selected = choice; let pending = if selected { yield api.pass<api.Marker>(api.make()); } else { yield api.opaque(api.Marker {}); }; selected = true; let value = await pending; api.observe(&value);",
        false,
    ),
    (
        "copied_guard_normal",
        r"let mut run = choice; let pending = api.only<api.Marker>(api.Marker {}, run); run = false; let value = await pending; api.observe(&value);",
        false,
    ),
    (
        "copied_guard_inactive",
        r"let mut take = false; let pending = api.optional_extract(api.seal(), take); take = true; _ = await pending;",
        true,
    ),
    (
        "both_fabricated",
        r"let pending = if choice { yield api.pass<api.Marker>(api.Marker {}); } else { yield api.other<api.Marker>(api.Marker {}); }; let value = await pending; api.observe(&value);",
        false,
    ),
    (
        "left_fabricated",
        r"let pending = if choice { yield api.pass<api.Marker>(api.Marker {}); } else { yield api.other<api.Marker>(api.make()); }; let value = await pending; api.observe(&value);",
        false,
    ),
    (
        "right_fabricated",
        r"let pending = if choice { yield api.pass<api.Marker>(api.make()); } else { yield api.other<api.Marker>(api.Marker {}); }; let value = await pending; api.observe(&value);",
        false,
    ),
    (
        "selected_fabrication",
        r"let pending = if choice { yield api.pass<api.Marker>(api.make()); } else { yield api.other<api.Marker>(api.Marker {}); }; if !choice { let value = await pending; api.observe(&value); }",
        false,
    ),
    (
        "dormant",
        r"let pending: Future<api.Marker> = if choice { yield api.pass<api.Marker>(api.make()); } else { yield api.only<api.Marker>(api.make(), false); };",
        true,
    ),
    (
        "diverging_or_fabrication",
        r"let pending = if choice { yield api.only<api.Marker>(api.make(), false); } else { yield api.only<api.Marker>(api.Marker {}, true); }; let value = await pending; api.observe(&value);",
        false,
    ),
    (
        "mutated_selector_fabrication",
        r"let mut selected = choice; let pending = if selected { yield api.pass<api.Marker>(api.make()); } else { yield api.other<api.Marker>(api.Marker {}); }; selected = true; let value = await pending; api.observe(&value);",
        false,
    ),
    (
        "address_expired",
        r"let value = { let payload: u32 = 4; let pending = if choice { yield api.pass<api.Address>(api.address(&payload)); } else { yield api.other<api.Address>(api.address(&payload)); }; yield await pending; }; api.observe_address(&value);",
        false,
    ),
    (
        "borrow_live",
        r"let payload: u32 = 4; let value = { let mut state: api.State = { count = 0 }; let pending = if choice { yield api.touch<&u32>(&payload, &mut state); } else { yield api.touch<&u32>(&payload, &mut state); }; yield await pending; }; api.observe_reference(value);",
        true,
    ),
    (
        "borrow_expired",
        r"let value = { let payload: u32 = 4; let pending = if choice { yield api.pass<&u32>(&payload); } else { yield api.other<&u32>(&payload); }; yield await pending; }; api.observe_reference(value);",
        false,
    ),
    (
        "swap_fabrication",
        r"let pending = if choice { yield api.swap<api.Marker>(api.make(), api.Marker {}); } else { yield api.swap<api.Marker>(api.make(), api.Marker {}); }; let (left, right) = await pending; api.observe(&left);",
        false,
    ),
    (
        "inactive_partial",
        r"let pending = if choice { yield api.optional_extract(api.seal(), false); } else { yield api.optional_extract(api.seal(), false); }; _ = await pending;",
        true,
    ),
    (
        "dormant_partial",
        r"let pending = if choice { yield api.optional_extract(api.seal(), true); } else { yield api.optional_extract(api.seal(), true); };",
        true,
    ),
    (
        "task_cancel_fabrication",
        r"let task = api.pass<api.Marker>(api.Marker {}).start(); let value = try await task.cancel(); api.observe(&value);",
        false,
    ),
    (
        "task_unknown_alternative",
        r"let pending = if choice { yield api.pass<api.Marker>(api.make()); } else { yield api.opaque(api.Marker {}); }; let task = pending.start(); let value = try await task.join(); api.observe(&value);",
        false,
    ),
    (
        "owned_body_mutation",
        r"let value = await api.change_state(api.marked_state()); api.observe_state(&value);",
        false,
    ),
    (
        "selected_body_mutation",
        r"let pending = if choice { yield api.pass<api.State>(api.marked_state()); } else { yield api.change_state(api.marked_state()); }; let value = await pending; api.observe_state(&value);",
        false,
    ),
    (
        "task_owned_body_mutation",
        r"let task = api.change_state(api.marked_state()).start(); let value = try await task.join(); api.observe_state(&value);",
        false,
    ),
    (
        "task_address_expired",
        r"let value = { let payload: u32 = 4; let task = api.pass<api.Address>(api.address(&payload)).start(); yield try await task.join(); }; api.observe_address(&value);",
        false,
    ),
    (
        "nullable_fresh_permission",
        r"
            let permit = api.permission();
            let id = permit.id;
            let value = await api.maybe_fresh(permit, choice);

            match consume value
            {
                case ?owner
                {
                    api.inspect_permission(id);
                }
                case none
                {
                }
            }
        ",
        false,
    ),
    (
        "task_unobserved_outcome_permission",
        r"let permit = api.permission(); let id = permit.id; let task = api.pass<api.Permit>(permit).start(); let outcome = await task.cancel(); api.inspect_permission(id);",
        false,
    ),
    (
        "task_dropped_permission",
        r"let id = { let permit = api.permission(); let id = permit.id; let task = api.pass<api.Permit>(permit).start(); let value = try await task.join(); yield id; }; api.inspect_permission(id);",
        false,
    ),
    (
        "task_active_discarded_permission",
        r"let permit = api.permission(); let id = permit.id; let task = api.discard<api.Permit>(permit).start(); api.inspect_permission(id); _ = await task.join();",
        false,
    ),
    (
        "task_discarded_permission",
        r"let permit = api.permission(); let id = permit.id; let task = api.discard<api.Permit>(permit).start(); _ = try await task.join(); api.inspect_permission(id);",
        false,
    ),
    (
        "task_selected_owned_body_mutation",
        r"let pending = if choice { yield api.pass<api.State>(api.marked_state()); } else { yield api.change_state(api.marked_state()); }; if !choice { let task = pending.start(); let value = try await task.join(); api.observe_state(&value); }",
        false,
    ),
    (
        "task_fabrication",
        r"let task = api.pass<api.Marker>(api.Marker {}).start(); let value = try await task.join(); api.observe(&value);",
        false,
    ),
    (
        "captured_guard_unselected",
        r"let marker = if choice { yield api.make(); } else { yield api.Marker {}; }; let pending = api.pass<api.Marker>(marker); if !choice { let value = await pending; api.observe(&value); }",
        false,
    ),
    (
        "captured_guard_mutated",
        r"let mut selected = choice; let marker = if selected { yield api.make(); } else { yield api.Marker {}; }; let pending = api.pass<api.Marker>(marker); selected = true; if selected { let value = await pending; api.observe(&value); }",
        false,
    ),
    (
        "copied_real_equality_unknown",
        r"
        let value: r64 = if choice { yield 1.0; } else { yield 0.0 / 0.0; };
        let marker = await api.real_marker(value);
        api.observe(&marker);
",
        false,
    ),
    (
        "copied_real_alias_equality_unknown",
        r"
        let value: r64 = if choice { yield 1.0; } else { yield 0.0 / 0.0; };
        let marker = await api.real_pair(value, value);
        api.observe(&marker);
",
        false,
    ),
];

fn check_cases(provider: &crate::Compilation, imported: bool, cases: &[(&str, &str, bool)]) {
    let mut failures = Vec::new();

    for (name, body, valid) in cases {
        let _phase = super::matrix::Phase::start("case", name, imported);

        let source = format!(
            r"
            module app;

            using api;

            async func caller(pos choice: bool)
            {{
                {body}
            }}
        "
        );

        let consumer = if imported {
            execution_consumer(
                provider,
                &source
                    .replace("using api;", "using example.package.api;")
                    .replace("api.", "example.package.api."),
            )
        } else {
            crate::test_support::with_fixture_caller(provider, &source)
        };

        let checked = crate::test_support::source_function_lowering(&consumer, "caller");

        let diagnostics = checked.diagnostics();

        // The rejected call is reported as a whole, including its namespace qualifier.
        let rejection_site = match *name {
            "preformed_task_fabricated_after_completion" | "same_site_independent_second" => {
                Some("api.observe(&value)")
            }
            "nullable_fresh_permission"
            | "nullable_dropped_permission"
            | "task_discarded_permission"
            | "task_unrelated_join_permission_unavailable" => Some("api.inspect_permission(id)"),
            _ => None,
        }
        .map(|site| {
            if imported {
                site.replace("api.", "example.package.api.")
            } else {
                site.to_owned()
            }
        });

        if let Some(rejection_site) = rejection_site {
            assert!(
                diagnostics.has_errors(),
                "fabricated authority must be rejected, name={name}, imported={imported}"
            );

            for diagnostic in diagnostics.iter() {
                assert_eq!(
                    diagnostic.kind(),
                    bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven
                );

                let span = diagnostic
                    .primary_span()
                    .expect("rejected operation retains its source location");

                let document = consumer
                    .source(span.source_id())
                    .expect("diagnostic source belongs to the consumer");

                let start = usize::try_from(span.start().bytes()).expect("fixture offset fits the host");
                let end = usize::try_from(span.end().bytes()).expect("fixture offset fits the host");

                let call = document
                    .text()
                    .rfind(&rejection_site)
                    .expect("negative control retains its checked operation");

                assert!(
                    start >= call && end <= call + rejection_site.len(),
                    "negative control must fail at observation, name={name}, imported={imported}, span={span:?}"
                );
            }
        }

        if *name == "opaque_await_preserves_report_borrow" {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
            );
        }

        if diagnostics.has_errors() == *valid {
            failures.push(format!(
                "{name}, imported={imported}, valid={valid}: {}",
                super::fixtures::diagnostic_messages(diagnostics)
            ));
        } else if !valid
            && !diagnostics.iter().all(|diagnostic| {
                matches!(
                    diagnostic.kind(),
                    bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven
                        | bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency
                        | bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow
                        | bray_diagnostics::DiagnosticKind::CheckingTrustedWitnessTransferNotProven
                )
            })
        {
            failures.push(format!(
                "unexpected rejection for {name}: {}",
                super::fixtures::diagnostic_messages(diagnostics)
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "deferred cases completed: imported={imported}, count={}\n{}",
        cases.len(),
        failures.join("\n")
    );
}

fn check_matrix_catalogue(names: &[&str]) {
    assert_eq!(CASES.iter().map(|case| case.0.to_ascii_lowercase()).collect::<Vec<_>>(), names);
}

fn check_matrix_case(imported: bool, index: usize, expected: &str) {
    static PROVIDER: std::sync::LazyLock<crate::Compilation> =
        std::sync::LazyLock::new(|| super::matrix::provider("deferred", API));

    let wait = super::matrix::Phase::start("provider-wait", "deferred", imported);
    let provider = &*PROVIDER;

    drop(wait);

    assert_eq!(
        CASES[index].0.to_ascii_lowercase(),
        expected,
        "matrix registration must match its row"
    );

    check_cases(provider, imported, &CASES[index..index + 1]);
}

#[test]
fn accepts_returned_frames_that_borrow_a_local() {
    let provider = super::matrix::provider(
        "returned-frame-behavior",
        r"
        module api;

        struct State { ready: bool; }
        async func child(pos state: &State) -> bool { return state.ready; }
        async func replaced() -> bool { return false; }
        func factory(pos state: &State) -> Future<bool> { return child(state); }
    ",
    );

    let source = r"
        module app;
        using api;

        async func awaited()
        {
            let state = api.State { ready = true };
            let pending = api.factory(&state);
            let moved = pending;
            _ = await moved;
        }
        async func started()
        {
            let state = api.State { ready = true };
            let pending = api.factory(&state);
            let moved = pending;
            _ = await moved.start().join();
        }
        async func discarded()
        {
            let state = api.State { ready = false };
            _ = api.factory(&state);
        }
        async func replaced()
        {
            let state = api.State { ready = true };
            let mut pending = api.replaced();
            pending = api.factory(&state);
            _ = await pending;
        }
    ";

    for imported in [false, true] {
        let consumer = if imported {
            execution_consumer(
                &provider,
                &source
                    .replace("using api;", "using example.package.api;")
                    .replace("api.", "example.package.api."),
            )
        } else {
            crate::test_support::with_fixture_caller(&provider, source)
        };

        for name in ["awaited", "started", "discarded", "replaced"] {
            let key = crate::test_support::source_module_function_body_key(&consumer, &["app"], name);
            let lowered = consumer.lowered_unit(key).expect("the frame use reaches lowering");

            assert!(
                lowered.value().is_some() && !lowered.diagnostics().has_errors(),
                "{name}, imported={imported}: {lowered:#?}"
            );
        }
    }
}

super::matrix::cases! {
    task_opaque_body_mutation_retires_input_evidence = 0,
    forwarded_task_cannot_create_witness = 1,
    normal_reference_releases_frame_borrow = 2,
    task_reference_releases_frame_borrow = 3,
    opaque_await_preserves_report_borrow = 4,
    task_pending_permission_unavailable = 5,
    task_join_opaque_reference_live = 6,
    task_join_opaque_reference_mutation = 7,
    task_cancel_opaque_reference_live = 8,
    task_cancel_opaque_reference_mutation = 9,
    task_join_reference_escape = 10,
    task_join_reference_mutation = 11,
    task_join_reference_live = 12,
    task_join_reference_match_escape = 13,
    task_join_opaque_reference_escape = 14,
    task_cancel_reference_escape = 15,
    task_cancel_reference_mutation = 16,
    task_cancel_reference_live = 17,
    task_cancel_reference_match_escape = 18,
    task_cancel_opaque_reference_escape = 19,
    task_forwarded_reference_escape = 20,
    task_forwarded_reference_live = 21,
    opaque_future_fabricated_after_completion = 22,
    opaque_task_fabricated_after_completion = 23,
    returned_task_outcome_fabricated = 24,
    unknown_alternative = 25,
    unknown_selected = 26,
    unknown_mutated_selector = 27,
    copied_guard_normal = 28,
    copied_guard_inactive = 29,
    both_fabricated = 30,
    left_fabricated = 31,
    right_fabricated = 32,
    selected_fabrication = 33,
    dormant = 34,
    diverging_or_fabrication = 35,
    mutated_selector_fabrication = 36,
    address_expired = 37,
    borrow_live = 38,
    borrow_expired = 39,
    swap_fabrication = 40,
    inactive_partial = 41,
    dormant_partial = 42,
    task_cancel_fabrication = 43,
    task_unknown_alternative = 44,
    owned_body_mutation = 45,
    selected_body_mutation = 46,
    task_owned_body_mutation = 47,
    task_address_expired = 48,
    nullable_fresh_permission = 49,
    task_unobserved_outcome_permission = 50,
    task_dropped_permission = 51,
    task_active_discarded_permission = 52,
    task_discarded_permission = 53,
    task_selected_owned_body_mutation = 54,
    task_fabrication = 55,
    captured_guard_unselected = 56,
    captured_guard_mutated = 57,
    copied_real_equality_unknown = 58,
    copied_real_alias_equality_unknown = 59,
}

#[test]
fn a_widened_task_result_rejects_a_panic_payload_that_borrows_a_local() {
    use std::fmt::Write;

    let provider = super::matrix::provider(
        "fully-widened-task-report",
        r#"
        module api;
        struct Incident { value: &bool; }
        struct Resource
        {
            value: &bool;
            enter() -> &bool { return self.value; }
            exit(pos lease: &bool) -> Result<unit, Incident> { return Error(Incident { value = lease }); }
        }
        async func run(pos should_panic: bool, pos left: &bool, pos right: &bool) -> u8
        {
            if should_panic
            {
                let resource = Resource { value = left };
                _ = with _ = resource { panic("child"); };
            }
            return 7;
        }
    "#,
    );

    let mut choices = String::new();

    for index in 0..7 {
        write!(choices, "if selector == {index} {{ yield {index}; }} else ")
            .expect("writing fixture branches succeeds");
    }

    for (arguments, escapes) in [("&local, right", true), ("right, &local", false)] {
        let source = format!(
            r"
            module app;
            using api;
            async func observe(pos selector: u8, pos branch: bool, pos right: &bool) -> (u8, RunResult<u8>)
            {{
                let prior: u8 = {choices} {{ yield 7; }};
                let local = selector == 4;
                return (prior, await api.run(branch, {arguments}).start().join());
            }}
        "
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
                crate::test_support::with_fixture_caller(&provider, &source)
            };

            let lowered = crate::test_support::source_function_lowering(&consumer, "observe");

            if escapes {
                bray_testing::assert_goal_state_diagnostic_kind(
                    lowered.diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
                );
            } else {
                assert!(
                    lowered.value().is_some() && !lowered.diagnostics().has_errors(),
                    "imported={imported}: {lowered:#?}"
                );
            }
        }
    }
}

#[test]
fn rejects_task_panic_reports_that_carry_a_local_borrow() {
    let provider = super::matrix::provider(
        "task-panic-report-propagation",
        r#"
        module api;
        struct Incident { value: &bool; }
        struct Resource
        {
            value: &bool;
            enter() -> &bool { return self.value; }
            exit(pos lease: &bool) -> Result<unit, Incident> { return Error(Incident { value = lease }); }
        }
        async func stop(pos choose: bool, pos left: &bool, pos right: &bool)
        {
            if choose
            {
                let resource = Resource { value = left };
                _ = with _ = resource { panic("left"); };
            }
            let resource = Resource { value = right };
            _ = with _ = resource { panic("right"); };
        }

        async func observe(pos choose: bool, pos left: &bool, pos right: &bool) -> RunResult<unit>
        {
            return await stop(choose, left, right).start().join();
        }

        async func observe_both(pos left: &bool, pos right: &bool) -> [RunResult<unit>; 2]
        {
            return [await observe(true, left, right), await observe(false, left, right)];
        }
    "#,
    );

    let source = r"
        module app;
        using api;
        async func return_left(pos left: &bool, pos right: &bool) -> RunResult<unit>
        {
            return await api.stop(true, left, right).start().join();
        }
        async func propagate_right(pos left: &bool, pos right: &bool)
        {
            let observed = await api.stop(false, left, right).start().join();
            try observed;
        }
        async func catch_left(pos left: &bool, pos right: &bool) -> Result<unit, PanicReport>
        {
            return catch { try await api.stop(true, left, right).start().join(); };
        }
        async func escaping(pos choose: bool, pos right: &bool)
        {
            let local = choose;
            let observed = await api.stop(true, &local, right).start().join();
            try observed;
        }
        async func independent(pos choose: bool, pos right: &bool)
        {
            let local = choose;
            let observed = await api.stop(false, &local, right).start().join();
            try observed;
        }
        async func escaping_catch(pos choose: bool, pos right: &bool) -> Result<unit, PanicReport>
        {
            let local = choose;
            let observed = await api.stop(true, &local, right).start().join();
            let caught = catch { try observed; };
            return caught;
        }
        async func independent_catch(pos choose: bool, pos right: &bool) -> Result<unit, PanicReport>
        {
            let local = choose;
            let observed = await api.stop(false, &local, right).start().join();
            let caught = catch { try observed; };
            return caught;
        }
        async func escaping_return(pos choose: bool, pos right: &bool) -> RunResult<unit>
        {
            let local = choose;
            return await api.stop(true, &local, right).start().join();
        }
        async func independent_return(pos choose: bool, pos right: &bool) -> RunResult<unit>
        {
            let local = choose;
            return await api.stop(false, &local, right).start().join();
        }
        async func escaping_forwarded(pos choose: bool, pos right: &bool) -> Result<unit, PanicReport>
        {
            let local = choose;
            let observed = await api.observe(true, &local, right);
            return catch { try observed; };
        }
        async func independent_forwarded(pos choose: bool, pos right: &bool) -> Result<unit, PanicReport>
        {
            let local = choose;
            let observed = await api.observe(false, &local, right);
            return catch { try observed; };
        }
        async func escaping_selected_late(pos choose: bool, pos right: &bool) -> Result<unit, PanicReport>
        {
            let local = choose;
            let pending = api.observe(choose, &local, right);
            if choose
            {
                let observed = await pending;
                return catch { try observed; };
            }
            return catch {};
        }
        async func independent_selected_late(pos choose: bool, pos right: &bool) -> Result<unit, PanicReport>
        {
            let local = choose;
            let pending = api.observe(choose, &local, right);
            if !choose
            {
                let observed = await pending;
                return catch { try observed; };
            }
            return catch {};
        }
        async func escaping_wrapped(pos choose: bool, pos right: &bool) -> Result<RunResult<unit>, PanicReport>
        {
            let local = choose;
            let observed = await api.stop(true, &local, right).start().join();
            return catch observed;
        }
        async func independent_wrapped(pos choose: bool, pos right: &bool) -> Result<RunResult<unit>, PanicReport>
        {
            let local = choose;
            let observed = await api.stop(false, &local, right).start().join();
            return catch observed;
        }
        async func discarded(pos choose: bool, pos right: &bool)
        {
            let local = choose;
            _ = await api.stop(true, &local, right).start().join();
        }
        async func forward_both(pos left: &bool, pos right: &bool) -> [RunResult<unit>; 2]
        {
            return await api.observe_both(left, right);
        }
    ";

    for imported in [false, true] {
        let consumer = if imported {
            execution_consumer(
                &provider,
                &source
                    .replace("using api;", "using example.package.api;")
                    .replace("api.", "example.package.api."),
            )
        } else {
            crate::test_support::with_fixture_caller(&provider, source)
        };

        for name in [
            "escaping",
            "escaping_catch",
            "escaping_return",
            "escaping_wrapped",
            "escaping_forwarded",
            "escaping_selected_late",
        ] {
            let escaping = crate::test_support::source_function_lowering(&consumer, name);

            bray_testing::assert_goal_state_diagnostic_kind(
                escaping.diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
            );
        }

        for name in [
            "independent",
            "independent_catch",
            "independent_return",
            "independent_wrapped",
            "independent_forwarded",
            "independent_selected_late",
            "discarded",
            "return_left",
            "propagate_right",
            "catch_left",
            "forward_both",
        ] {
            let accepted = crate::test_support::source_function_lowering(&consumer, name);

            assert!(
                accepted.value().is_some() && !accepted.diagnostics().has_errors(),
                "{name}, imported={imported}: {accepted:#?}"
            );
        }
    }
}

