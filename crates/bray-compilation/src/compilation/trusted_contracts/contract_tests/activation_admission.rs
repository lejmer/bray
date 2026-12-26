use bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven;

#[test]
#[ignore = "tier:proof"]
fn activation_cursor_fields_do_not_create_or_repair_selection_authority() {
    let cases = [
        (
            "_ = bray.runtime.bootstrap.activation.execution.read(original);",
            true,
        ),
        (
            "let mut cursor: bray.runtime.bootstrap.activation.run.Cursor = { root = original.root, pointer = other }; _ = bray.runtime.bootstrap.activation.execution.read(&mut cursor);",
            false,
        ),
        (
            "let mut cursor: bray.runtime.bootstrap.activation.run.Cursor = { root = original.root, pointer = original.pointer }; _ = bray.runtime.bootstrap.activation.execution.read(&mut cursor);",
            false,
        ),
        (
            "let mut cursor: bray.runtime.bootstrap.activation.run.Cursor = { root = other, pointer = original.pointer }; _ = bray.runtime.bootstrap.activation.execution.read(&mut cursor);",
            false,
        ),
    ].into_iter().enumerate().map(|(case, (body, valid))| {
        let caller = format!(
            r#"
            trusted internal module bray.runtime.bootstrap;

            using internal bray.runtime.bootstrap.activation;
            using std.memory;
            trusted func production_probe_{case}(
                pos original: &mut bray.runtime.bootstrap.activation.run.Cursor,
                pos other: DataPointer<bray.runtime.bootstrap.activation.Header>,
            )
                requires(trusted bray.runtime.bootstrap.activation.run.selected(cursor = &original.*))
            {{
                {body}
            }}
            "#
        );

        (
            caller,
            (!valid).then_some(CheckingTrustedObligationNotProven),
            "bray.runtime.bootstrap.activation.execution.read(&mut cursor)",
            "selected",
        )
    });

    super::fixtures::assert_production_contracts(cases);
}

