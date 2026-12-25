#[cfg(test)]
mod tests {
    use crate::test_support::{compilation, executing_operations, source_function_body_key};
    use bray_ir::MirOperationKind;

    #[test]
    fn destructor_guarantees_require_the_current_receiver() {
        for (requirements, body, valid) in [
            ("value.ready", "", true),
            ("!value.ready", "", false),
            ("value.ready", "value.ready = false;", false),
            ("!value.ready", "value.ready = true;", true),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value {{
                    mut ready: bool;
                    destruct() when(self.ready) {{ executes(total) }}
                    {{ if !self.ready {{ panic("unfinished"); }} }}
                }}
                func root(pos mut value: Value)
                    requires({requirements}) executes(total)
                {{ {body} }}
            "#
            );

            let compilation = compilation(&source);

            let checked = crate::test_support::declaration_diagnostics(
                &compilation,
                &source_function_body_key(&compilation, "root"),
            );

            assert_eq!(!checked.has_errors(), valid, "{source}: {checked:#?}");
        }
    }

    #[test]
    fn current_value_selects_cleanup_after_mutation() {
        for (requirement, operation, completed) in [
            ("value.ready", "", true),
            ("!value.ready", "", false),
            ("value.ready", "value.ready = false;", false),
            ("!value.ready", "value.ready = true;", true),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    finalize()
                        when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready
                        {{
                            panic("unfinished");
                        }}
                    }}
                }}
                func root(pos mut value: Value)
                    requires({requirement})
                {{
                    {operation}
                }}
            "#
            );

            assert_cleanup_selection(&source, completed);
        }
    }

    #[test]
    fn async_execution_certification_keeps_body_cancellation_and_suspension() {
        for (body, valid) in [
            ("", true),
            ("await child();", false),
            ("panic(\"failure\");", false),
        ] {
            let source = format!(
                r#"
                module app;
                async func child()
                {{
                }}
                async func root() executes(pure, total)
                {{
                    {body}
                }}
            "#
            );

            let compilation = compilation(&source);

            let checked = crate::test_support::declaration_diagnostics(
                &compilation,
                &source_function_body_key(&compilation, "root"),
            );

            assert_eq!(!checked.has_errors(), valid, "{source}: {checked:#?}");

            if !valid {
                assert!(checked.iter().any(|diagnostic| {
                    diagnostic.kind() == bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven
                }));
            }
        }
    }

    #[test]
    fn completed_async_finalizers_do_not_construct_futures() {
        for (requirement, operation, completed) in [
            ("value.ready", "", true),
            ("!value.ready", "", false),
            ("value.ready", "value.ready = false;", false),
            ("!value.ready", "value.ready = true;", true),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    async finalize()
                        when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready
                        {{
                            panic("unfinished");
                        }}
                    }}
                    destruct()
                    {{
                        self.ready = false;
                    }}
                }}
                async func root(pos mut value: Value)
                    requires({requirement})
                {{
                    {operation}
                }}
            "#
            );

            let mir = assert_cleanup_selection(&source, completed);

            if completed {
                assert!(
                    executing_operations(&mir).iter().all(|operation| !matches!(
                        operation,
                        MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame { .. })
                    )),
                    "discharged finalizer must not construct a future on the executing path: {source}"
                );
            }
        }
    }

    #[test]
    fn replacement_uses_old_value_after_rhs_evaluation() {
        for (replacement, completed) in [
            ("Value { ready = false }", true),
            ("value.replace()", false),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    mut func replace() -> Value
                    {{
                        self.ready = false;
                        return Value
                        {{
                            ready = false
                        }};
                    }}
                    finalize()
                        when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready
                        {{
                            panic("unfinished");
                        }}
                    }}
                }}
                func root(pos mut value: Value)
                    requires(value.ready)
                {{
                    value = {replacement};
                }}
            "#
            );

            assert_cleanup_selection(&source, completed);
        }
    }

    #[test]
    fn successful_unit_result_selects_cleanup() {
        for execution in ["", "async "] {
            for (result, promise, completed) in [
                ("Ok(unit)", "ensures(result matches Ok(_))", true),
                ("Error(true)", "", false),
            ] {
                let source = format!(
                    r#"
                    module app;
                    struct Value
                    {{
                        {execution}finalize() -> Result<unit, bool>
                            executes(pure, total)
                            {promise}
                        {{
                            return {result};
                        }}
                    }}
                    async func root(pos value: Value)
                    {{
                        panic("abnormal cleanup");
                    }}
                "#
                );

                assert_cleanup_selection(&source, completed);
            }
        }
    }

    #[test]
    fn a_guarded_success_proof_refines_general_total_finalization() {
        for execution in ["", "async "] {
            for (condition, completed) in [("value.ready", true), ("!value.ready", false)] {
                let source = format!(
                    r#"
                    module app;
                    struct Value
                    {{
                        ready: bool;
                        {execution}finalize() -> Result<unit, bool>
                            executes(pure, total)
                            when(self.ready) {{ executes(pure, total) ensures(result matches Ok(_)) }}
                        {{
                            if self.ready
                            {{
                                return Ok(unit);
                            }}
                            return Error(true);
                        }}
                    }}
                    async func root(pos value: Value) requires({condition})
                    {{
                        panic("abnormal cleanup");
                    }}
                "#
                );

                assert_cleanup_selection(&source, completed);
            }
        }
    }

    #[test]
    fn joins_require_completion_on_every_incoming_path() {
        for (alternative, completed) in [("true", true), ("false", false)] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    finalize()
                        when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready
                        {{
                            panic("unfinished");
                        }}
                    }}
                }}
                func root(pos mut value: Value, pos choose: bool)
                {{
                    if choose
                    {{
                        value.ready = true;
                    }}
                    else
                    {{
                        value.ready = {alternative};
                    }}
                }}
            "#
            );

            assert_cleanup_selection(&source, completed);
        }
    }

    #[test]
    fn returned_errors_preserve_receiver_completion_and_retry_obligations() {
        for (postcondition, state, completed) in [
            ("self.ready", "true", true),
            ("!self.ready", "false", false),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    mut func finish() -> Result<unit, bool>
                        ensures({postcondition})
                    {{
                        self.ready = {state};
                        return Error(true);
                    }}
                    finalize()
                        when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready
                        {{
                            panic("unfinished");
                        }}
                    }}
                }}
                func root(pos mut value: Value) -> Result<unit, bool>
                {{
                    return value.finish();
                }}
            "#
            );

            let mir = assert_cleanup_selection(&source, completed);

            assert!(
                mir.operations()
                    .iter()
                    .any(|operation| matches!(operation.kind(), MirOperationKind::Call(_)))
            );

            assert!(mir.blocks().iter().any(|block| matches!(
                block.terminator().kind(),
                bray_ir::MirTerminatorKind::Return { value: Some(_), .. }
            )));
        }
    }

    #[test]
    fn normal_cleanup_rejects_unresolved_finalization() {
        for (execution, result, body, expected) in [
            (
                "",
                " -> Result<unit, bool>",
                "return Error(true);",
                bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization,
            ),
            (
                "async ",
                "",
                "",
                bray_diagnostics::DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            ),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    {execution}finalize(){result} executes(total)
                    {{
                        {body}
                    }}
                }}
                func root(pos value: Value) {{}}
            "#
            );

            let compilation = compilation(&source);
            let diagnostics = compilation.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_kind(diagnostics, expected);

            let key = source_function_body_key(&compilation, "root");

            assert!(
                compilation
                    .lowered_unit(key)
                    .expect("fixture callable must lower successfully")
                    .value()
                    .is_none()
            );

            let diagnostic = diagnostics
                .iter()
                .find(|item| item.kind() == expected)
                .expect("fixture lookup must find its expected value");

            let rendered = bray_messages::DiagnosticRenderer::english().render(diagnostic);

            assert!(rendered.message().contains("Value"), "{rendered:?}");
            assert_eq!(rendered.labels()[0].message(), "ownership ends here");
        }
    }

    #[test]
    fn synchronous_cleanup_requires_live_async_completion_evidence() {
        for (operation, valid) in [
            ("", true),
            ("value.ready = false;", false),
            ("while more() { value.ready = false; value.ready = true; }", true),
            ("while more() { value.ready = false; value.ready = true; work(); }", true),
            ("while more() { value.ready = false; }", false),
            // The end of the whole value would still run the finalizer of the part.
            ("let held: Value? = { ready = true };", false),
            ("let held: Holder = { value = { ready = true } };", false),
            ("let held: Value? = none;", false),
            // The end of a future or a task that isn't there needs no frame.
            ("let held: Future<unit>? = none;", true),
            ("let held: Task<unit>? = none;", true),
        ] {
            let source = format!(
                r#"
                module app;
                @link(name = "native")
                @symbol(name = "more")
                extern func more() -> bool;
                @link(name = "native")
                @symbol(name = "work")
                extern func work();
                struct Value
                {{
                    mut ready: bool;
                    async finalize() when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready {{ panic("unfinished"); }}
                    }}
                }}
                struct Holder {{ value: Value; }}
                func root(pos mut value: Value) requires(value.ready)
                {{
                    {operation}
                }}
            "#
            );

            if valid {
                let mir = assert_cleanup_selection(&source, true);

                assert!(mir.operations().iter().all(|operation| !matches!(
                    operation.kind(),
                    MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame { .. })
                )));
            } else {
                let compilation = compilation(&source);

                bray_testing::assert_goal_state_diagnostic_kind(
                    compilation.check_diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
                );
            }
        }
    }

    #[test]
    fn normal_cleanup_tracks_transferred_represented_and_discarded_owners() {
        for (body, valid) in [
            (
                r#"
                func root(pos value: Value) -> Value
                {
                    return value;
                }
            "#,
                true,
            ),
            (
                r#"
                func root(pos value: Value) -> Wrapper
                {
                    return Wrapper { item = value };
                }
            "#,
                true,
            ),
            (
                r#"
                func root(pos owner: Wrapper) -> Value
                {
                    return owner.item;
                }
            "#,
                true,
            ),
            (
                r#"
                func root(pos value: Value)
                {
                    let owner = Wrapper { item = value };
                }
            "#,
                false,
            ),
            (
                r#"
                func root()
                {
                    let value = Value {};
                }
            "#,
                false,
            ),
            (
                r#"
                func make() -> Value
                {
                    return Value {};
                }
                func root()
                {
                    make();
                }
            "#,
                false,
            ),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    finalize() -> Result<unit, bool> executes(total)
                    {{
                        return Error(true);
                    }}
                }}
                struct Wrapper
                {{
                    item: Value;
                }}
                {body}
            "#
            );

            let compilation = compilation(&source);
            let diagnostics = compilation.check_diagnostics();

            if valid {
                assert!(!diagnostics.has_errors(), "{source}: {diagnostics:?}");
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization,
                );
            }
        }
    }

    #[test]
    fn completed_parent_keeps_its_represented_finalization_obligation() {
        let source = r#"
            module app;
            struct Value
            {
                finalize() -> Result<unit, bool> executes(total)
                {
                    return Error(true);
                }
            }
            struct Wrapper
            {
                item: Value;
                finalize() executes(pure, total) {}
            }
            func root(pos owner: Wrapper) {}
        "#;

        let compilation = compilation(source);

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization,
        );
    }

    #[test]
    fn normal_cleanup_uses_verified_postconditions_without_total() {
        for (guarded, mutation, valid) in [
            (false, "", true),
            (true, "", true),
            (true, "value.ready = false;", false),
        ] {
            let contract = if guarded {
                "when(self.ready) { ensures(result matches Ok(_)) }"
            } else {
                "ensures(result matches Ok(_))"
            };

            let failure = if guarded {
                "return Error(true);"
            } else {
                r#"panic("failed finalizer");"#
            };

            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    finalize() -> Result<unit, bool> {contract}
                    {{
                        if self.ready
                        {{
                            return Ok(unit);
                        }}
                        {failure}
                    }}
                }}
                func root(pos mut value: Value) requires(value.ready)
                {{
                    {mutation}
                }}
            "#
            );

            if valid {
                assert_cleanup_selection(&source, false);
            } else {
                let compilation = compilation(&source);

                bray_testing::assert_goal_state_diagnostic_kind(
                    compilation.check_diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization,
                );
            }
        }
    }

    #[test]
    fn normal_cleanup_accepts_effectful_proven_success_without_omitting_it() {
        let source = r#"
            module app;
            struct Value
            {
                mut ready: bool;
                finalize() -> Result<unit, bool> ensures(result matches Ok(_)) executes(total)
                {
                    self.ready = true;
                    return Ok(unit);
                }
            }
            func root(pos value: Value) {}
        "#;

        // The declaration says that the finalizer returns no error, so the value can end, but the finalizer still runs.
        assert_cleanup_selection(source, false);
    }

    #[test]
    fn statically_selected_trait_defaults_keep_later_completion_proofs() {
        for (execution, call) in [
            ("", "value.reset()"),
            ("async ", "await value.reset_async()"),
            ("", "value.forward()"),
            ("async ", "await value.forward_async()"),
        ] {
            let source = format!(
                r#"
                module app;

                trait Reset
                {{
                    mut func step() -> Result<unit, bool>;

                    mut async func step_async() -> Result<unit, bool>;

                    mut func reset() -> Result<unit, bool>
                    {{
                        return Ok(unit);
                    }}

                    mut async func reset_async() -> Result<unit, bool>
                    {{
                        return Ok(unit);
                    }}

                    mut func forward() -> Result<unit, bool>
                    {{
                        return self.step();
                    }}

                    mut async func forward_async() -> Result<unit, bool>
                    {{
                        return await self.step_async();
                    }}
                }}

                struct Value
                {{
                    mut open: bool;

                    finalize() -> Result<unit, bool>
                        when(!self.open)
                        {{
                            executes(pure, total)
                            ensures(result matches Ok(_))
                        }}
                    {{
                        if self.open
                        {{
                            return Error(true);
                        }}

                        return Ok(unit);
                    }}

                    mut func close()
                        ensures(!self.open)
                    {{
                        self.open = false;
                    }}
                }}

                impl ValueReset = Value(Reset)
                {{
                    mut func step() -> Result<unit, bool>
                    {{
                        return Ok(unit);
                    }}

                    mut async func step_async() -> Result<unit, bool>
                    {{
                        return Ok(unit);
                    }}
                }}

                @link(name = "native")
                @symbol(name = "opaque")
                extern func opaque();

                {execution}func root(pos mut value: Value)
                {{
                    _ = {call};
                    value.close();
                    opaque();
                }}
            "#
            );

            let compilation = compilation(&source);

            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{source}: {:?}",
                compilation.check_diagnostics()
            );
        }
    }

    #[test]
    fn selected_trait_default_calls_keep_the_selected_member_writes() {
        // A caller relies only on the declaration of `forward`, which may change `open`, whatever the selected `step`
        // does. Closing after it finishes the value.
        for (calls, valid) in [
            ("value.close(); value.forward();", false),
            ("value.forward(); value.close();", true),
        ] {
            let source = format!(
                r#"
                module app;

                trait Step
                {{
                    mut func step();

                    mut func forward()
                    {{
                        self.step();
                    }}
                }}

                struct Value
                {{
                    mut open: bool;

                    finalize() -> Result<unit, bool>
                        when(!self.open)
                        {{
                            executes(pure, total)
                            ensures(result matches Ok(_))
                        }}
                    {{
                        if self.open
                        {{
                            return Error(true);
                        }}

                        return Ok(unit);
                    }}

                    mut func close()
                        ensures(!self.open)
                    {{
                        self.open = false;
                    }}
                }}

                impl ValueStep = Value(Step)
                {{
                    mut func step()
                    {{
                    }}
                }}

                func root(pos mut value: Value)
                {{
                    {calls}
                }}
            "#
            );

            let compilation = compilation(&source);

            if valid {
                assert!(
                    !compilation.check_diagnostics().has_errors(),
                    "{source}: {:?}",
                    compilation.check_diagnostics()
                );
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    compilation.check_diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization,
                );
            }
        }
    }

    fn assert_cleanup_selection(source: &str, completed: bool) -> bray_ir::MirUnit {
        let compilation = compilation(source);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{source}: {:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "root");

        let symbols = compilation
            .symbol_graph()
            .expect("fixture compilation must build its symbol graph");

        let definition = symbols
            .structures()
            .iter()
            .find(|value| value.origin() == bray_symbols::SymbolOrigin::Source)
            .expect("fixture lookup must find its expected value");

        let ty = crate::compilation::substitution::named_type(
            compilation
                .semantic_value_store()
                .expect("fixture compilation must provide its semantic value store"),
            bray_symbols::NamedTypeSymbolId::Struct(definition.id()),
        )
        .expect("fixture `crate::compilation::substitution::named_type` call must succeed");

        let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        let mir = crate::test_support::lowered_mir(&lowered);

        let destroys_owner = executing_operations(mir)
            .iter()
            .any(|operation| matches!(operation, MirOperationKind::Destroy { place, .. } if place.ty() == ty));

        assert_eq!(
            destroys_owner, completed,
            "only a complete finalizer step is skipped, which leaves the destruction of its owner: {source}"
        );

        mir.clone()
    }
}
