use crate::test_support::{compilation, lowered_mir, source_function_diagnostics, source_function_lowering};

use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticKind;

use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn observed_call_result_patterns_evaluate_their_subject_once() {
    for body in [
        "match make() { case ?value { let (first, second) = value; return first; } case none { return 0; } }",
        "if let ?value = make() { let (first, second) = value; return first; } return 0;",
    ] {
        for subject in [
            "make()",
            "trusted make()",
            "trusted internal make()",
            "(trusted internal make())",
        ] {
            let body = body.replace("make()", subject);

            let (module, requirement) = if subject.contains("trusted") {
                (
                    "trusted module app; trusted predicate available();",
                    "requires(trusted available())",
                )
            } else {
                ("module app;", "")
            };

            let source = format!(
                "{module} internal func make() -> (i32, bool)? {requirement} {{ return (7, true); }} func main() -> i32 {requirement} {{ {body} }}"
            );

            let compilation = compilation(&source);
            let diagnostics = compilation.check_diagnostics();

            assert!(!diagnostics.has_errors(), "{source}: {diagnostics:?}");

            let lowered = source_function_lowering(&compilation, "main");

            let mir = lowered_mir(&lowered);

            let calls = mir
                .operations()
                .iter()
                .filter(|operation| matches!(operation.kind(), bray_ir::MirOperationKind::Call(_)))
                .count();

            assert_eq!(calls, 1, "the subject must be evaluated only before entering the arm: {mir:?}");
        }
    }
}

#[test]
fn singleton_member_moves_are_rejected_only_when_the_container_has_cleanup() {
    for (lifecycle, whole_value_cleanup) in [
        ("", false),
        ("destruct() {}", true),
        ("finalize() {}", true),
        ("consume enter() -> bool { return true; } exit(pos lease: bool) {}", false),
    ] {
        for (declaration, body) in [
            (
                format!("struct Wrapper {{ value: Item; {lifecycle} }}"),
                "return wrapper.value;",
            ),
            (
                format!("union Wrapper {{ Only(value: Item); {lifecycle} }}"),
                "match wrapper { case Only(value = item) { return item; } }",
            ),
        ] {
            let source = format!(
                "module app; struct Item {{}} {declaration}\n                    func unpack(pos wrapper: Wrapper) -> Item {{ {body} }}"
            );

            let compilation = compilation(&source);
            let diagnostics = source_function_diagnostics(&compilation, "unpack");

            if whole_value_cleanup {
                assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::CheckingIncompleteLifecycleStorage);
            } else {
                assert!(!diagnostics.has_errors(), "{source}: {diagnostics:?}");
            }
        }
    }
}

