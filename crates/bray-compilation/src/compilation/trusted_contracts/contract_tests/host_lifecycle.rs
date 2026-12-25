use super::fixtures::production_host_compilation;
use crate::test_support::source_function_body_key;
use bray_diagnostics::DiagnosticKind;

#[test]
#[ignore = "tier:proof"]
fn production_retained_exit_execution_contracts_are_verified() {
    let compilation = production_host_compilation("module app;");

    for name in [
        "host_anchor",
        "access_prepared_host",
        "load_attachment_identity",
        "current_attachment_locked",
        "grow",
        "insert_attachment",
        "enter_attachment_locked",
        "select_attachment_exit",
        "release_attachment_exit",
    ] {
        let key = source_function_body_key(&compilation, name);

        let checked = crate::test_support::declaration_diagnostics(&compilation, &key);

        assert!(!checked.has_errors(), "{name}: {checked:#?}");
    }
}

#[test]
#[ignore = "tier:proof"]
fn native_exit_authority_is_required_by_actual_production_operations() {
    super::fixtures::assert_production_probes(
        &[
            ("probe_explicit_scope", Some(DiagnosticKind::CheckingTrustedObligationNotProven)),
            ("probe_admitted_scope", None),
            (
                "probe_fabricated_scope",
                Some(DiagnosticKind::CheckingTrustedObligationNotProven),
            ),
            ("probe_copied_scope", Some(DiagnosticKind::CheckingTrustedObligationNotProven)),
            (
                "probe_native_scope_without_entry",
                Some(DiagnosticKind::CheckingTrustedObligationNotProven),
            ),
            (
                "probe_attachment_leave",
                Some(DiagnosticKind::CheckingTrustedObligationNotProven),
            ),
            (
                "probe_attachment_enter",
                Some(DiagnosticKind::CheckingTrustedObligationNotProven),
            ),
            (
                "probe_acquire_attachment",
                Some(DiagnosticKind::CheckingTrustedObligationNotProven),
            ),
            ("probe_mark_main", Some(DiagnosticKind::CheckingTrustedObligationNotProven)),
            (
                "probe_fabricated_owner",
                Some(DiagnosticKind::CheckingTrustedObligationNotProven),
            ),
            (
                "probe_thread_storage_exit",
                Some(DiagnosticKind::CheckingTrustedObligationNotProven),
            ),
            (
                "probe_finish_native_attachment",
                Some(DiagnosticKind::CheckingTrustedObligationNotProven),
            ),
        ],
        &[
            ("probe_explicit_scope", "let unadmitted"),
            ("probe_copied_scope", "finish_attachment(&fake)"),
            ("probe_acquire_attachment", "attachment.acquire()"),
            ("probe_native_scope_without_entry", "native_exit_scope(std.memory.null"),
            ("probe_attachment_leave", "thread_attachment_leave()"),
            ("probe_attachment_enter", "thread_attachment_enter()"),
            ("probe_mark_main", "thread_attachment_mark_main()"),
            ("probe_thread_storage_exit", "thread_storage_exit(std.memory.null"),
            ("probe_finish_native_attachment", "finish_native_attachment(std.memory.null"),
        ],
        super::fixtures::check_probe_storage,
    );
}

#[test]
#[ignore = "tier:proof"]
fn production_exit_completion_validates_its_producer_and_total_retirement() {
    let compilation = production_host_compilation("module app;");

    let exit_source = source_function_body_key(&compilation, "thread_attachment_leave")
        .source()
        .source_id();

    for key in compilation
        .declared_unit_keys()
        .expect("fixture declarations must resolve their units")
        .into_iter()
        .filter(|key| {
            key.kind() == bray_bound_tree::BoundUnitKind::CallableBody && key.source().source_id() == exit_source
        })
    {
        let checked = compilation
            .lowered_unit(key.clone())
            .expect("fixture callable must lower successfully");

        assert!(!checked.diagnostics().has_errors(), "{key:?}: {checked:#?}");
    }

    for name in [
        "request_attachment_exit",
        "select_attachment_exit",
        "finish_attachment",
    ] {
        let key = source_function_body_key(&compilation, name);

        let checked = compilation
            .lowered_unit(key.clone())
            .expect("production exit completion must retain its checked result");

        assert!(!checked.diagnostics().has_errors(), "{name}: {checked:#?}");
    }
}

