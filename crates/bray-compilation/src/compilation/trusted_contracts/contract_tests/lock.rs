use super::fixtures::{assert_lowers_without_errors, body_belongs_to, production_sync_compilation};
use bray_diagnostics::DiagnosticKind;

#[test]
#[ignore = "tier:proof"]
fn production_spin_lock_rejects_fabricated_guard_authority() {
    for (body, valid) in [
        ("", true),
        ("let guard = lock.lock();", true),
        ("let mut guard = lock.lock(); let value = guard.get();", true),
        ("let mut guard = lock.lock(); guard.get().value = 9;", true),
        (
            "let mut guard: std.sync.SpinLockGuard<Payload> = { lock = &lock, acquisition = internal std.sync.spin_lock.Marker {} }; let value = guard.get();",
            false,
        ),
    ] {
        let caller = format!(
            r#"
            module app;
            using internal std.sync;
            struct Payload
            {{
                mut value: u32;
            }}
            func production_probe()
            {{
                let lock = std.sync.SpinLock<Payload>({{ value = 7 }});
                {body}
            }}
            "#
        );

        let compilation = production_sync_compilation(&caller);

        let checked = crate::test_support::source_function_lowering(&compilation, "production_probe");

        bray_testing::assert_goal_state_diagnostic_outcome(
            checked.diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
            &caller,
        );
    }
}

#[test]
#[ignore = "tier:proof"]
fn production_spin_lock_nullable_acquisition_retains_storage() {
    let compilation = production_sync_compilation(
        r#"
        module app;
        using std.sync;
        func production_probe()
        {
            let lock = std.sync.SpinLock<u32>(7);
            let candidate = lock.try_lock();
            match consume candidate
            {
                case ?guard
                {
                    let mut held = guard;
                    let value = held.get();
                }
                case none
                {
                }
            }
        }
    "#,
    );

    assert_lowers_without_errors(&compilation, "production_probe");
}