#[test]
fn cleanup_mutation_keeps_later_branches_reachable() {
    let compilation = compilation(
        r#"
        module example;
        struct Counter { mut value: i32; }
        struct Guard { counter: &mut Counter; destruct() { self.counter.value = 1; } }
        func main() -> i32 {
            let mut counter: Counter = { value = 0 };
            { let guard: Guard = { counter = &mut counter }; }
            if counter.value == 0 { return 1; }
            counter.value = 2;
            return 0;
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn reinitializing_a_moved_destination_lowers_valid_mir() {
    for body in [
        "take(value); value = Value { value = false };",
        "value = identity(value);",
    ] {
        let compilation = compilation(&format!(
            r#"
            module example;
            struct Value
            {{
                value: bool;
                finalize()
                    executes(pure, total)
                {{}}
            }}
            func take(pos value: Value)
            {{}}
            func identity(pos value: Value) -> Value
            {{
                return value;
            }}
            func main()
            {{
                let mut value: Value = {{ value = true }};
                {body}
            }}
            "#,
        ));

        assert_main_lowers_valid_mir(&compilation, body);
    }
}

#[test]
fn replacing_a_nullable_with_a_finalizer_lowers_valid_mir() {
    for initializer in ["none", "Value { value = true }"] {
        let compilation = compilation(&format!(
            r#"
            module example;
            struct Value
            {{
                value: bool;
                finalize()
                    executes(pure, total)
                {{}}
            }}
            func main() -> Value?
            {{
                let mut value: Value? = {initializer};
                value = Value {{ value = false }};
                return value;
            }}
            "#,
        ));

        assert_main_lowers_valid_mir(&compilation, initializer);
    }
}

#[test]
fn replacing_a_union_variant_with_a_finalizer_lowers_valid_mir() {
    let compilation = compilation(
        r#"
        module example;
        struct Value
        {
            value: bool;
            finalize()
                executes(pure, total)
            {}
        }
        union Choice
        {
            Empty;
            Item(pos value: Value);
        }
        func main() -> Choice
        {
            let mut value: Choice = Empty;
            match value
            {
                case Empty
                {
                    value = Choice.Item(Value { value = false });
                }
                case Item(_) {}
            }
            return value;
        }
        "#,
    );

    assert_main_lowers_valid_mir(&compilation, "union replacement");
}

#[test]
fn compound_assignment_lowers_valid_mir() {
    let compilation = compilation(
        r#"
        module example;
        func main() -> i32
        {
            let mut value: i32 = 0;
            value += 1;
            return value;
        }
        "#,
    );

    assert_main_lowers_valid_mir(&compilation, "compound assignment");
}

#[test]
fn compound_assignment_with_an_async_finalizer_lowers_valid_mir() {
    let compilation = compilation(
        r#"
        module example;
        @link(name = "native")
        @symbol(name = "pause")
        extern async func pause();
        struct Value
        {
            value: u32;
            async finalize()
            {
                await pause();
            }
        }
        impl ValueAdd = Value(Add<Value>)
        {
            type Output = Value;
            func add(pos rhs: &Value) -> Value
            {
                return Value { value = self.value + rhs.value };
            }
        }
        async func main()
        {
            let mut value = Value { value = 1 };
            let increment = Value { value = 2 };
            value += increment;
        }
        "#,
    );

    assert_main_lowers_valid_mir(&compilation, "async compound assignment");
}

#[test]
fn a_name_of_several_alternatives_lowers_valid_mir_for_every_use() {
    for (arm, body) in [
        ("First(payload) | Second(payload)", "return payload.value;"),
        ("First(payload) | Second(payload)", "return read(&payload);"),
        ("First(mut payload) | Second(mut payload)", "payload.value = 3;"),
        ("First(mut payload) | Second(mut payload)", "payload = Payload { value = 3 };"),
        ("First(mut payload) | Second(mut payload)", "increment(&mut payload);"),
        (
            "First(mut payload) | Second(mut payload) when payload.value > 0",
            "payload.value = 3;",
        ),
    ] {
        for parameter in ["mut pos subject: Choice", "pos subject: &mut Choice"] {
            let compilation = compilation(&format!(
                r#"
                module example;
                struct Payload {{ mut value: i32; destruct() {{}} }}
                union Choice {{ First(pos mut payload: Payload); Second(pos mut payload: Payload); Empty; }}
                func read(pos payload: &Payload) -> i32 {{ return payload.value; }}
                func increment(pos payload: &mut Payload) {{ payload.value += 1; }}
                func main({parameter}) -> i32
                {{
                    match subject
                    {{
                        case {arm} {{ {body} }}
                        case _ {{}}
                    }}
                    return 0;
                }}
                "#
            ));

            assert_main_lowers_valid_mir(&compilation, &format!("{parameter}: {arm} {{ {body} }}"));
        }
    }
}

/// Asserts that a compilation has no diagnostics and that its `main` lowers to valid MIR.
#[track_caller]
fn assert_main_lowers_valid_mir(compilation: &Compilation, case: &str) {
    let diagnostics = compilation.check_diagnostics();

    assert!(diagnostics.is_empty(), "{case}: {diagnostics:?}");

    let lowered = source_function_lowering(compilation, "main");

    assert_eq!(lowered_mir(&lowered).validate(), Ok(()), "{case}");
}
