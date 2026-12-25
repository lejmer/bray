use super::fixtures::production_host_compilation;
use crate::test_support::{compilation, source_function_body_key};
use bray_diagnostics::DiagnosticKind;

#[test]
fn borrowed_completion_keeps_the_selected_static_instance() {
    for (observed, valid) in [("u32", true), ("u64", false)] {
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
                storage: Uninit<u32>;
            }}
            static OWNED<T>: Owner = {{ marker = Marker {{}}, storage = core.memory.uninit<u32>() }};
            trusted predicate held(owner: &Marker);
            trusted func grant(pos owner: &Owner)
                ensures(trusted held(owner = &owner.marker)) executes(pure, total) {{}}
            func observe(pos owner: &Owner)
                requires(trusted held(owner = &owner.marker))
            {{
            }}
            func caller()
            {{
                grant(&OWNED<u32>);
                trusted observe(&OWNED<{observed}>);
            }}
            "#
        );

        bray_testing::assert_error_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}

#[test]
fn equal_const_results_retain_independent_owner_authority() {
    for (observed, valid) in [("first", true), ("second", false)] {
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

            trusted predicate active(marker: &Marker);

            const func create() -> Owner
                executes(pure, total)
            {{
                return
                {{
                    marker = Marker {{}}
                }};
            }}

            trusted func activate(pos owner: &Owner)
                ensures(trusted active(&owner.marker))
                executes(pure, total)
            {{}}

            func observe(pos owner: &Owner)
                requires(trusted active(&owner.marker))
            {{}}

            func caller()
            {{
                let first = create();
                let second = create();
                activate(&first);
                observe(&{observed});
            }}
        "#
        ));

        let body = crate::test_support::source_function_lowering(&application, "caller");

        bray_testing::assert_goal_state_diagnostic_outcome(
            body.diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
            observed,
        );
    }
}

#[test]
fn static_initializers_preserve_only_established_owner_authority() {
    for (initializer, mutation, valid) in [
        ("create()", "", true),
        ("{ let prepared = create(); yield prepared; }", "", true),
        ("Owner { marker = Marker {} }", "", false),
        ("create()", "change();", true),
        (
            "create()",
            "let address = core.memory.address_of<Owner>(&OWNER); change();",
            true,
        ),
        (
            "create()",
            "let address = core.memory.address_of<Owner>(&OWNER); publish(address); change();",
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
            struct Owner
            {{
                marker: Marker;
            }}
            trusted predicate held(marker: &Marker);
            trusted const func create() -> Owner
                ensures(trusted held(&result.marker)) executes(pure, total)
            {{
                return
                {{
                    marker = Marker {{}}
                }};
            }}
            static OWNER: Owner = {initializer};
            func observe(pos owner: &Owner)
                requires(trusted held(&owner.marker))
            {{
            }}
            @link(name = "native")
            @symbol(name = "change")
            extern func change();
            @link(name = "native")
            @symbol(name = "publish")
            extern func publish(pos pointer: DataPointer<Owner>);
            trusted func caller()
            {{
                {mutation} trusted observe(&OWNER);
            }}
        "#
        );

        let application = compilation(&source);

        let checked = crate::test_support::source_function_lowering(&application, "caller");

        bray_testing::assert_goal_state_diagnostic_outcome(
            checked.diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
            &source,
        );
    }
}

#[test]
fn static_marker_preservation_keeps_selected_instances_distinct() {
    for (expected, valid) in [(1, true), (2, false)] {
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
            trusted predicate held(marker: &Marker, identity: u32);
            trusted const func create(pos identity: u32) -> Owner
                ensures(trusted held(&result.marker, identity)) executes(pure, total)
            {{
                return
                {{
                    marker = Marker {{}}
                }};
            }}
            static OWNER<const N: u32>: Owner = create(N);
            @link(name = "native")
            @symbol(name = "opaque")
            extern func opaque();
            func observe(pos owner: &Owner, pos identity: u32)
                requires(trusted held(&owner.marker, identity)) {{}}
            func caller()
            {{
                observe(&OWNER<1>, 1);
                observe(&OWNER<2>, 2);
                opaque();
                observe(&OWNER<1>, {expected});
                observe(&OWNER<2>, 2);
            }}
        "#
        ));

        let checked = crate::test_support::source_function_lowering(&application, "caller");

        if valid {
            assert!(!checked.diagnostics().has_errors(), "{:?}", checked.diagnostics());
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                checked.diagnostics(),
                DiagnosticKind::CheckingTrustedObligationNotProven,
            );
        }
    }
}

#[test]
fn production_process_context_preserves_static_authority_on_every_platform() {
    let mut failures = Vec::new();

    for target in [
        bray_target::NativeTarget::X86_64LinuxGnu,
        bray_target::NativeTarget::X86_64WindowsMsvc,
        bray_target::NativeTarget::Aarch64MacOs,
    ] {
        let compilation = crate::test_support::production_standard_library_compilation(
            crate::SelectedTarget::for_native(target),
            "module app;",
        );

        for name in [
            "process_identity",
            "process_number",
            "identity_context",
            "argument_context_table",
            "environment_context_table",
            "directory_context",
        ] {
            let body = crate::test_support::source_function_lowering(&compilation, name);

            if body.diagnostics().has_errors() {
                failures.push((target, name, body.diagnostics().clone()));
            }
        }
    }

    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
#[ignore = "tier:proof"]
fn production_host_statics_require_mutation_authority() {
    for operation in [
        "core.atomic.store<u64, 2>(&bray.runtime.bootstrap.host.SYNCHRONIZATION, 0);",
        "let storage = &bray.runtime.bootstrap.host.SYNCHRONIZATION; core.atomic.store<u64, 2>(&storage.lock, 0);",
        "let storage = &bray.runtime.bootstrap.host.SYNCHRONIZATION; core.atomic.store<u64, 2>(&storage.key, 0);",
        "let storage = &bray.runtime.bootstrap.host.SYNCHRONIZATION; core.atomic.store<u64, 2>(&storage.main, 0);",
    ] {
        let caller = format!(
            r#"
                module app; using core.atomic; using internal bray.runtime.bootstrap.host; func production_probe()
                {{
                    {operation}
                }}
            "#
        );

        let compilation = production_host_compilation(&caller);

        let key = source_function_body_key(&compilation, "production_probe");
        let source_id = key.source().source_id();

        let checked = compilation
            .semantic_unit_diagnostics_with_cancellation(key, &compilation.state.cancellation)
            .expect("the production caller retains its semantic diagnostics");

        let diagnostics = checked
            .iter()
            .filter(|diagnostic| diagnostic.primary_span().is_some_and(|span| span.source_id() == source_id))
            .collect::<Vec<_>>();

        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| { diagnostic.kind() != DiagnosticKind::BindingUndeclaredDependency }),
            "{diagnostics:?}"
        );

        assert!(
            !diagnostics.is_empty(),
            "safe internal access must not mutate protected storage: {operation}: {:?}",
            diagnostics
        );
    }
}
