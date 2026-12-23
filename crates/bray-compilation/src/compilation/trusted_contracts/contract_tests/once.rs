use super::fixtures::{assert_lowers_without_errors, body_belongs_to, production_sync_compilation};
use bray_diagnostics::DiagnosticKind;

#[test]
#[ignore = "tier:proof"]
fn production_once_declarations_check_their_own_bodies() {
    let application = production_sync_compilation("module app;");
    let mut failures = Vec::new();
    let mut missing = ["Once", "Lazy"].into_iter().collect::<std::collections::BTreeSet<_>>();

    for key in application
        .declared_unit_keys_for_test()
        .expect("fixture declarations must resolve their units")
    {
        if key.kind() != bray_bound_tree::BoundUnitKind::CallableBody
            || !body_belongs_to(&application, &key, &[&["std", "sync", "once"]], &["Once", "Lazy"])
        {
            continue;
        }

        missing.retain(|name| !body_belongs_to(&application, &key, &[], &[*name]));

        let certified = crate::test_support::declaration_diagnostics(&application, &key.clone());

        if certified.has_errors() {
            failures.push((
                key.source().syntax().source_id().raw(),
                key.source().syntax().full_range(),
                format!("{:?}", certified),
            ));
        }

        let checked = application
            .lowered_unit(key.clone())
            .expect("fixture callable must lower successfully");

        if checked.diagnostics().has_errors() {
            failures.push((
                key.source().syntax().source_id().raw(),
                key.source().syntax().full_range(),
                format!("{:?}", checked.diagnostics()),
            ));
        }
    }

    assert!(missing.is_empty(), "no checked body for {missing:?}");
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
#[ignore = "tier:proof"]
fn production_once_and_lazy_owners_keep_cleanup_authority() {
    for body in [
        "let once = std.sync.Once<u32>(); let value = once.get_or_init(callback);",
        "let lazy = std.sync.Lazy<u32>(callback); let value = lazy.get();",
    ] {
        let source = format!(
            r#"
        module app;

        using std.sync;
        func production_probe(pos callback: func() -> u32)
        {{
            {body}
        }}
    "#
        );

        let application = production_sync_compilation(&source);

        let checked = crate::test_support::source_function_lowering(&application, "production_probe");

        assert!(!checked.diagnostics().has_errors(), "{body}: {:?}", checked.diagnostics());
    }
}

#[test]
#[ignore = "tier:proof"]
fn production_once_rejects_fabricated_instance_and_attempt_authority() {
    for body in [
        "let once: std.sync.Once<u32> = { instance = std.sync.once.Marker {}, state = { phase = core.atomic.initialize<u32>(0), owner = core.atomic.initialize<usize>(0), value = core.memory.guarded<Uninit<u32>>(std.memory.uninit<u32>()) } }; let value = once.get_or_init(callback);",
        "let once = std.sync.Once<u32>(); let attempt: std.sync.once.Attempt<u32> = { once = &once, acquisition = std.sync.once.Marker {} }; let value = attempt.publish(7);",
    ] {
        let source = format!(
            r#"
            module app;

            using core.atomic;
            using core.memory;
            using std.memory;
            using std.sync;
            func production_probe(pos callback: func() -> u32)
            {{
                {body}
            }}
        "#
        );

        let application = production_sync_compilation(&source);

        let checked = crate::test_support::source_function_lowering(&application, "production_probe");

        bray_testing::assert_goal_state_diagnostic_kind(
            checked.diagnostics(),
            DiagnosticKind::CheckingTrustedObligationNotProven,
        );
    }
}

#[test]
#[ignore = "tier:proof"]
fn static_once_keeps_initializer_authority() {
    let application = production_sync_compilation(
        r#"
        module app;

        using std.sync;
        static CELL: std.sync.Once<u32> = std.sync.Once<u32>();
        func caller(pos callback: func() -> u32)
        {
            let value = CELL.get_or_init(callback);
        }
    "#,
    );

    assert_lowers_without_errors(&application, "caller");
}

#[test]
#[ignore = "tier:proof"]
fn production_constant_owner_constructors_preserve_pairing_and_reject_fabrication() {
    let locked = "locked = core.atomic.initialize<u32>(0)";
    let lock_storage = format!("{locked}, value = core.memory.guarded<u32>(7)");

    let once_state = "state = { phase = core.atomic.initialize<u32>(0), owner = core.atomic.initialize<usize>(0), value = core.memory.guarded<Uninit<u32>>(std.memory.uninit<u32>()) }";

    for (owner, construction, module, replaced, storage, use_owner, taken_apart) in [
        (
            "SpinLock",
            "std.sync.SpinLock<u32>(7)",
            "spin_lock",
            locked,
            lock_storage.as_str(),
            "_ = moved.lock();",
            DiagnosticKind::CheckingTrustedWitnessTransferNotProven,
        ),
        (
            "Once",
            "std.sync.Once<u32>()",
            "once",
            once_state,
            once_state,
            "_ = moved.get_or_init(callback);",
            // `Once` has a destructor, so nothing can take its marker out of it.
            DiagnosticKind::CheckingIncompleteLifecycleStorage,
        ),
    ] {
        let replacement = format!("owner.{replaced};");

        let fabricated =
            format!("let forged: std.sync.{owner}<u32> = {{ instance = std.sync.{module}.Marker {{}}, {storage} }};");

        let reconstructed = format!(
            "let original = {construction}; let forged: std.sync.{owner}<u32> = {{ instance = original.instance, {storage} }};"
        );

        for (change, expected) in [
            (String::new(), None),
            (replacement, Some(DiagnosticKind::CheckingMissingMutationAuthority)),
            (fabricated, Some(DiagnosticKind::CheckingTrustedObligationNotProven)),
            (reconstructed, Some(taken_apart)),
        ] {
            let source = format!(
                r#"
                module app;

                using core.atomic;
                using core.memory;
                using std.memory;
                using internal std.sync;

                func production_probe(pos callback: func() -> u32)
                {{
                    let constructed = {construction};
                    let mut owner: std.sync.{owner}<u32> = constructed;
                    {change}
                    let moved = owner;
                    {use_owner}
                }}
                "#
            );

            let application = production_sync_compilation(&source);

            let checked = crate::test_support::source_function_lowering(&application, "production_probe");

            match expected {
                Some(kind) => bray_testing::assert_goal_state_diagnostic_kind(checked.diagnostics(), kind),
                None => assert!(!checked.diagnostics().has_errors(), "{source}: {:?}", checked.diagnostics()),
            }
        }
    }
}
