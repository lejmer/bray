use crate::support::fixtures::assert_storage_flow_error_free;
use crate::test_support::{compilation, source_function_storage_flow};
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn abstract_trait_results_reject_local_storage_escape() {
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

            func forward<T>(pos value: &T) -> &bool with(T: Project)
            {
                return value.project();
            }

            func bad() -> &bool
            {
                let local = Holder
                {
                    value = true,
                };

                return forward(&local);
            }
        "#,
    );

    assert_goal_state_diagnostic_kind(
        source_function_storage_flow(&compilation, "bad").diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn abstract_trait_results_resolve_local_inputs_with_the_selected_witness() {
    for (result, implementation, valid) in [
        ("bool", "return self.value;", true),
        ("&bool", "return input;", false),
    ] {
        for call in ["value.project(&local)", "value.via_default()"] {
            let source = format!(
                r#"
                module app;

                trait Project<R>
                {{
                    func project(pos input: &bool) -> R;

                    func via_default() -> R
                    {{
                        let local: bool = true;

                        return self.project(&local);
                    }}
                }}

                struct Holder
                {{
                    value: bool;
                }}

                impl HolderProject = Holder(Project< {result}>)
                {{
                    func project(pos input: &bool) -> {result}
                    {{
                        {implementation}
                    }}
                }}

                func forward<T, R>(pos value: &T) -> R with(T: Project<R>)
                {{
                    let local: bool = true;

                    return {call};
                }}

                func caller(pos value: &Holder) -> {result}
                {{
                    return forward<Holder, {result}>(value);
                }}
            "#
            );

            let compilation = compilation(&source);

            assert!(
                !compilation.syntax_tree_result().diagnostics().has_errors(),
                "{source}: {:?}",
                compilation.syntax_tree_result().diagnostics()
            );

            let generic = source_function_storage_flow(&compilation, "forward");

            assert!(
                !generic.diagnostics().has_errors(),
                "{source}: {:?}",
                generic.diagnostics()
            );

            let diagnostics = compilation.check_diagnostics();

            if valid {
                assert!(!diagnostics.has_errors(), "{source}: {:?}", diagnostics);
            } else {
                assert_goal_state_diagnostic_kind(
                    diagnostics,
                    DiagnosticKind::CheckingEscapingStorageDependency,
                );
            }
        }
    }
}

#[test]
fn abstract_trait_results_preserve_mutable_and_aggregate_dependencies() {
    for (result, receiver, field, body, borrow) in [
        (
            "&mut bool",
            "mut ",
            "mut ",
            "return &mut self.value;",
            "&mut ",
        ),
        ("&view Marker", "", "", "return &self;", "&"),
        (
            "HolderRef",
            "",
            "",
            r#"return HolderRef
                    {
                        value = &self.value,
                    };"#,
            "&",
        ),
    ] {
        let source = format!(
            r#"
                module app;

                struct HolderRef
                {{
                    value: &bool;
                }}

                trait Marker
                {{
                }}

                impl HolderMarker = Holder(Marker)
                {{
                }}

                trait Project
                {{
                    {receiver}func project() -> {result};
                }}

                struct Holder
                {{
                    {field}value: bool;
                }}

                impl HolderProject = Holder(Project)
                {{
                    {receiver}func project() -> {result}
                    {{
                        {body}
                    }}
                }}

                func forward<T>(pos value: {borrow}T) -> {result} with(T: Project)
                {{
                    return value.project();
                }}

                func bad() -> {result}
                {{
                    let mut local = Holder
                    {{
                        value = true,
                    }};

                    return forward({borrow}local);
                }}

                func good(pos value: {borrow}Holder) -> {result}
                {{
                    return forward(value);
                }}
            "#
        );

        let compilation = compilation(&source);

        assert_goal_state_diagnostic_kind(
            source_function_storage_flow(&compilation, "bad").diagnostics(),
            DiagnosticKind::CheckingEscapingStorageDependency,
        );

        let flow = source_function_storage_flow(&compilation, "good");

        assert!(
            !flow.diagnostics().has_errors(),
            "{source}: {:?}",
            flow.diagnostics()
        );
    }
}

#[test]
fn abstract_trait_results_preserve_reborrowed_fields() {
    let compilation = compilation(
        r#"
            module app;

            struct Inner
            {
                value: bool;
            }

            trait Project
            {
                func project() -> &Inner;
            }

            struct Holder
            {
                inner: Inner;
            }

            impl HolderProject = Holder(Project)
            {
                func project() -> &Inner
                {
                    return &self.inner;
                }
            }

            func forward<T>(pos value: &T) -> &bool with(T: Project)
            {
                return &value.project().value;
            }

            func bad() -> &bool
            {
                let local = Holder
                {
                    inner = Inner
                    {
                        value = true,
                    },
                };

                return forward(&local);
            }

            func good(pos value: &Holder) -> &bool
            {
                return forward(value);
            }
        "#,
    );

    assert_goal_state_diagnostic_kind(
        source_function_storage_flow(&compilation, "bad").diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );

    assert_storage_flow_error_free(&compilation, "good");
}

#[test]
fn abstract_trait_results_substitute_generic_members() {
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

            trait Forward
            {
                func forward<U>(pos value: &U) -> &bool with(U: Project);
            }

            struct Adapter
            {
            }

            impl AdapterForward = Adapter(Forward)
            {
                func forward<U>(pos value: &U) -> &bool with(U: Project)
                {
                    return value.project();
                }
            }

            func forward<T, U>(pos adapter: &T, pos value: &U) -> &bool
                with(T: Forward, U: Project)
            {
                return adapter.forward(value);
            }

            func bad() -> &bool
            {
                let adapter = Adapter
                {
                };
                let local = Holder
                {
                    value = true,
                };

                return forward(&adapter, &local);
            }

            func good(pos value: &Holder) -> &bool
            {
                let adapter = Adapter
                {
                };

                return forward(&adapter, value);
            }
        "#,
    );

    assert!(!compilation.syntax_tree_result().diagnostics().has_errors());

    assert_goal_state_diagnostic_kind(
        source_function_storage_flow(&compilation, "bad").diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );

    assert_storage_flow_error_free(&compilation, "good");
}
