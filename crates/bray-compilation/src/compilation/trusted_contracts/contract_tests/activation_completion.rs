#[test]
#[ignore = "tier:proof"]
fn activation_retirement_does_not_preserve_dispatch_ownership() {
    let cases = [
        ("invoke_retaining(cursor, 0, 0, 0, &mut outcome)", true),
        ("destroy(cursor)", false),
    ]
    .into_iter()
    .enumerate()
    .map(|(case, (action, valid))| {
        let caller = format!(
            r#"
            trusted internal module bray.runtime.bootstrap;

            using internal bray.runtime.bootstrap.activation;
            using internal bray.runtime.bootstrap.entry;
            trusted func production_probe_{case}(
                pos cursor: &mut bray.runtime.bootstrap.activation.run.Cursor,
            )
                requires(
                    trusted bray.runtime.bootstrap.activation.run.selected(cursor = &cursor.*),
                    trusted bray.runtime.bootstrap.entry.native_entry(),
                    trusted bray.runtime.bootstrap.pool.protocol_access(),
                    trusted bray.runtime.bootstrap.activation.execution.retiring(pointer = cursor.pointer),
                )
            {{
                let mut outcome = bray.runtime.bootstrap.activation.empty_progress();

                _ = trusted bray.runtime.bootstrap.activation.execution.{action};
                _ = bray.runtime.bootstrap.activation.execution.invoke_retaining(cursor, 0, 0, 0, &mut outcome);
            }}
            "#
        );

        (
            caller,
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            "_ = bray.runtime.bootstrap.activation.execution.invoke_retaining",
            "selected",
        )
    });

    super::fixtures::assert_production_contracts(cases);
}

#[test]
#[ignore = "tier:proof"]
fn activation_completion_requires_the_exact_admitted_destination() {
    let cases = [
        ("", false),
        (
            "requires(trusted bray.runtime.bootstrap.activation.execution.completion_destination(pointer = other, address = destination))",
            false,
        ),
        (
            "requires(trusted bray.runtime.bootstrap.activation.execution.completion_destination(pointer = cursor.pointer, address = other_destination))",
            false,
        ),
        (
            "requires(trusted bray.runtime.bootstrap.activation.execution.completion_destination(pointer = cursor.pointer, address = destination))",
            true,
        ),
    ].into_iter().enumerate().map(|(case, (requirement, valid))| {
        let caller = format!(
            r#"
            trusted internal module bray.runtime.bootstrap;

            using internal bray.runtime.bootstrap.activation;
            using internal bray.runtime.bootstrap.entry;
            trusted func production_probe_{case}(
                pos cursor: &mut bray.runtime.bootstrap.activation.run.Cursor,
                pos other: DataPointer<bray.runtime.bootstrap.activation.Header>,
                pos destination: usize,
                pos other_destination: usize,
            )
                requires(
                    trusted bray.runtime.bootstrap.activation.run.selected(cursor = &cursor.*),
                    trusted bray.runtime.bootstrap.entry.native_entry(),
                    trusted bray.runtime.bootstrap.pool.protocol_access(),
                )
                {requirement}
            {{
                let mut outcome = bray.runtime.bootstrap.activation.empty_progress();

                _ = bray.runtime.bootstrap.activation.execution.invoke_retaining(cursor, 0, 4, destination, &mut outcome);
            }}
        "#
        );

        (caller, (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven), "_ = bray.runtime.bootstrap.activation.execution.invoke_retaining", "completion_destination")
    });

    super::fixtures::assert_production_contracts(cases);
}
