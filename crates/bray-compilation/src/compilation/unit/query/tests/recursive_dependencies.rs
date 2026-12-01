use crate::test_support::{compilation, source_function_body_key};
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn recursive_reference_summaries_require_a_normal_base_and_agreeing_targets() {
    let application = crate::test_support::compilation_with_sources_and_worker_budget(
        &[
        r#"
        module app;
        func left(pos value: &bool) -> &bool { return value; }
        func right(pos value: &bool) -> &bool { return value; }
        func direct(pos value: &bool, pos repeat: bool) -> &bool {
            if repeat { return direct(left(value), false); }
            return right(value);
        }
        func first(pos value: &bool, pos repeat: bool) -> &bool {
            if repeat { return second(value, false); }
            return value;
        }
        func second(pos value: &bool, pos repeat: bool) -> &bool {
            return first(value, repeat);
        }
        func different(pos value: &bool, pos other: &bool, pos repeat: bool) -> &bool {
            if repeat { return different(other, value, false); }
            return value;
        }
        func forever(pos value: &bool) -> &bool { return forever(value); }
        "#,
        ],
        crate::WorkerBudget::new(4).expect("fixture has a positive worker budget"),
    );

    for name in ["direct", "first", "second", "different", "forever"] {
        let dependencies = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            name,
        );

        assert_eq!(
            dependencies.normal_completion(),
            name != "forever",
            "{name}: {dependencies:#?}"
        );

        let borrows = dependencies
            .borrows();

        let origins = borrows
            .iter()
            .filter(|relation| relation.is_exact())
            .filter(|relation| {
                relation.exit().subject_root() == bray_symbols::DependencySubjectRoot::Result
            })
            .collect::<Vec<_>>();

        if matches!(name, "direct" | "first" | "second") {
            assert_eq!(origins.len(), 1, "{name}: {dependencies:#?}");

            assert_eq!(
                origins[0].entry().expect("input origin").subject_root(),
                bray_symbols::DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(0))
            );
        } else {
            assert!(origins.is_empty(), "{name}: {dependencies:#?}");
        }
    }
}

#[test]
fn deferred_results_keep_exact_borrow_origins_and_defaults_execute_at_creation() {
    let application = compilation(
        r#"
        module app;
        async func forward(pos value: &bool) -> &bool { return value; }
        async func wrapper(pos value: &bool) -> &bool {
            let future = forward(value);
            return await future;
        }
        async func anonymous_wrapper(pos value: &bool) -> &bool {
            let relay = async lambda(pos value: &bool) -> &bool { return value; };
            let future = relay(value);
            return await future;
        }
        func forever() -> i32 { return forever(); }
        async func work(value: i32 = forever()) {}
        func create() { let future = work(); }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for name in ["wrapper", "anonymous_wrapper"] {
        let result = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            name,
        );

        let borrows = result
            .borrows();

        let origins = borrows
            .iter()
            .filter(|relation| {
                relation.exit().subject_root() == bray_symbols::DependencySubjectRoot::Result
            })
            .collect::<Vec<_>>();

        assert_eq!(origins.len(), 1, "{result:#?}");

        assert_eq!(
            origins[0].entry().expect("input origin").subject_root(),
            bray_symbols::DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(0))
        );
    }

    let creation = crate::compilation::result_dependencies::source_function_dependencies(
        &application,
        "create",
    );

    assert!(!creation.normal_completion(), "{creation:#?}");
}

