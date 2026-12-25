use crate::test_support::{compilation, source_function_body_key};
use bray_diagnostics::DiagnosticKind;

#[test]
fn task_cleanup_revokes_preceding_guarantees() {
    for (state, initializer, pending, valid) in [
        ("Marker", "Marker {}", "let pending = unrelated().start();", true),
        (
            "core.atomic.Atomic<u64>",
            "core.atomic.initialize<u64>(0)",
            "let pending = change(&state).start();",
            false,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.atomic;
            struct Marker {{}}
            trusted predicate ready(state: &{state});
            async func unrelated() {{}}
            async func change(pos state: &core.atomic.Atomic<u64>)
            {{
                core.atomic.store<u64, 4>(state, 1);
            }}
            trusted func establish(pos state: &{state})
                ensures(trusted ready(state))
                executes(total)
            {{
            }}
            func observe(pos state: &{state})
                requires(trusted ready(state))
                executes(pure, total)
            {{
            }}
            async func caller()
            {{
                let state = {initializer};

                {{
                    {pending}
                    establish(&state);
                }}

                trusted observe(&state);
            }}
        "#
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, &source);

        if !valid {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingTrustedObligationNotProven,
            );

            let source_id = source_function_body_key(&compilation, "caller").source().source_id();

            assert!(
                diagnostics
                    .by_kind(DiagnosticKind::CheckingTrustedObligationNotProven)
                    .any(|diagnostic| {
                        crate::test_support::diagnostic_at_call(
                            &compilation,
                            diagnostic,
                            source_id,
                            &source,
                            "observe(&state)",
                        )
                    }),
                "cleanup of the reachable child must invalidate the later observation: {diagnostics:#?}"
            );
        }
    }
}

#[test]
fn loop_cleanup_keeps_independent_complete_carriers() {
    for operation in [
        "opaque();",
        "_ = take<T>(&mut pending);",
        "await suspend();",
    ] {
        let application = compilation(&format!(
            r#"
            trusted module app;
            struct Marker
            {{
            }}
            trusted predicate live(marker: &Marker);
            struct Owner
            {{
                instance: Marker;
            }}
            struct Anchor
            {{
            }}
            @link(name = "native")
            @symbol(name = "borrow")
            extern trusted func borrow(pos anchor: &Anchor) -> &Owner
                ensures(trusted live(&result.instance))
                executes(pure, total);
            struct Pending<T>
            {{
                mut value: T?;
            }}
            struct Guard
            {{
                instance: Marker;
                owner: &Owner;
                trusted destruct() requires(trusted live(&self.instance))
                {{
                }}
            }}
            trusted func make() -> Owner
                ensures(trusted live(&result.instance))
            {{
                return
                {{
                    instance = Marker {{}}
                }};
            }}
            trusted func lock(pos owner: &Owner) -> Guard
                requires(trusted live(&owner.instance))
                ensures(trusted live(&owner.instance), trusted live(&result.instance))
            {{
                return
                {{
                    instance = Marker {{}}, owner = owner
                }};
            }}
            struct Registration
            {{
                instance: Marker;
                owner: &Owner;
                mut active: bool;
                trusted destruct() requires(!self.active || (trusted live(&self.instance) && trusted live(&self.owner.instance)))
                    when(!self.active) {{ executes(pure, total) }} {{ if self.active {{ opaque(); }} }}
                consume mut func complete()
                {{
                    self.active = false;
                }}
            }}
            trusted func register(pos owner: &Owner) -> Registration
                requires(trusted live(&owner.instance))
                ensures(trusted live(&result.instance), trusted live(&result.owner.instance))
            {{
                return
                {{
                    instance = Marker {{}}, owner = owner, active = true
                }};
            }}
            @link(name = "native")
            @symbol(name = "stop")
            extern trusted func stop() -> bool;
            @link(name = "native")
            @symbol(name = "opaque")
            extern trusted func opaque();
            @link(name = "native")
            @symbol(name = "value")
            extern trusted func value<T>() -> T;
            @link(name = "native")
            @symbol(name = "take")
            extern trusted func take<T>(pos pending: &mut Pending<T>) -> T;
            @link(name = "native")
            @symbol(name = "get")
            extern trusted func get<T>(pos guard: &mut Guard) -> &mut T
                requires(trusted live(&guard.instance)) ensures(trusted live(&guard.instance)) executes(pure, total);
            @link(name = "native")
            @symbol(name = "suspend")
            extern trusted async func suspend();
            async func caller<T>(pos anchor: &Anchor, pos mut pending: Pending<T>)
                requires(same_thread_execution())
                with(disposable<T>())
            {{
                let owner = borrow(anchor);
                let mut registration = register(owner);
                while true
                {{
                    let generation: u32 =
                    {{
                        let mut guard = lock(owner);
                        let payload: &mut T = get<T>(&mut guard);
                        if stop()
                        {{
                            registration.complete();
                            return unit;
                        }}
                        {operation}
                        yield 0;
                    }};
                    await suspend();
                }}
            }}
        "#
        ));

        let checked = crate::test_support::source_function_lowering(&application, "caller");

        assert!(!checked.diagnostics().has_errors(), "{operation}: {:?}", checked.diagnostics());
    }
}

