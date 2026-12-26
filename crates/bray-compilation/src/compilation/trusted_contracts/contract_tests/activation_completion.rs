use super::fixtures::{assert_lowers_without_errors, production_host_compilation};

#[test]
#[ignore = "tier:proof"]
fn activation_retirement_does_not_preserve_dispatch_ownership() {
    let cases = [
        ("invoke_retaining(cursor, 0, 0, 0, &mut outcome)", true),
        ("destroy(cursor, 0)", false),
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
fn activation_deferred_retirement_preserves_dispatch_ownership() {
    let compilation = production_host_compilation(
        r#"
        trusted internal module bray.runtime.bootstrap;

        using internal bray.runtime.bootstrap.activation.callback;
        using internal bray.runtime.bootstrap.activation.execution;
        using internal bray.runtime.bootstrap.activation.run;
        using internal bray.runtime.bootstrap.entry;
        trusted func production_probe(
            pos cursor: &mut bray.runtime.bootstrap.activation.run.Cursor,
        )
            requires(
                trusted bray.runtime.bootstrap.activation.run.selected(cursor = &cursor.*),
                trusted bray.runtime.bootstrap.entry.native_entry(),
                trusted bray.runtime.bootstrap.pool.protocol_access(),
                trusted bray.runtime.bootstrap.activation.execution.retiring(pointer = cursor.pointer),
            )
        {
            let (_, _, status, _) = trusted bray.runtime.bootstrap.activation.execution.destroy(cursor, 0);

            if status == 0
            {
                return;
            }

            _ = trusted bray.runtime.bootstrap.activation.execution.read(cursor);
        }
        "#,
    );

    assert_lowers_without_errors(&compilation, "production_probe");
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

#[test]
#[ignore = "tier:proof"]
fn inactive_cleanup_retains_only_its_independent_native_destination() {
    let cases = [
        ("", false),
        ("trusted destination(output = outcome),", true),
        ("trusted destination(output = other),", false),
    ]
    .into_iter()
    .enumerate()
    .map(|(case, (authority, valid))| {
        let source = format!(
            r#"
            trusted internal module bray.runtime.bootstrap.activation.inactive;

            using internal bray.runtime.bootstrap;
            using core.memory;
            using std.memory;

            func production_probe_{case}(
                pos mut cursor: bray.runtime.bootstrap.activation.run.Cursor,
                pos outcome: DataPointer<bray.runtime.bootstrap.ReportOutcome>,
                pos other: DataPointer<bray.runtime.bootstrap.ReportOutcome>,
            )
                requires(
                    {authority}
                    trusted bray.runtime.bootstrap.activation.run.selected(cursor = &cursor),
                    trusted bray.runtime.bootstrap.entry.native_entry(),
                    trusted bray.runtime.bootstrap.pool.protocol_access(),
                    trusted core.memory.valid_write<bray.runtime.bootstrap.ReportOutcome>(pointer = outcome, count = 1),
                    trusted core.memory.aligned_for<bray.runtime.bootstrap.ReportOutcome>(pointer = outcome),
                )
            {{
                _ = trusted resolve(cursor, outcome, disposing = true);
            }}
            "#,
        );

        (
            source,
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            "_ = trusted resolve",
            "destination",
        )
    });

    super::fixtures::assert_production_contracts(cases);
}
