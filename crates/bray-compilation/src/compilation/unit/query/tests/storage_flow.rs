use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn a_scoped_exit_error_without_a_receiver_is_reported_at_once() {
    for (execution, invocation) in [("", "collect"), ("async ", "await collect")] {
        let source = r#"
        module app;
        struct Value
        {
            value: bool;
            func read() -> bool
            {
                return self.value;
            }
        }
        struct Failure
        {
            value: &Value;
            destruct()
            {
                assert(self.value.read());
            }
        }
        struct Resource
        {
            value: Value;
            enter() -> &Value
            {
                return &self.value;
            }
            exit(pos lease: &Value) -> Result<unit, Failure>
            {
                return Error(Failure { value = lease });
            }
        }
        Executionfunc collect(pos resource: &Resource, pos reporting: bool) -> Result<unit, Failure>
        {
            if !reporting
            {
                return Ok(unit);
            }

            _ = with lease = resource
            {
                return Ok(unit);
            };
            return Ok(unit);
        }
        async func caller(pos resource: &Resource)
        {
            _ = Invocation(resource, true);
        }

        async func quiet(pos resource: &Resource)
        {
            _ = Invocation(resource, false);
        }
        "#
        .replace("Execution", execution)
        .replace("Invocation", invocation);

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{execution}: {diagnostics:#?}");

        for (name, reports) in [("collect", true), ("caller", false)] {
            let key = crate::test_support::source_function_body_key(&compilation, name);

            let lowered = compilation.lowered_unit(key).expect("report-producing body lowers");

            assert!(!lowered.diagnostics().has_errors(), "{:#?}", lowered.diagnostics());

            let unit = crate::test_support::lowered_mir(&lowered);

            assert_eq!(
                unit.validate(),
                Ok(()),
                "{execution}{name} preserves MIR ownership and edge contracts"
            );

            assert_eq!(
                unit.operations().iter().any(|operation| matches!(
                    operation.kind(),
                    bray_ir::MirOperationKind::Async(bray_ir::MirAsyncOperation::ReportCleanupIncident { .. })
                )),
                reports,
                "{execution}{name} reports the error where the exit returns it"
            );
        }
    }
}

#[test]
fn conversions_with_panicking_child_conversions_are_accepted() {
    for (source, target) in [
        ("Doomed?", "Target?"),
        ("[Doomed; 0]", "[Target; 0]"),
        ("[Doomed; 1]", "[Target; 1]"),
        ("Doomed", "Target"),
    ] {
        let source = r#"
        module app;
        struct Doomed {}
        struct Target {}
        impl DoomedConversion = Doomed(ConvertTo<Target>)
        {
            consume func convert() -> Target
            {
                panic("");
            }
        }
        func caller(pos value: Input) -> Output
        {
            return value as Output;
        }
        "#
        .replace("Input", source)
        .replace("Output", target);

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
    }
}