#[test]
#[ignore = "tier:proof"]
fn activation_tokens_require_both_producer_and_entry_authority() {
    let cases = [
        ("", Some("producer_owned")),
        (
            "requires(trusted bray.runtime.bootstrap.activation.producer_owned(owner = &token.acquisition))",
            Some("entry_authorized"),
        ),
        (
            "requires(trusted bray.runtime.bootstrap.activation.entry_authorized(owner = &token.acquisition, origin = origin))",
            Some("producer_owned"),
        ),
        (
            "requires(trusted bray.runtime.bootstrap.activation.producer_owned(owner = &token.acquisition), trusted bray.runtime.bootstrap.activation.entry_authorized(owner = &token.acquisition, origin = origin))",
            None,
        ),
    ].into_iter().enumerate().map(|(case, (requirements, missing))| {
        let caller = format!(
            r#"
            trusted internal module bray.runtime.bootstrap;

            using internal bray.runtime.bootstrap.activation;
            using internal bray.runtime.bootstrap.pool;
            trusted func production_probe_{case}(
                pos token: bray.runtime.bootstrap.activation.Producer,
                pos origin: u64,
            ) -> usize
                requires(trusted bray.runtime.bootstrap.pool.protocol_access())
                {requirements}
            {{
                return bray.runtime.bootstrap.activation.begin(token, origin);
            }}
        "#
        );

        (
            caller,
            missing.map(|_| bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            "bray.runtime.bootstrap.activation.begin(token, origin)",
            missing.unwrap_or_default(),
        )
    });

    super::fixtures::assert_production_contracts(cases);
}

#[test]
#[ignore = "tier:proof"]
fn a_producer_takes_the_frame_that_its_owner_gives_up() {
    let once = "return trusted bray.runtime.bootstrap.activation.take_inactive(frame);";

    let twice = r#"
        let first = trusted bray.runtime.bootstrap.activation.take_inactive(frame);

        return trusted bray.runtime.bootstrap.activation.take_inactive(frame);
    "#;

    let cases = [
        ("", once, false),
        ("frame", once, true),
        ("other", once, false),
        ("frame", twice, false),
    ]
    .into_iter()
    .enumerate()
    .map(|(case, (owned, body, valid))| {
        let ownership = if owned.is_empty() {
            String::new()
        } else {
            format!(
                "requires(trusted bray.runtime.bootstrap.activation.inactive_frame(frame = {owned})) \
                 ensures(!trusted bray.runtime.bootstrap.activation.inactive_frame(frame = {owned}))"
            )
        };

        let caller = format!(
            r#"
            trusted internal module bray.runtime.bootstrap;

            using internal bray.runtime.bootstrap.activation;
            trusted func production_probe_{case}(
                pos frame: DataPointer<bray.runtime.bootstrap.activation.Header>,
                pos other: DataPointer<bray.runtime.bootstrap.activation.Header>,
            ) -> bray.runtime.bootstrap.activation.Producer
                {ownership}
            {{
                {body}
            }}
            "#
        );

        (
            caller,
            (!valid).then_some(CheckingTrustedObligationNotProven),
            "return trusted bray.runtime.bootstrap.activation.take_inactive(frame)",
            "inactive_frame",
        )
    });

    super::fixtures::assert_production_contracts(cases);
}

#[test]
#[ignore = "tier:proof"]
fn inactive_execution_requires_the_exact_native_frame_and_outcome_pair() {
    let cases = [
        ("", false),
        ("trusted entry(frame = frame, outcome = outcome),", true),
        ("trusted entry(frame = other, outcome = outcome),", false),
        ("trusted entry(frame = frame, outcome = other_outcome),", false),
    ]
    .into_iter()
    .enumerate()
    .map(|(case, (authority, valid))| {
        let ended = if valid {
            "!trusted entry(frame = frame, outcome = outcome),"
        } else {
            ""
        };

        let source = format!(
            r#"
            trusted internal module bray.runtime.bootstrap.activation.inactive;

            using internal bray.runtime.bootstrap;
            using core.memory;
            using std.memory;

            func production_probe_{case}(
                pos frame: DataPointer<bray.runtime.bootstrap.activation.Header>,
                pos other: DataPointer<bray.runtime.bootstrap.activation.Header>,
                pos outcome: DataPointer<bray.runtime.bootstrap.ReportOutcome>,
                pos other_outcome: DataPointer<bray.runtime.bootstrap.ReportOutcome>,
            )
                requires(
                    {authority}
                    trusted bray.runtime.bootstrap.pool.protocol_access(),
                    trusted bray.runtime.bootstrap.activation.inactive_frame(frame = frame),
                    trusted bray.runtime.bootstrap.entry.native_entry(),
                )
                ensures(
                    {ended}
                    !trusted bray.runtime.bootstrap.activation.inactive_frame(frame = frame),
                )
            {{
                execute(frame, outcome, disposing = true);
            }}
            "#,
        );

        (
            source,
            (!valid).then_some(CheckingTrustedObligationNotProven),
            "execute(frame, outcome, disposing = true)",
            "entry",
        )
    });

    super::fixtures::assert_production_contracts(cases);
}

#[test]
#[ignore = "tier:proof"]
fn native_frame_acquisition_consumes_the_claim() {
    let cases = [
        ("return root_frame(frame);", true),
        (
            r#"
                let first = root_frame(frame);

                return root_frame(frame);
            "#,
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(case, (body, valid))| {
        let source = format!(
            r#"
            trusted internal module bray.runtime.bootstrap.execution;

            using internal bray.runtime.bootstrap.activation;

            trusted func production_probe_{case}(pos frame: &usize) -> bray.runtime.bootstrap.activation.Producer
                requires(trusted frame_input(owner = frame))
                ensures(!trusted frame_input(owner = frame))
            {{
                {body}
            }}
            "#
        );

        (
            source,
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            "return root_frame(frame)",
            "frame_input",
        )
    });

    super::fixtures::assert_production_contracts(cases);
}
