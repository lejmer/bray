use crate::test_support::source_function_body_key;

#[test]
#[ignore = "tier:proof"]
fn inactive_exit_authority_requires_the_unchanged_whole_owner() {
    let cases = [
        ("inspect(&selected);", true),
        (
            r#"
            let moved = selected;
            trusted inspect(&moved);
        "#,
            true,
        ),
        (
            r#"
            selected.domain_cleanup = none;
            inspect(&selected);
        "#,
            false,
        ),
        (
            r#"
                let fake: AttachmentExit =
                {
                    identity = selected.identity,
                    native_thread = selected.native_thread,
                    domain_cleanup = none
                };
                inspect(&fake);
            "#,
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(case, (body, valid))| {
        let body = body.replace("inspect(", &format!("inspect_{case}("));

        let caller = format!(
            r#"
            trusted internal module bray.runtime.bootstrap.host;

            trusted func inspect_{case}(pos owner: &AttachmentExit)
                requires(trusted attachment_exit_selected(owner = owner))
            {{
            }}

            trusted func production_probe_{case}(pos mut selected: AttachmentExit)
                requires(trusted attachment_exit_selected(owner = &selected))
            {{
                {body}
            }}
        "#
        );

        (
            caller,
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            "inspect_",
            "attachment_exit_selected",
        )
    });

    super::fixtures::assert_production_contracts(cases);
}

#[test]
#[ignore = "tier:proof"]
fn activation_dispatch_requires_exact_native_ownership() {
    let cases = [
        ("", false),
        (
            "requires(trusted bray.runtime.bootstrap.activation.run.selected(cursor = other))",
            false,
        ),
        (
            "requires(trusted bray.runtime.bootstrap.activation.run.selected(cursor = &cursor.*))",
            true,
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(case, (requirements, valid))| {
        let caller = format!(
            r#"
            trusted internal module bray.runtime.bootstrap;

            using internal bray.runtime.bootstrap.activation;
            using internal bray.runtime.bootstrap.entry;
            trusted func production_probe_{case}(
                pos cursor: &mut bray.runtime.bootstrap.activation.run.Cursor,
                pos other: &bray.runtime.bootstrap.activation.run.Cursor,
            )
                requires(
                    trusted bray.runtime.bootstrap.entry.native_entry(),
                    trusted bray.runtime.bootstrap.pool.protocol_access(),
                )
                {requirements}
            {{
                let mut outcome = bray.runtime.bootstrap.activation.empty_progress();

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
fn activation_callback_requires_the_ready_descriptor() {
    let cases = [
        ("", false),
        (
            "requires(trusted bray.runtime.bootstrap.activation.callback.ready(descriptor = other))",
            false,
        ),
        (
            "requires(trusted bray.runtime.bootstrap.activation.callback.ready(descriptor = descriptor))",
            true,
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(case, (requirement, valid))| {
        let caller = format!(
            r#"
            trusted internal module bray.runtime.bootstrap;

            using internal bray.runtime.bootstrap.activation;
            using internal bray.runtime.bootstrap.entry;
            trusted func production_probe_{case}(
                pos descriptor: DataPointer<bray.runtime.bootstrap.activation.Descriptor>,
                pos other: DataPointer<bray.runtime.bootstrap.activation.Descriptor>,
                pos frame: usize,
                pos progress: &mut bray.runtime.bootstrap.activation.Progress,
            )
                requires(trusted bray.runtime.bootstrap.entry.native_entry())
                {requirement}
            {{
                bray.runtime.bootstrap.activation.callback.call(descriptor, frame, 0, 0, progress);
            }}
        "#
        );

        (
            caller,
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            "bray.runtime.bootstrap.activation.callback.call",
            "ready",
        )
    });

    super::fixtures::assert_production_contracts(cases);
}

#[test]
#[ignore = "tier:proof"]
fn activation_header_access_retains_ownership_and_excludes_overlapping_borrows() {
    let cases = [
        (
            "_ = trusted bray.runtime.bootstrap.activation.execution.read(cursor); _ = trusted bray.runtime.bootstrap.activation.execution.read(cursor);",
            true,
        ),
        (
            "let header = trusted bray.runtime.bootstrap.activation.execution.access(cursor); header.state = 1;",
            true,
        ),
        (
            "let mut forged: bray.runtime.bootstrap.activation.run.Cursor = { root = cursor.root, pointer = other }; let header = bray.runtime.bootstrap.activation.execution.access(&mut forged); header.state = 1;",
            false,
        ),
        (
            "let left = trusted bray.runtime.bootstrap.activation.execution.access(cursor); let right = trusted bray.runtime.bootstrap.activation.execution.access(cursor); left.state = 1; right.state = 2;",
            false,
        ),
    ].into_iter().enumerate().map(|(case, (body, valid))| {
        let source = format!(
            r#"
            trusted internal module bray.runtime.bootstrap;

            using internal bray.runtime.bootstrap.activation;
            trusted func production_probe_{case}(
                pos cursor: &mut bray.runtime.bootstrap.activation.run.Cursor,
                pos other: DataPointer<bray.runtime.bootstrap.activation.Header>,
            )
                requires(trusted bray.runtime.bootstrap.activation.run.selected(cursor = &cursor.*))
            {{
                {body}
            }}
            "#
        );

        (source, body, valid)
    }).collect::<Vec<_>>();

    let sources = cases.iter().map(|(source, ..)| source.as_str()).collect::<Vec<_>>();
    let compilation = super::fixtures::production_host_compilation_with_callers(&sources);
    let mut failures = Vec::new();

    for (case, (_, body, valid)) in cases.into_iter().enumerate() {
        let checked = compilation
            .lowered_unit(source_function_body_key(&compilation, &format!("production_probe_{case}")))
            .expect("fixture callable reaches lowering");

        if checked.diagnostics().has_errors() == valid {
            failures.push(format!("{body}: {:?}", checked.diagnostics()));
        }
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
