use crate::test_support::{compilation, source_function_body_key};
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn abstract_trait_results_converge_through_recursive_generic_composition() {
    let source = r#"
            module app;

            trait Step
            {
                func step() -> &Self;
            }

            struct Node
            {
                value: bool;
            }

            impl NodeStep = Node(Step)
            {
                func step() -> &Self
                {
                    return &self;
                }
            }

            func good(pos value: &Node) -> &Node
            {
                return walk<Node>(value, 2);
            }

            func bad() -> &Node
            {
                let local = Node
                {
                    value = true,
                };

                return walk<Node>(&local, 2);
            }

            func walk<T>(pos value: &T, pos count: u32) -> &T with(T: Step)
            {
                if count == 0
                {
                    return value;
                }

                return walk<T>(value.step(), count - 1);
            }
        "#;

    let loop_source = source.replace(
        "return walk<T>(value.step(), count - 1);",
        r#"let mut current: &T = value;
                let mut remaining = count;

                while remaining > 0
                {
                    current = current.step();
                    remaining = remaining - 1;
                }

                return current;"#,
    );

    for source in [source.to_owned(), loop_source] {
        let compilation = compilation(&source);
        let callable = crate::test_support::source_function(&compilation, "walk");
        let cancellation = compilation.state.cancellation.clone();

        std::thread::scope(|scope| {
            let (finished, completion) = std::sync::mpsc::channel();

            let cancellation_ref = &cancellation;

            scope.spawn(move || {
                if completion
                    .recv_timeout(std::time::Duration::from_secs(3))
                    .is_err()
                {
                    cancellation_ref.cancel();
                }
            });

            let context = compilation
                .binding_context(&cancellation)
                .expect("fixture compilation must provide a binding context");

            let result =
                    bray_binder::SymbolQueryProvider::resolve_symbol_query(
                        &context,
                        bray_symbols::SymbolQueryRequest::<
                            bray_symbols::CallableResultDependenciesQuery,
                        >::new(callable.into()),
                    );

            assert!(
                result.is_ok(),
                "recursive generic result must converge: {result:?}"
            );

            let result = result.expect("fixture `result` call must succeed");

            assert!(
                !result.diagnostics().has_errors(),
                "{:?}",
                result.diagnostics()
            );

            let contract = compilation
                .semantic_value_store()
                .expect("fixture compilation must provide its semantic value store")
                .dependency_contract_template_data(*result.value());

            assert!(!contract.requirements().is_empty());

            let bad = compilation
                .storage_flow(source_function_body_key(&compilation, "bad"))
                .expect("fixture callable must complete storage-flow analysis");

            assert_goal_state_diagnostic_kind(
                bad.diagnostics(),
                DiagnosticKind::CheckingEscapingStorageDependency,
            );

            let good = compilation
                .storage_flow(source_function_body_key(&compilation, "good"))
                .expect("fixture callable must complete storage-flow analysis");

            assert!(!good.diagnostics().has_errors(), "{:?}", good.diagnostics());

            let _ = finished.send(());
        });
    }
}