#[test]
fn deferred_and_scoped_calls_without_normal_returns_do_not_create_result_origins() {
    let application = compilation(
        r#"
        module app;
        func forever(pos value: &bool) -> &bool { return forever(value); }
        async func delayed(pos value: &bool) -> &bool { return forever(value); }
        async func awaiting(pos value: &bool) -> &bool { return await delayed(value); }
        struct Resource { value: bool; }
        impl Resource {
            enter() -> &bool { return forever(&self.value); }
            exit(pos lease: &bool) {}
        }
        func entering(pos resource: &Resource) -> &bool {
            return with lease = resource { yield lease; };
        }
        struct Leaving { value: bool; }
        impl Leaving {
            enter() -> &bool { return &self.value; }
            exit(pos lease: &bool) { _ = forever(lease); }
        }
        func exiting(pos resource: &Leaving) -> &bool {
            return with lease = resource { yield lease; };
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for name in ["delayed", "awaiting", "entering", "exiting"] {
        let result = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            name,
        );

        assert!(!result.normal_completion(), "{name}: {result:#?}");
        assert!(result.borrows().is_empty(), "{name}: {result:#?}");

        let lowered = application
            .lowered_unit(source_function_body_key(&application, name))
            .expect("fixture callable must lower successfully");

        assert!(lowered.value().is_some(), "{name}: {lowered:#?}");
    }
}

#[test]
fn returned_dependencies_do_not_expand_unneeded_recursive_type_arguments() {
    let compilation = compilation(
        r#"
            module app;

            func recurse<T>(pos value: &bool, pos stop: bool) -> &bool
            {
                if stop
                {
                    return value;
                }

                return recurse<(T, T)>(value, true);
            }

            func caller(pos value: &bool) -> &bool
            {
                return recurse<u32>(value, false);
            }
        "#,
    );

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

        let result = compilation.storage_flow(source_function_body_key(&compilation, "caller"));

        assert!(
            result.is_ok(),
            "ordinary returned dependencies must not expand recursive type arguments: {result:?}"
        );

        let result = result.expect("fixture `result` call must succeed");

        assert!(
            !result.diagnostics().has_errors(),
            "{:?}",
            result.diagnostics()
        );

        let _ = finished.send(());
    });
}

#[test]
fn abstract_dependencies_do_not_expand_unneeded_recursive_arguments() {
    for (parameters, initial, nested, mutual) in [
        ("T, U", "u32, Holder", "(T, T), U", false),
        ("const count: usize, U", "0, Holder", "count + 1, U", false),
        ("T, U", "u32, Holder", "(T, T), U", true),
    ] {
        for generic_method in [false, true] {
            let constant = parameters.starts_with("const");

            let method_parameters = match (generic_method, constant) {
                (true, true) => "<const amount: usize>",
                (true, false) => "<V>",
                (false, _) => "",
            };

            let method_arguments = match (generic_method, constant) {
                (true, true) => "<count>",
                (true, false) => "<T>",
                (false, _) => "",
            };

            let step = if mutual {
                r#"
                func step<V, W>(pos value: &W) -> &bool with(W: Project)
                {
                    return recurse<(V, V), W>(value, true);
                }
                "#
            } else {
                ""
            };

            let recursive_call = if mutual {
                "step<(T, T), U>(value)".to_owned()
            } else {
                format!("recurse<{nested}>(value, true)")
            };

            let source = format!(
                r#"
                module app;

                trait Project
                {{
                    func project{method_parameters}() -> &bool;
                }}

                struct Holder
                {{
                    value: bool;
                }}

                impl HolderProject = Holder(Project)
                {{
                    func project{method_parameters}() -> &bool
                    {{
                        return &self.value;
                    }}
                }}

                func recurse<{parameters}>(pos value: &U, pos stop: bool) -> &bool
                    with(U: Project)
                {{
                    if stop
                    {{
                        return value.project{method_arguments}();
                    }}

                    return {recursive_call};
                }}

                {step}

                func caller(pos value: &Holder) -> &bool
                {{
                    return recurse<{initial}>(value, false);
                }}

                func bad() -> &bool
                {{
                    let local = Holder
                    {{
                        value = true,
                    }};

                    return recurse<{initial}>(&local, false);
                }}
            "#
            );

            let compilation = compilation(&source);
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

                let result = compilation
                    .storage_flow(source_function_body_key(&compilation, "caller"))
                    .expect("abstract dependencies must not expand unused recursive arguments");

                assert!(
                    !result.diagnostics().has_errors(),
                    "{source}: {:?}",
                    result.diagnostics()
                );

                let result = compilation
                    .storage_flow(source_function_body_key(&compilation, "bad"))
                    .expect("fixture callable must complete storage-flow analysis");

                assert_goal_state_diagnostic_kind(
                    result.diagnostics(),
                    DiagnosticKind::CheckingEscapingStorageDependency,
                );

                let _ = finished.send(());
            });
        }
    }
}
