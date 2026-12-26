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
                pos callbacks: bray.runtime.bootstrap.activation.callback.Callbacks,
                pos outcome: &mut bray.runtime.bootstrap.activation.Progress,
            )
                requires(
                    trusted bray.runtime.bootstrap.entry.native_entry(),
                    trusted bray.runtime.bootstrap.pool.protocol_access(),
                )
                {requirements}
            {{
                _ = bray.runtime.bootstrap.activation.execution.invoke_retaining(cursor, callbacks, 0, 0, outcome);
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
fn activation_callback_requires_one_exact_authorized_invocation() {
    let authorized = "trusted bray.runtime.bootstrap.activation.callback.authorized(owner = &owner.acquisition)";

    let outputs = "trusted bray.runtime.bootstrap.activation.callback.outputs_owned(owner = &owner.acquisition)";

    let other_authorized = "trusted bray.runtime.bootstrap.activation.callback.authorized(owner = &other.acquisition)";

    let other_outputs = "trusted bray.runtime.bootstrap.activation.callback.outputs_owned(owner = &other.acquisition)";
    let invoke = "_ = bray.runtime.bootstrap.activation.callback.invoke(callback, owner);";

    use bray_diagnostics::DiagnosticKind;

    let requirement = DiagnosticKind::CheckingTrustedObligationNotProven;
    let separation = DiagnosticKind::CheckingTrustedWitnessTransferNotProven;

    let contracts = [
        // Both requirements are missing, and the canonical requirement set reports either.
        (String::new(), invoke, Some(requirement), invoke, "authorized|outputs_owned"),
        (authorized.to_owned(), invoke, Some(requirement), invoke, "outputs_owned"),
        (outputs.to_owned(), invoke, Some(requirement), invoke, "authorized"),
        (
            format!("{other_authorized}, {outputs}"),
            invoke,
            Some(requirement),
            invoke,
            "authorized",
        ),
        (
            format!("{authorized}, {other_outputs}"),
            invoke,
            Some(requirement),
            invoke,
            "outputs_owned",
        ),
        (format!("{authorized}, {outputs}"), invoke, None, invoke, ""),
        (
            format!("{authorized}, {outputs}"),
            r#"
                let reconstructed: bray.runtime.bootstrap.activation.callback.Invocation =
                {
                    acquisition = owner.acquisition,
                    execution = other.execution,
                    descriptor = owner.descriptor,
                    context = owner.context,
                    operation = owner.operation,
                    progress = owner.progress,
                    records = owner.records,
                    driver = owner.driver,
                    admission = owner.admission,
                    thread = owner.thread
                };

                _ = trusted bray.runtime.bootstrap.activation.callback.invoke(callback, reconstructed);
            "#,
            Some(separation),
            "acquisition = owner.acquisition",
            "authorized|outputs_owned",
        ),
    ];

    let double_invocation = contracts.len();

    let cases = contracts
        .into_iter()
        .enumerate()
        .map(|(case, (requirements, body, expected, site, predicate))| {
            let requirements = if requirements.is_empty() {
                requirements
            } else {
                format!(", {requirements}")
            };

            let caller = format!(
                r#"
            trusted internal module bray.runtime.bootstrap;

            using internal bray.runtime.bootstrap.activation;
            using internal bray.runtime.bootstrap.entry;
            trusted func production_probe_{case}(
                pos callback: bray.runtime.bootstrap.activation.callback.Invoke,
                pos owner: bray.runtime.bootstrap.activation.callback.Invocation,
                pos other: bray.runtime.bootstrap.activation.callback.Invocation,
            )
                requires(trusted bray.runtime.bootstrap.entry.native_entry(){requirements})
            {{
                {body}
            }}
            "#
            );

            (caller, expected, site, predicate)
        });

    let caller = format!(
        r#"
        trusted internal module bray.runtime.bootstrap;

        using internal bray.runtime.bootstrap.activation;
        using internal bray.runtime.bootstrap.entry;
        trusted func production_probe_{double_invocation}(
            pos callback: bray.runtime.bootstrap.activation.callback.Invoke,
            pos owner: bray.runtime.bootstrap.activation.callback.Invocation,
        )
            requires(
                trusted bray.runtime.bootstrap.entry.native_entry(),
                trusted bray.runtime.bootstrap.activation.callback.authorized(owner = &owner.acquisition),
                trusted bray.runtime.bootstrap.activation.callback.outputs_owned(owner = &owner.acquisition),
            )
        {{
            _ = trusted bray.runtime.bootstrap.activation.callback.invoke(callback, owner);
            _ = trusted bray.runtime.bootstrap.activation.callback.invoke(callback, owner);
        }}
    "#
    );

    let double_invocation = (
        caller,
        Some(DiagnosticKind::CheckingUseOfMovedStorage),
        "_ = trusted bray.runtime.bootstrap.activation.callback.invoke",
        "",
    );

    super::fixtures::assert_production_contracts(cases.chain(std::iter::once(double_invocation)));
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