#[test]
#[ignore = "tier:proof"]
fn production_lease_destructor_checks_and_remains_total() {
    let compilation = production_host_compilation("module app;");

    let access_source = source_function_body_key(&compilation, "host_access").source().source_id();

    let key = compilation
        .declared_unit_keys()
        .expect("fixture declarations must resolve their units")
        .into_iter()
        .find(|key| {
            key.kind() == bray_bound_tree::BoundUnitKind::CallableBody
                && key.declared_owner().kind() == bray_symbols::SymbolKind::Destructor
                && key.source().source_id() == access_source
        })
        .expect("actual acquisition lease destructor must exist");

    let checked = compilation
        .lowered_unit(key.clone())
        .expect("fixture callable must lower successfully");

    assert!(!checked.diagnostics().has_errors(), "{checked:#?}");

    let proof = crate::test_support::declaration_diagnostics(&compilation, &key);

    assert!(!proof.has_errors(), "{proof:#?}");

    assert!(!proof.has_errors());
}

#[test]
#[ignore = "tier:proof"]
fn production_selected_exit_destructor_checks_its_mandatory_cleanup() {
    let compilation = production_host_compilation("module app;");

    let exit_source = source_function_body_key(&compilation, "thread_attachment_leave")
        .source()
        .source_id();

    let key = compilation
        .declared_unit_keys()
        .expect("fixture declarations must resolve their units")
        .into_iter()
        .find(|key| {
            key.kind() == bray_bound_tree::BoundUnitKind::CallableBody
                && key.declared_owner().kind() == bray_symbols::SymbolKind::Destructor
                && key.source().source_id() == exit_source
        })
        .expect("actual selected exit destructor must exist");

    let checked = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

    assert!(!checked.diagnostics().has_errors(), "{checked:#?}");
}

#[test]
#[ignore = "tier:proof"]
fn production_retirement_owner_preserves_its_frozen_row_and_lock() {
    super::fixtures::assert_production_probes(
        &[
            ("probe_retirement_move", None),
            ("probe_retirement_frozen_host", None),
            (
                "probe_retirement_identity_write",
                Some(DiagnosticKind::CheckingMissingMutationAuthority),
            ),
            (
                "probe_retirement_lease_write",
                Some(DiagnosticKind::CheckingMissingMutationAuthority),
            ),
        ],
        &[],
        super::fixtures::check_probe_storage,
    );
}

#[test]
#[ignore = "tier:proof"]
fn lease_holders_can_terminate_but_target_abort_is_not_total_execution() {
    let variants = [
        ("abort", "trusted core.target.abort();"),
        ("panic", "panic(\"lease invariant failed\");"),
    ];

    let mut caller = String::from(
        r#"
            trusted internal module bray.runtime.bootstrap.host;
        "#,
    );

    for (name, operation) in variants {
        let (modifier, capabilities) = if name == "abort" {
            ("trusted ", "uses(intrinsic)")
        } else {
            ("", "")
        };

        caller.push_str(&format!(
            r#"
            {modifier}func guarded_{name}() {capabilities}
            {{
                let lease = trusted host_access();

                if !lease.active
                {{
                    {operation}
                }}

                let anchor = trusted host_anchor(&lease);
            }}

            {modifier}func terminal_{name}() {capabilities}
            {{
                let lease = trusted host_access();

                {operation}
            }}
            "#
        ));
    }

    let compilation = production_host_compilation(&caller);

    for (name, operation) in variants {
        for function in [format!("guarded_{name}"), format!("terminal_{name}")] {
            let checked = compilation
                .lowered_unit(source_function_body_key(&compilation, &function))
                .expect("target termination must retain its checked result");

            assert!(!checked.diagnostics().has_errors(), "{operation}: {checked:#?}");
        }
    }

    let compilation = crate::test_support::compilation(
        r#"
        trusted module app;

        using core.target;
        trusted func production_probe()
            executes(total)
            uses(intrinsic)
        {
            trusted core.target.abort();
        }
    "#,
    );

    let checked = crate::test_support::declaration_diagnostics(
        &compilation,
        &source_function_body_key(&compilation, "production_probe"),
    );

    assert!(checked.has_errors());

    bray_testing::assert_goal_state_diagnostic_kind(&checked, DiagnosticKind::CheckingExecutionGuaranteeNotProven);
}

#[test]
#[ignore = "tier:proof"]
fn owned_exit_witnesses_move_into_their_consuming_operation() {
    let compilation = crate::test_support::compilation(
        r#"
        trusted module app;
        struct Owner
        {
            value: u64;
        }
        trusted predicate valid(owner: &Owner);
        @link(name = "native")
        @symbol(name = "owner")
        extern trusted func owner() -> Owner
            ensures(trusted valid(owner = &result));
        @link(name = "native")
        @symbol(name = "consume_owner")
        extern trusted func consume_owner(pos owner: Owner)
            requires(trusted valid(owner = &owner));
        func caller()
        {
            let value = owner();
            trusted consume_owner(value);
        }
    "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );
}
