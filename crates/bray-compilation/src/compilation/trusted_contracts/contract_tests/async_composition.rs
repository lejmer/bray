use super::fixtures::standard_library;
use crate::test_support::{FixtureCases, source_function_body_key};
use bray_diagnostics::DiagnosticKind;

#[test]
fn async_ownership_composition_checks_real_source_transitions() {
    let source =
        include_str!("../../../../../../xtask/fixtures/runtime-products/execution/async-ownership-composition.bray");

    let compilation =
        crate::test_support::production_standard_library_compilation(crate::SelectedTarget::baseline(), source);

    let source_id = source_function_body_key(&compilation, "main").source().source_id();

    let keys = compilation.declared_unit_keys().expect("composition units are declared");

    for key in keys.iter().filter(|key| {
        key.kind() == bray_bound_tree::BoundUnitKind::CallableBody && key.source().source_id() == source_id
    }) {
        let properties = crate::test_support::declaration_diagnostics(&compilation, &key.clone());

        assert!(!properties.has_errors(), "{key:?}: {:?}", properties);

        let checked = compilation
            .lowered_unit(key.clone())
            .expect("every composition function and lifecycle body lowers");

        assert!(!checked.diagnostics().has_errors(), "{key:?}: {:?}", checked.diagnostics());
    }
}

#[test]
fn async_ownership_composition_rejects_fabricated_and_moved_owners() {
    let source =
        include_str!("../../../../../../xtask/fixtures/runtime-products/execution/async-ownership-composition.bray");

    let cases = [
        (
            "acquire(false)",
            r#"ChildCleanup
        {
            marker = Marker
            {
            },
            cancelled = false,
            visits = 0
        }"#,
            "produce",
            DiagnosticKind::CheckingTrustedObligationNotProven,
        ),
        (
            "let pending = trusted child(owner).start();",
            r#"let pending = trusted child(owner).start();
    trusted observe(&owner);"#,
            "main",
            DiagnosticKind::CheckingUseOfMovedStorage,
        ),
        (
            "await trusted owner.advance();",
            r#"let pending = trusted owner.advance();
        trusted observe(&owner);
        await pending;"#,
            "transport",
            DiagnosticKind::CheckingConflictingBorrow,
        ),
    ];

    let sources = cases.map(|(original, replacement, ..)| {
        assert_eq!(source.matches(original).count(), 1);

        source
            .replace("module async_ownership_composition;", "module app;")
            .replace(original, replacement)
    });

    let fixture = FixtureCases::new(&standard_library(), sources);

    for (case, (_, _, body, expected)) in cases.into_iter().enumerate() {
        let lowered = fixture.function_lowering(case, body);

        bray_testing::assert_goal_state_diagnostic_kind(lowered.diagnostics(), expected);
    }
}

#[test]
#[ignore = "tier:proof"]
fn composition_requires_the_exact_pending_owner() {
    let cases = [
        ("", false),
        (
            "requires(trusted bray.runtime.bootstrap.activation.composition.composition_pending(owner = &other))",
            false,
        ),
        (
            "requires(trusted bray.runtime.bootstrap.activation.composition.composition_pending(owner = &owner))",
            true,
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(case, (requirement, valid))| {
        let caller = format!(
            r#"
            trusted internal module bray.runtime.bootstrap;

            using internal bray.runtime.bootstrap.activation.composition;
            using internal bray.runtime.bootstrap.entry;
            using internal bray.runtime.bootstrap.pool;
            trusted func production_probe_{case}(
                pos owner: bray.runtime.bootstrap.activation.composition.Composition,
                pos other: bray.runtime.bootstrap.activation.composition.Composition,
            ) -> usize
                requires(
                    trusted bray.runtime.bootstrap.pool.protocol_access(),
                    trusted bray.runtime.bootstrap.entry.native_entry(),
                )
                {requirement}
            {{
                return bray.runtime.bootstrap.activation.composition.compose_owned(owner);
            }}
        "#
        );

        (
            caller,
            (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
            "return bray.runtime.bootstrap.activation.composition.compose_owned(owner)",
            "composition_owned",
        )
    });

    super::fixtures::assert_production_contracts(cases);
}