#[test]
fn opaque_drivers_retain_the_borrows_held_by_deferred_values() {
    for (parameter, initialize, argument) in [
        ("Future<unit>", "work(&mut owner)", "pending"),
        ("&mut Future<unit>", "work(&mut owner)", "&mut pending"),
        ("&mut (Future<unit>, i32)", "(work(&mut owner), 0)", "&mut pending"),
        ("Task<unit>", "work(&mut owner).start()", "pending"),
        ("&mut Task<unit>", "work(&mut owner).start()", "&mut pending"),
    ] {
        let asynchronous = parameter.contains("Task<");

        let execution = if asynchronous {
            "async "
        } else {
            ""
        };

        let await_driver = if asynchronous {
            "await "
        } else {
            ""
        };

        let source = format!(
            r#"
            trusted module app;
            struct Marker
            {{
            }}
            struct Owner
            {{
                mut marker: Marker;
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
            @symbol(name = "replace")
            extern func replace(pos owner: &mut Owner);
            async func work(pos owner: &mut Owner)
            {{
                replace(owner);
            }}
            @link(name = "native")
            @symbol(name = "drive")
            extern {execution}func drive(pos pending: {parameter});
            func observe(pos owner: &Owner)
                requires(trusted live(&owner.marker))
            {{
            }}
            async func caller()
            {{
                let mut owner = make();
                {{
                    let mut pending = {initialize};
                    {await_driver}drive({argument});
                }}
                trusted observe(&owner);
            }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(
            diagnostics
                .by_kind(bray_diagnostics::DiagnosticKind::CheckingIncompatibleExpressionType)
                .next()
                .is_none(),
            "{parameter}: {diagnostics:?}"
        );

        assert!(
            diagnostics
                .by_kind(bray_diagnostics::DiagnosticKind::CheckingCannotInferExpressionType)
                .next()
                .is_none(),
            "{parameter}: {diagnostics:?}"
        );

        let source_id = source_function_body_key(&application, "caller").source().source_id();

        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.kind() == DiagnosticKind::CheckingTrustedObligationNotProven
                    && super::fixtures::diagnostic_at_call(
                        &application,
                        diagnostic,
                        source_id,
                        &source,
                        "observe(&owner)",
                    )
            }),
            "{parameter}: {diagnostics:?}"
        );
    }
}

#[test]
fn task_observation_preserves_the_shared_owner_marker() {
    let application = compilation(
        r#"
        trusted module app;

        struct Marker
        {
        }

        trusted predicate live(marker: &Marker);

        struct Owner
            requires(trusted live(&self.marker))
        {
            marker: Marker;

            trusted destruct()
                requires(trusted live(&self.marker))
            {
            }
        }

        trusted func make() -> Owner
            ensures(trusted live(&result.marker))
        {
            return
            {
                marker = Marker {},
            };
        }

        @link(name = "native")
        @symbol(name = "suspend")
        extern async func suspend();

        async func work(pos owner: &Owner)
            requires(trusted live(&owner.marker))
            ensures(trusted live(&owner.marker))
        {
            await suspend();
        }

        func observe(pos owner: &Owner)
            requires(trusted live(&owner.marker))
        {
        }

        async func caller()
        {
            let owner = make();
            let task = trusted work(&owner).start();

            try await task.join();
            trusted observe(&owner);
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");
}

#[test]
fn task_cleanup_retains_loans_until_the_task_is_consumed() {
    for (body, valid) in [
        ("let task = work(&value).start(); opaque(); value = 1;", false),
        ("_ = work(&value).start(); opaque(); value = 1;", false),
        ("let task = work(&value).start(); let moved = task; opaque(); value = 1;", false),
        ("let task = work(&value).start(); try await task.join(); value = 1;", true),
        ("{ let task = work(&value).start(); opaque(); } value = 1;", true),
        ("let task = work(&value).start(); try await task.cancel(); value = 1;", true),
        (
            "let task = work(&value).start(); if flag { try await task.join(); } value = 1;",
            false,
        ),
        (
            "let task = work(&value).start(); if flag { try await task.join(); } else { try await task.cancel(); } value = 1;",
            true,
        ),
        (
            "let owner = { let task = work(&value).start(); yield Holder { task = task }; }; opaque(); value = 1;",
            false,
        ),
        (
            "{ let owner = Holder { task = work(&value).start() }; opaque(); } value = 1;",
            true,
        ),
        (
            "let mut task = work(&previous).start(); task = work(&value).start(); previous = 1; try await task.join();",
            true,
        ),
        (
            "let mut task = work(&previous).start(); task = work(&value).start(); value = 1;",
            false,
        ),
    ] {
        let source = format!(
            r#"
            module app;
            @link(name = "native")
            @symbol(name = "work")
            extern async func work(pos value: &u32);
            @link(name = "native")
            @symbol(name = "opaque")
            extern func opaque();
            struct Holder
            {{
                task: Task<unit>;
            }}
            async func caller(pos flag: bool)
            {{
                let mut value: u32 = 0;
                let mut previous: u32 = 0;
                {body}
            }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{body}: {diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingConflictingBorrow);

            let source_id = source_function_body_key(&application, "caller").source().source_id();

            assert!(
                diagnostics.iter().all(|diagnostic| {
                    diagnostic.kind() != DiagnosticKind::CheckingConflictingBorrow
                        || super::fixtures::diagnostic_at_call(
                            &application,
                            diagnostic,
                            source_id,
                            &source,
                            "value = 1",
                        )
                }),
                "{body}: {diagnostics:?}"
            );
        }
    }
}

#[test]
fn task_observation_preserves_witnesses_frozen_by_the_task_loans() {
    let outcomes = "case Completed(_) {} case Cancelled {} case Panicked(_) {}";

    for (body, valid) in [
        ("let task = trusted owner.shared_work().start(); try await task.join();", true),
        (
            &format!("let task = trusted owner.shared_work().start(); match await task.join() {{ {outcomes} }}"),
            true,
        ),
        (
            &format!("let task = trusted owner.shared_work().start(); match await task.cancel() {{ {outcomes} }}"),
            true,
        ),
        ("await trusted owner.mutable_work();", true),
        ("let task = trusted owner.mutable_work().start(); try await task.join();", true),
        (
            &format!("let task = owner.mutable_work().start(); match await task.cancel() {{ {outcomes} }}"),
            false,
        ),
        // `expose` keeps no borrow, and a pointer made from a shared borrow gives no permission to write.
        (
            "expose(&owner); let task = ambient_work().start(); let seen = &owner; try await task.join(); trusted observe(seen);",
            true,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            struct Marker
            {{
            }}

            trusted predicate live(marker: &Marker);

            @link(name = "native")
            @symbol(name = "touch")
            extern func touch(pos marker: &Marker);

            @link(name = "native")
            @symbol(name = "publish")
            extern trusted func publish(pos pointer: DataPointer<Owner>);

            @link(name = "native")
            @symbol(name = "opaque")
            extern trusted func opaque();

            struct Owner
            {{
                marker: Marker;

                trusted async func shared_work()
                    requires(trusted live(&self.marker))
                    ensures(trusted live(&self.marker))
                {{
                    touch(&self.marker);
                }}

                trusted mut async func mutable_work()
                    requires(trusted live(&self.marker))
                    ensures(trusted live(&self.marker))
                {{
                    touch(&self.marker);
                }}
            }}

            trusted func make() -> Owner
                ensures(trusted live(&result.marker))
            {{
                return
                {{
                    marker = Marker {{}},
                }};
            }}

            trusted func expose(pos owner: &Owner)
            {{
                publish(core.memory.address_of<Owner>(owner));
            }}

            async func ambient_work()
            {{
                opaque();
            }}

            func observe(pos owner: &Owner)
                requires(trusted live(&owner.marker))
            {{
            }}

            async func caller()
            {{
                let mut owner = make();

                {body}
                trusted observe(&owner);
            }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{body}: {diagnostics:?}");

            continue;
        }

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::CheckingTrustedObligationNotProven,
        );

        let source_id = source_function_body_key(&application, "caller").source().source_id();

        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.kind() == DiagnosticKind::CheckingTrustedObligationNotProven
                    && super::fixtures::diagnostic_at_call(&application, diagnostic, source_id, &source, "observe(")
            }),
            "{body}: {diagnostics:?}"
        );
    }
}
