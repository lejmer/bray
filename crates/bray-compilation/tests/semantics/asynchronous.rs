use crate::test_support::{
    AWAIT_IN_SYNCHRONOUS_CALLABLE_SOURCE, assert_expression_representation, compilation, only_call_selection,
    source_callable_body_key, source_function_lowering,
};
use bray_bound_tree::{BoundCallResult, SemanticSelection};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn unresolved_async_inputs_retain_name_resolution_diagnostics() {
    let checked = compilation(
        r#"
        module app;

        async func pass<T>(pos value: T) -> T
        {
            return value;
        }

        async func caller(pos input: MissingType<(u32, u32)>) -> u32
        {
            let value = await pass<MissingType<(u32, u32)>>(input);
            return value.value.0;
        }
    "#,
    );

    assert!(
        checked
            .check_diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.kind() == DiagnosticKind::BindingUnresolvedName),
        "{:?}",
        checked.check_diagnostics()
    );
}

#[test]
fn synchronous_callables_reject_operations_that_suspend() {
    for (source, kind) in [
        (
            AWAIT_IN_SYNCHRONOUS_CALLABLE_SOURCE,
            DiagnosticKind::CheckingAwaitOutsideAsyncCallable,
        ),
        (
            r#"
            module app;
            func main()
            {
                _ = child().start();
            }
            async func child() {}
            "#,
            DiagnosticKind::CheckingTaskStartOutsideAsyncCallable,
        ),
    ] {
        let compilation = compilation(source);

        let expressions = compilation
            .semantic_selections(source_callable_body_key(&compilation))
            .unwrap_or_else(|error| panic!("semantic selections must publish: {error:?}"));

        assert_eq!(expressions.diagnostics().by_kind(kind).count(), 1, "{source}");
        assert_goal_state_diagnostic_kind(expressions.diagnostics(), kind);
        assert_eq!(compilation.semantic_diagnostics().by_kind(kind).count(), 1, "{source}");
    }
}

#[test]
fn async_analysis_respects_anonymous_callable_execution_modes() {
    for (modifier, expected_diagnostic) in [("", true), ("async ", false)] {
        let compilation = compilation(&format!(
            r#"
                module app;
                async func main()
                {{
                    await {modifier}lambda()
                    {{
                        await child();
                    }}();
                }}
                async func child()
                {{
                }}
            "#,
            modifier = modifier,
        ));

        let main = source_callable_body_key(&compilation);

        let bound = compilation
            .bound_unit(main)
            .unwrap_or_else(|error| panic!("source callable must bind: {error:?}"));

        let [anonymous] = bound.value().nested_units() else {
            panic!("source callable must contain one anonymous callable");
        };

        let analysis = compilation
            .lowered_unit(anonymous.clone())
            .unwrap_or_else(|error| panic!("anonymous async analysis must publish: {error:?}"));

        let has_diagnostic = analysis
            .diagnostics()
            .by_kind(DiagnosticKind::CheckingAwaitOutsideAsyncCallable)
            .next()
            .is_some();

        assert_eq!(has_diagnostic, expected_diagnostic, "{modifier:?}");
    }
}

#[test]
fn awaiting_a_future_parameter_is_accepted() {
    let compilation = compilation(
        r#"
        module app;

        async func main(pending: Future<i32>) -> i32
        {
            return await pending;
        }
    "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");
}

#[test]
fn asynchronous_calls_publish_target_specific_future_types() {
    let compilation = compilation(
        r#"
        module app;

        func main()
        {
            let pending = produce();
        }

        async func produce() -> i32
        {
            return 1;
        }
    "#,
    );

    let key = source_callable_body_key(&compilation);

    let types = match compilation.expression_types(key.clone()) {
        Ok(types) => types,
        Err(error) => panic!("asynchronous expression types must publish: {error:?}"),
    };

    let selections = match compilation.semantic_selections(key) {
        Ok(selections) => selections,
        Err(error) => panic!("asynchronous call selection must publish: {error:?}"),
    };

    let selection = only_call_selection(selections.value());

    let SemanticSelection::Call(call) = selection.selection() else {
        panic!("asynchronous invocation must publish a call selection");
    };

    let BoundCallResult::LazyFuture(future) = call.resolution().result() else {
        panic!("asynchronous invocation must construct a lazy future");
    };

    let Some(result) = types.value().expression(selection.expression()) else {
        panic!("asynchronous call must have a final type");
    };

    assert_eq!(result.ty(), future.future_type());

    assert_expression_representation(&compilation, types.value(), selection.expression(), RepresentationRole::Future);
}

#[test]
fn iteration_with_an_async_cursor_finalizer_lowers_valid_mir() {
    let application = compilation(
        r#"
        module app;
        struct Items {}
        struct IterationCursor { async finalize() {} }
        impl &Items(Iterable) {
            type Element = bool;
            type Cursor = IterationCursor;
            consume func iterate() -> IterationCursor { return IterationCursor {}; }
        }
        impl IterationCursor(Iterator) {
            type Element = bool;
            mut func next() -> bool? { return none; }
        }
        async func main(pos output: &u32) -> &u32 {
            let items = Items {};
            return for value in items { break output; } else { break output; };
        }
        "#,
    );

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );

    let lowered = source_function_lowering(&application, "main");

    assert_eq!(
        lowered.value().as_ref().and_then(|unit| unit.mir()).map(|mir| mir.validate()),
        Some(Ok(())),
        "{lowered:?}"
    );
}
