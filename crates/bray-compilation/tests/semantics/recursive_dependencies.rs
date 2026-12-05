use crate::test_support::{compilation, source_function_body_key};
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn lazy_result_cleanup_participates_in_recursive_summary_discovery() {
    let compilation = compilation(r#"
        module app;

        struct Resource
        {
            destruct()
            {
                let pending = create();
            }
        }

        async func create() -> Resource
        {
            return Resource {};
        }

        func caller()
        {
            let pending = create();
        }
    "#);

    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    let lowered = compilation.lowered_unit(source_function_body_key(&compilation, "caller"))
        .expect("lazy result cleanup has a closed source-summary component");

    assert!(!lowered.diagnostics().has_errors(), "{:#?}", lowered.diagnostics());
}

#[test]
fn abstract_trait_results_converge_through_recursive_defaults() {
    let compilation = compilation(
        r#"
            module app;

            trait Project
            {
                func leaf() -> &bool;

                func project(pos repeat: bool) -> &bool
                {
                    if repeat
                    {
                        return self.project(false);
                    }

                    return self.leaf();
                }
            }

            struct Holder
            {
                value: bool;
            }

            impl HolderProject = Holder(Project)
            {
                func leaf() -> &bool
                {
                    return &self.value;
                }
            }

            func forward<T>(pos value: &T) -> &bool with(T: Project)
            {
                return value(Project).project(true);
            }

            func bad() -> &bool
            {
                let local = Holder
                {
                    value = true,
                };

                return forward(&local);
            }

            func good(pos value: &Holder) -> &bool
            {
                return forward(value);
            }
        "#,
    );

    let flow = compilation
        .storage_flow(source_function_body_key(&compilation, "bad"))
        .expect("fixture callable must complete storage-flow analysis");

    assert_goal_state_diagnostic_kind(
        flow.diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );

    let flow = compilation
        .storage_flow(source_function_body_key(&compilation, "good"))
        .expect("fixture callable must complete storage-flow analysis");

    assert!(!flow.diagnostics().has_errors(), "{:?}", flow.diagnostics());
}

#[test]
fn abstract_trait_results_converge_through_generic_recursive_defaults() {
    let compilation = compilation(
        r#"
            module app;

            trait Project
            {
                func leaf() -> &bool;

                func project<V>(pos repeat: bool) -> &bool
                {
                    if repeat
                    {
                        return self.project<(V, V)>(false);
                    }

                    return self.leaf();
                }
            }

            struct Holder
            {
                value: bool;
            }

            impl HolderProject = Holder(Project)
            {
                func leaf() -> &bool
                {
                    return &self.value;
                }
            }

            func forward<T>(pos value: &T) -> &bool with(T: Project)
            {
                return value(Project).project<u32>(true);
            }

            func bad() -> &bool
            {
                let local = Holder
                {
                    value = true,
                };

                return forward(&local);
            }

            func good(pos value: &Holder) -> &bool
            {
                return forward(value);
            }
        "#,
    );

    let flow = compilation
        .storage_flow(source_function_body_key(&compilation, "bad"))
        .expect("fixture callable must complete storage-flow analysis");

    assert_goal_state_diagnostic_kind(
        flow.diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );

    let flow = compilation
        .storage_flow(source_function_body_key(&compilation, "good"))
        .expect("fixture callable must complete storage-flow analysis");

    assert!(!flow.diagnostics().has_errors(), "{:?}", flow.diagnostics());
}

#[test]
fn abstract_trait_results_instantiate_parameter_defaults() {
    let compilation = compilation(
        r#"
            module app;

            trait Project
            {
                func project() -> &bool;
            }

            struct Holder
            {
                value: bool;
            }

            impl HolderProject = Holder(Project)
            {
                func project() -> &bool
                {
                    return &self.value;
                }
            }

            func choose<T>(pos value: &T, picked: &bool = value.project()) -> &bool with(T: Project)
            {
                return picked;
            }

            func bad() -> &bool
            {
                let local = Holder
                {
                    value = true,
                };

                return choose(&local);
            }

            func good(pos value: &Holder) -> &bool
            {
                return choose(value);
            }
        "#,
    );

    let flow = compilation
        .storage_flow(source_function_body_key(&compilation, "bad"))
        .expect("fixture callable must complete storage-flow analysis");

    assert_goal_state_diagnostic_kind(
        flow.diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );

    let flow = compilation
        .storage_flow(source_function_body_key(&compilation, "good"))
        .expect("fixture callable must complete storage-flow analysis");

    assert!(!flow.diagnostics().has_errors(), "{:?}", flow.diagnostics());
}

#[test]
fn recursive_dependencies_retain_transitive_witness_arguments() {
    let compilation = compilation(
        r#"
            module app;

            trait Project
            {
                func project(pos input: &bool) -> &bool;
            }

            struct Holder
            {
                value: bool;
            }

            struct Forwarder
            {
                value: bool;
            }

            impl HolderProject = Holder(Project)
            {
                func project(pos input: &bool) -> &bool
                {
                    return &self.value;
                }
            }

            impl ForwarderProject = Forwarder(Project)
            {
                func project(pos input: &bool) -> &bool
                {
                    return input;
                }
            }

            func first<T, U>(pos left: &T, pos right: &U, pos input: &bool, pos stop: bool) -> &bool
                with(T: Project, U: Project)
            {
                return second<U, T>(right, left, input, stop);
            }

            func second<V, W>(pos left: &V, pos right: &W, pos input: &bool, pos stop: bool) -> &bool
                with(V: Project, W: Project)
            {
                if stop
                {
                    return left.project(input);
                }

                return first<V, W>(left, right, input, true);
            }

            func bad(pos forwarder: &Forwarder, pos holder: &Holder) -> &bool
            {
                let local: bool = true;

                return first<Forwarder, Holder>(forwarder, holder, &local, false);
            }

            func good(pos forwarder: &Forwarder, pos holder: &Holder, pos input: &bool) -> &bool
            {
                return first<Forwarder, Holder>(forwarder, holder, input, false);
            }
        "#,
    );

    let flow = compilation
        .storage_flow(source_function_body_key(&compilation, "bad"))
        .expect("fixture callable must complete storage-flow analysis");

    assert_goal_state_diagnostic_kind(
        flow.diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );

    let flow = compilation
        .storage_flow(source_function_body_key(&compilation, "good"))
        .expect("fixture callable must complete storage-flow analysis");

    assert!(!flow.diagnostics().has_errors(), "{:?}", flow.diagnostics());
}

#[test]
fn recursive_witness_parameters_follow_the_selected_implementation() {
    let compilation = compilation(
        r#"
            module app;

            trait Leaf
            {
                func leaf() -> &bool;
            }

            trait Project
            {
                func project<T>(pos input: &T) -> &bool with(T: Leaf);
            }

            struct Holder
            {
                value: bool;
            }

            struct Forwarder
            {
                value: bool;
            }

            impl HolderLeaf = Holder(Leaf)
            {
                func leaf() -> &bool
                {
                    return &self.value;
                }
            }

            impl HolderProject = Holder(Project)
            {
                func project<V>(pos input: &V) -> &bool with(V: Leaf)
                {
                    return &self.value;
                }
            }

            impl ForwarderProject = Forwarder(Project)
            {
                func project<W>(pos input: &W) -> &bool with(W: Leaf)
                {
                    return input.leaf();
                }
            }

            func recurse<X, T, U>(pos value: &U, pos input: &T, pos stop: bool) -> &bool
                with(T: Leaf, U: Project)
            {
                if stop
                {
                    return value.project<T>(input);
                }

                return recurse<(X, X), T, U>(value, input, true);
            }

            func good(pos value: &Holder) -> &bool
            {
                let local = Holder
                {
                    value = true,
                };

                return recurse<u32, Holder, Holder>(value, &local, false);
            }

            func bad(pos value: &Forwarder) -> &bool
            {
                let local = Holder
                {
                    value = true,
                };

                return recurse<u32, Holder, Forwarder>(value, &local, false);
            }
        "#,
    );

    let flow = compilation
        .storage_flow(source_function_body_key(&compilation, "good"))
        .expect("fixture callable must complete storage-flow analysis");

    assert!(!flow.diagnostics().has_errors(), "{:?}", flow.diagnostics());

    let flow = compilation
        .storage_flow(source_function_body_key(&compilation, "bad"))
        .expect("fixture callable must complete storage-flow analysis");

    assert_goal_state_diagnostic_kind(
        flow.diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn awaiting_a_future_consumes_it_and_unawaited_frames_remain_owned() {
    for body in [
        "let pending = child(); await pending; await pending;",
        "let task = child().start(); let pending = task.join(); _ = await pending; _ = await pending;",
    ] {
        let invalid = compilation(&format!(
            r#"
            module app;
            async func child() {{}}
            async func caller() {{ {body} }}
        "#,
        ));

        let diagnostics = invalid.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            bray_diagnostics::DiagnosticKind::CheckingUseOfMovedStorage,
        );
    }

    let valid = compilation(
        r#"
        module app;
        async func child() {}
        func caller() { let pending = child(); }
    "#,
    );

    assert!(
        !valid.check_diagnostics().has_errors(),
        "{:?}",
        valid.check_diagnostics()
    );

    let key = crate::test_support::source_function_body_key(&valid, "caller");

    let flow = valid
        .storage_flow(key)
        .expect("fixture callable must publish reached cleanup");

    assert!(
        flow
            .value()
            .exits()
            .iter()
            .any(|exit| !exit.lifecycle_resolution().is_empty())
    );
}

#[test]
fn recovered_inline_type_cycles_do_not_expand_reference_demands() {
    let compilation = compilation(
        r#"
        module app;
        struct Recursive { next: Recursive; pointer: &u8; }
        func select(pos value: Recursive) -> &u8 {
            let child = value.next;
            return child.pointer;
        }
    "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic.kind()
            == bray_diagnostics::DiagnosticKind::CheckingRecursiveTypeRepresentation),
        "{diagnostics:?}"
    );
}

#[test]
fn starting_a_task_transfers_the_future_borrow_until_join_completes() {
    for (body, valid) in [
        (
            "let task = work(&value).start(); value.number = 1; try await task.join();",
            false,
        ),
        (
            "let task = work(&value).start(); try await task.join(); value.number = 1;",
            true,
        ),
    ] {
        let application = compilation(&format!(
            r#"
            module app;
            struct Cell {{ mut number: u32; }}
            async func work(pos value: &Cell) -> u32 {{ return value.number; }}
            async func caller() {{ let mut value: Cell = {{ number = 0 }}; {body} }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{body}: {diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow,
            );
        }
    }
}