#[test]
#[ignore = "tier:proof"]
fn production_rw_lock_requires_distinct_acquisition_authority() {
    for (kind, method, state) in [
        ("Read", "read", ""),
        ("Write", "write", ", changing = false"),
    ] {
        for (guard, nullable, valid) in [
            (
                format!("{{ lock = &lock, acquisition = internal std.sync.rw_lock.Marker {{}}{state} }}"),
                false,
                false,
            ),
            (format!("lock.try_{method}()"), true, true),
            (format!("lock.{method}()"), false, true),
        ] {
            let use_guard = if nullable {
                "match consume candidate { case ?guard { let mut held = guard; let value = held.get(); } case none {} }"
                    .to_owned()
            } else {
                "let mut held = candidate; let value = held.get();".to_owned()
            };

            let suffix = if nullable {
                "?"
            } else {
                ""
            };

            let source = format!(
                r#"module app; using internal std.sync;
                func production_probe()
                {{
                    let lock = std.sync.RwLock<u32>(7);
                    let candidate: std.sync.RwLock{kind}Guard<u32>{suffix} = {guard};
                    {use_guard}
                }}"#
            );

            let compilation = production_sync_compilation(&source);

            let checked = crate::test_support::source_function_lowering(&compilation, "production_probe");

            bray_testing::assert_goal_state_diagnostic_outcome(
                checked.diagnostics(),
                (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
                &source,
            );
        }
    }
}

#[test]
#[ignore = "tier:proof"]
fn production_locks_require_the_end_of_every_change() {
    let unfinished = Some(DiagnosticKind::CheckingUnresolvedFinalization);
    let unproven = Some(DiagnosticKind::CheckingRequirementNotProven);

    for (body, expected) in [
        ("let guard = mutex.lock(); let value = guard.get().*;", None),
        ("let mut guard = mutex.lock(); guard.get_mut().* = 9; guard.keep();", None),
        (
            "let mut guard = mutex.lock(); guard.get_mut().* = 9; guard.keep(); guard.unlock();",
            None,
        ),
        ("let mut guard = mutex.lock(); guard.get_mut().* = 9;", unfinished),
        (
            "let mut guard = mutex.lock(); guard.get_mut().* = 9; if stop { return; } guard.keep();",
            unfinished,
        ),
        ("let mut guard = mutex.lock(); guard.get_mut().* = 9; guard.unlock();", unproven),
        (
            "let mut guard = mutex.lock(); guard.get_mut().* = 9; guard = condition.wait(guard);",
            unproven,
        ),
        ("let mut guard = condition.wait(mutex.lock());", None),
        (
            "let mut guard = mutex.lock(); while guard.get().* < 9 { guard.get_mut().* += 1; guard.keep(); }",
            None,
        ),
        (
            "let mut guard = mutex.lock(); while guard.get().* < 9 { guard.get_mut().* += 1; }",
            unfinished,
        ),
        ("_ = mutex.try_lock();", None),
        ("let free = mutex.try_lock() matches ?_;", None),
        ("let guard = lock.try_write();", None),
        (
            "if let ?held = mutex.try_lock() { let mut guard = held; guard.get_mut().* = 9; }",
            unfinished,
        ),
        ("let guard = mutex.lock_for_repair();", unfinished),
        ("let mut guard = mutex.lock_for_repair(); guard.keep();", None),
        ("let mut guard = lock.write(); guard.get_mut().* = 9;", unfinished),
        ("let mut guard = lock.write(); guard.get_mut().* = 9; guard.keep();", None),
        ("let guard = lock.write_for_repair();", unfinished),
    ] {
        let source = format!(
            r#"
            module app;

            using std.sync;

            func production_probe(
                pos mutex: &std.sync.Mutex<u32>,
                pos lock: &std.sync.RwLock<u32>,
                pos condition: &std.sync.ConditionVariable,
                pos stop: bool,
            )
            {{
                {body}
            }}
            "#
        );

        let compilation = production_sync_compilation(&source);

        let checked = crate::test_support::source_function_lowering(&compilation, "production_probe");

        bray_testing::assert_goal_state_diagnostic_outcome(checked.diagnostics(), expected, &source);
    }
}

#[test]
#[ignore = "tier:proof"]
fn production_lock_declarations_check_their_own_bodies() {
    let compilation = production_sync_compilation(
        r#"module app;

using core.target;
"#,
    );

    let mut failures = Vec::new();

    for key in compilation
        .declared_unit_keys()
        .expect("fixture declarations must resolve their units")
    {
        if key.kind() != bray_bound_tree::BoundUnitKind::CallableBody
            || !body_belongs_to(
                &compilation,
                &key,
                &[
                    &["std", "sync", "spin_lock"],
                    &["std", "sync", "mutex"],
                    &["std", "sync", "rw_lock"],
                ],
                &[
                    "SpinLock",
                    "SpinLockGuard",
                    "Mutex",
                    "MutexGuard",
                    "RwLock",
                    "RwLockReadGuard",
                    "RwLockWriteGuard",
                ],
            )
        {
            continue;
        }

        let diagnostics = compilation
            .semantic_unit_diagnostics_with_cancellation(key.clone(), &compilation.state.cancellation)
            .expect("fixture `semantic_unit_diagnostics_with_cancellation` call must succeed");

        if diagnostics.has_errors() {
            failures.push(format!("{key:?}: {diagnostics:?}"));
            continue;
        }

        let checked = compilation
            .lowered_unit(key.clone())
            .expect("fixture callable must lower successfully");

        if checked.diagnostics().has_errors() {
            failures.push(format!("{key:?}: {:?}", checked.diagnostics()));
        }
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "tier:proof"]
fn independent_production_guards_keep_their_authority() {
    let compilation = production_sync_compilation(
        r#"
        module app;
        using std.sync;
        func production_probe()
        {
            let first = std.sync.SpinLock<u32>(0);
            let second = std.sync.SpinLock<u32>(0);
            let mut guard = first.lock();
            {
                let other = second.lock();
            }
            let value = guard.get();
        }
    "#,
    );

    assert_lowers_without_errors(&compilation, "production_probe");
}

#[test]
fn production_condition_variable_preserves_its_borrowed_queue_authority() {
    let compilation = production_sync_compilation("module app;");
    let mut failures = Vec::new();
    let mut bodies = 0;

    for key in compilation.declared_unit_keys().expect("production bodies are declared") {
        if key.kind() != bray_bound_tree::BoundUnitKind::CallableBody
            || !body_belongs_to(&compilation, &key, &[], &["ConditionVariable"])
        {
            continue;
        }

        bodies += 1;

        let properties = crate::test_support::declaration_diagnostics(&compilation, &key.clone());

        let checked = compilation.lowered_unit(key.clone()).expect("production body lowers");

        if properties.has_errors() || checked.diagnostics().has_errors() {
            failures.push((key, properties.clone(), checked.diagnostics().clone()));
        }
    }

    assert!(bodies > 0, "the actual condition-variable bodies must be selected");
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
#[ignore = "tier:proof"]
fn production_condition_variable_releases_and_reacquires_authority() {
    let compilation = production_sync_compilation(
        r#"
        module app;
        using std.sync;
        func production_probe()
        {
            let mutex = std.sync.Mutex<u32>(7);
            let condition = std.sync.ConditionVariable();
            let mut guard = condition.wait(mutex.lock());
            let value = guard.get();
        }
    "#,
    );

    assert_lowers_without_errors(&compilation, "production_probe");
}

#[test]
#[ignore = "tier:proof"]
fn production_spin_lock_rejects_detached_authority() {
    for (body, expected) in [
        (
            "let marker = lock.instance;",
            DiagnosticKind::CheckingTrustedWitnessTransferNotProven,
        ),
        (
            "let mut original = lock.lock(); let marker = original.acquisition;",
            DiagnosticKind::CheckingIncompleteLifecycleStorage,
        ),
        (
            "let original = lock.lock(); let other = std.sync.SpinLock<u32>(8); let guard: std.sync.SpinLockGuard<u32> = { lock = &other, acquisition = original.acquisition };",
            DiagnosticKind::CheckingIncompleteLifecycleStorage,
        ),
        (
            "let mut original = lock.lock(); original.lock = &lock;",
            DiagnosticKind::CheckingMissingMutationAuthority,
        ),
        (
            "let mut original = lock; original.locked = core.atomic.initialize<u32>(0);",
            DiagnosticKind::CheckingMissingMutationAuthority,
        ),
        (
            "let forged: std.sync.SpinLock<u32> = { instance = internal std.sync.spin_lock.Marker {}, locked = core.atomic.initialize<u32>(0), value = core.memory.guarded<u32>(8) }; let guard = forged.lock();",
            DiagnosticKind::CheckingTrustedObligationNotProven,
        ),
    ] {
        let source = format!(
            r#"
            module app;
            using internal std.sync;
            using std.memory;
            using core.atomic;
            using core.memory;
            func production_probe()
            {{
                let lock = std.sync.SpinLock<u32>(7);
                {body}
            }}
        "#
        );

        let compilation = production_sync_compilation(&source);

        let checked = crate::test_support::source_function_lowering(&compilation, "production_probe");

        assert!(checked.diagnostics().has_errors(), "accepted forged authority: {source}");

        bray_testing::assert_goal_state_diagnostic_kind(checked.diagnostics(), expected);
    }
}

#[test]
#[ignore = "tier:proof"]
fn production_guard_reacquisition_retains_original_lock_dependency() {
    let application = production_sync_compilation(
        r#"
        module app;
        using internal std.sync;
        func production_probe<T>(pos guard: std.sync.MutexGuard<T>) -> std.sync.MutexGuard<T>
            requires(
                trusted std.sync.mutex.acquired(&guard.acquisition),
                std.sync.MutexGuard<T>.settled(guard = &guard),
            )
            ensures(trusted std.sync.mutex.acquired(&result.acquisition))
        {
            let mutex = guard.owner();
            trusted guard.unlock();
            return mutex.lock();
        }
    "#,
    );

    assert_lowers_without_errors(&application, "production_probe");
}

#[test]
#[ignore = "tier:proof"]
fn production_guard_cleanup_survives_loop_payload_transitions() {
    for operation in [
        "payload.inner.change();",
        "touch<Payload<T>>(payload);",
        "opaque();",
        "_ = take<T>(&mut pending);",
    ] {
        let application = production_sync_compilation(&format!(
            r#"
            trusted module app;

            using std.sync;
            struct Pending<T>
            {{
                mut value: T?;
            }}
            struct Payload<T>
            {{
                mut inner: Inner;
                mut value: T?;
            }}
            struct Inner
            {{
                mut value: u32;
                mut func change()
                {{
                    opaque();
                    self.value += 1;
                }}
            }}
            @link(name = "native")
            @symbol(name = "opaque")
            extern trusted func opaque();
            @link(name = "native")
            @symbol(name = "touch")
            extern trusted func touch<T>(pos value: &mut T);
            @link(name = "native")
            @symbol(name = "stop")
            extern trusted func stop() -> bool;
            @link(name = "native")
            @symbol(name = "take")
            extern trusted func take<T>(pos pending: &mut Pending<T>) -> T;
            @link(name = "native")
            @symbol(name = "suspend")
            extern trusted async func suspend();
            async func production_probe<T>(pos lock: &std.sync.SpinLock<Payload<T>>, pos mut pending: Pending<T>)
                with(disposable<T>())
                requires(trusted std.sync.spin_lock.valid(&lock.instance))
            {{
                while true
                {{
                    let generation: u32 =
                    {{
                        let mut guard = lock.lock();
                        let payload: &mut Payload<T> = guard.get();
                        if stop() && stop()
                        {{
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

        let checked = crate::test_support::source_function_lowering(&application, "production_probe");

        assert!(!checked.diagnostics().has_errors(), "{operation}: {:?}", checked.diagnostics());
    }
}

#[test]
fn independent_witness_survives_a_released_production_guard_in_a_loop() {
    let application = production_sync_compilation(
        r#"
        trusted module app;
        using core.memory;
        using std.sync;
        struct Marker
        {
        }
        struct Receipt
        {
            marker: Marker;
        }
        trusted predicate held(owner: &Marker);
        trusted func produce(pos payload: &u32) -> Receipt
            ensures(trusted held(owner = &result.marker))
        {
            return
            {
                marker = Marker {}
            };
        }
        func observe(pos receipt: Receipt)
            requires(trusted held(owner = &receipt.marker))
        {
        }
        func production_probe()
        {
            let lock = std.sync.SpinLock<u32>(7);
            loop
            {
                let receipt =
                {
                    let mut guard = lock.lock();
                    let payload = guard.get();
                    yield produce(&payload.*);
                };
                observe(receipt);
            }
        }
        "#,
    );

    assert_lowers_without_errors(&application, "production_probe");
}
