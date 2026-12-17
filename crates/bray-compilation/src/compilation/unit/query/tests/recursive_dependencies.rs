use crate::test_support::{compilation, source_function_body_key};

#[test]
fn deferred_borrowed_results_and_nonreturning_defaults_are_accepted() {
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
}

#[test]
fn deferred_and_scoped_calls_without_normal_returns_check_and_lower() {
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
        let lowered = crate::test_support::source_function_lowering(&application, name);

        assert!(lowered.value().is_some(), "{name}: {lowered:#?}");
    }
}

#[test]
fn returned_references_do_not_expand_unneeded_recursive_type_arguments() {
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
            if completion.recv_timeout(std::time::Duration::from_secs(3)).is_err() {
                cancellation_ref.cancel();
            }
        });

        let result = compilation.lowered_unit(source_function_body_key(&compilation, "caller"));

        assert!(
            result.is_ok(),
            "ordinary returned references must not expand recursive type arguments: {result:?}"
        );

        let result = result.expect("fixture `result` call must succeed");

        assert!(!result.diagnostics().has_errors(), "{:?}", result.diagnostics());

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
            "#
            );

            let compilation = compilation(&source);
            let cancellation = compilation.state.cancellation.clone();

            std::thread::scope(|scope| {
                let (finished, completion) = std::sync::mpsc::channel();

                let cancellation_ref = &cancellation;

                scope.spawn(move || {
                    if completion.recv_timeout(std::time::Duration::from_secs(3)).is_err() {
                        cancellation_ref.cancel();
                    }
                });

                let result = crate::test_support::source_function_diagnostics(&compilation, "caller");

                assert!(!result.has_errors(), "{source}: {result:?}");

                let _ = finished.send(());
            });
        }
    }
}
