use bray_diagnostics::DiagnosticKind;

use crate::test_support::compilation;

#[test]
fn unreachable_storage_projections_do_not_create_proof_cycles() {
    for (condition, valid) in [("false", true), ("true", false)] {
        let source = r#"
            trusted module app;

            struct Policy
            {
                mut value: box i32;
                nested: &box[Policy] i32;
            }

            impl Policy(Storage<i32>)
            {
                trusted static func create(pos value: i32) -> Self { loop {} }

                static func borrow(pos storage: &Self) -> &i32 executes(pure, total)
                {
                    if CONDITION
                    {
                        let unused = match storage.nested
                        {
                            case box(inner) { yield inner; }
                        };
                    }

                    return match &storage.value
                    {
                        case box(inner) { yield &inner; }
                    };
                }

                static func borrow_mut(pos storage: &mut Self) -> &mut i32 executes(pure, total)
                {
                    if CONDITION
                    {
                        let unused = match storage.nested
                        {
                            case box(inner) { yield inner; }
                        };
                    }

                    return match &mut storage.value
                    {
                        case box(mut inner) { yield &mut inner; }
                    };
                }

                trusted static func release(pos storage: Self) {}
            }
        "#
        .replace("CONDITION", condition);

        bray_testing::assert_error_free(compilation(&source).check_diagnostics(), valid, "");
    }
}

#[test]
fn storage_projections_require_checked_pure_total_bodies() {
    for (contract, shared, mutable, valid) in [
        (
            "executes(pure, total)",
            "return &storage.value;",
            "return &mut storage.value;",
            true,
        ),
        ("", "return &storage.value;", "return &mut storage.value;", false),
        ("executes(pure)", "return &storage.value;", "return &mut storage.value;", false),
        ("executes(total)", "return &storage.value;", "return &mut storage.value;", false),
        (
            "when(storage.value == 0) { executes(pure, total) }",
            "return &storage.value;",
            "return &mut storage.value;",
            false,
        ),
        (
            "when(true) { executes(pure, total) }",
            "return &storage.value;",
            "return &mut storage.value;",
            true,
        ),
        (
            "executes(pure, total)",
            r#"panic("failure");"#,
            "return &mut storage.value;",
            false,
        ),
        ("executes(pure, total)", "return &storage.value;", "loop {}", false),
        (
            "executes(pure, total)",
            "return &storage.value;",
            "storage.value = 1; return &mut storage.value;",
            false,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            struct Policy {{ mut value: i32; }}

            impl Policy(Storage<i32>)
            {{
                trusted static func create(pos value: i32) -> Self
                {{ return Policy {{ value = value }}; }}

                static func borrow(pos storage: &Self) -> &i32 {contract}
                {{ {shared} }}

                static func borrow_mut(pos storage: &mut Self) -> &mut i32 {contract}
                {{ {mutable} }}

                trusted static func release(pos storage: Self) {{}}
            }}

            func root(pos value: &box[Policy] i32) -> i32 executes(pure, total)
            {{
                return match value {{ case box(inner) {{ yield inner; }} }};
            }}
        "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingExecutionGuaranteeNotProven),
            &source,
        );
    }
}

#[test]
fn abstract_calls_use_only_declared_unconditional_trait_promises() {
    for (parameters, subject, constraint, promise, property, valid) in [
        ("", "Value", "", "executes(total)", "total", true),
        ("<T>", "T", "with(T: Readable)", "executes(total)", "total", true),
        ("<T>", "T", "with(T: Readable)", "", "total", false),
        ("", "view Readable", "", "executes(pure, total)", "pure", true),
        ("", "view Readable", "", "executes(pure, total)", "total", true),
        ("", "view Readable", "", "", "pure", false),
    ] {
        let source = r#"
            module app;
            trait Readable { func read() -> bool PROMISE; }
            struct Value {}
            impl Value(Readable)
            {
                func read() -> bool executes(pure, total) { return true; }
            }
            func rootPARAMETERS(pos value: &SUBJECT) -> bool
                CONSTRAINT
                executes(PROPERTY)
            {
                return value.read();
            }
        "#
        .replace("PARAMETERS", parameters)
        .replace("SUBJECT", subject)
        .replace("CONSTRAINT", constraint)
        .replace("PROMISE", promise)
        .replace("PROPERTY", property);

        let compilation = compilation(&source);

        bray_testing::assert_diagnostic_free(compilation.check_diagnostics(), valid, &source);

        if !valid {
            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            );
        }
    }
}

#[test]
fn lifecycle_fulfillments_and_trait_defaults_keep_execution_obligations() {
    for (provided, valid) in [("executes(total)", true), ("", false)] {
        let source = r#"
            module app;
            struct Value { destruct() PROVIDED {} }
            trait Disposable { destruct() executes(total); }
            impl Value(Disposable) {}
        "#
        .replace("PROVIDED", provided);

        bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
    }

    for (body, valid) in [("return true;", true), ("loop {}", false)] {
        let source = r#"
            module app;
            trait Readable { func read() -> bool executes(total) { BODY } }
            struct Value {}
            impl Value(Readable) {}
        "#
        .replace("BODY", body);

        bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}

#[test]
fn trait_guarded_postconditions_follow_completion_evidence() {
    for (post, body, valid) in [
        ("result", "true", true),
        ("!result", "false", false),
        ("result", "false", false),
        ("true", "true", false),
    ] {
        let source = r#"
            module app;
            trait Readable
            {
                func read(pos flag: bool) -> bool
                    when(flag) { ensures(result) };
            }
            struct Value {}
            impl Value(Readable)
            {
                func read(pos flag: bool) -> bool
                    when(flag) { ensures(POST) }
                {
                    return BODY;
                }
            }
        "#
        .replace("POST", post)
        .replace("BODY", body);

        bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}

#[test]
fn trait_fulfillments_cannot_invent_execution_properties() {
    for (provided, valid) in [
        ("executes(pure, total)", true),
        ("executes(total)", false),
        ("", false),
    ] {
        let source = r#"
            module app;

            trait Readable
            {
                func read() -> bool
                    executes(pure, total);
            }

            struct Value {}

            impl Value(Readable)
            {
                func read() -> bool
                    PROVIDED
                {
                    return true;
                }
            }
        "#
        .replace("PROVIDED", provided);

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        bray_testing::assert_diagnostic_free(diagnostics, valid, &source);

        if !valid {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            );
        }
    }
}

#[test]
fn trait_guard_implication_maps_the_fulfillment_inputs() {
    for (guard, valid) in [("true", true), ("flag", true), ("!flag", false)] {
        let source = r#"
            module app;

            trait Readable
            {
                func read(pos flag: bool) -> bool
                    when(flag)
                    {
                        executes(total)
                    };
            }

            struct Value {}

            impl Value(Readable)
            {
                func read(pos flag: bool) -> bool
                    when(GUARD)
                    {
                        executes(total)
                    }
                {
                    return flag;
                }
            }
        "#
        .replace("GUARD", guard);

        bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}
