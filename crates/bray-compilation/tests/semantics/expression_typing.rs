use super::support::fixtures::source_errors;
use crate::test_support::{
    compilation, compilation_with_sources_and_worker_budget, only_call_selection, source_callable_body_key,
    source_function_body_key,
};
use bray_bound_tree::{BoundCallableTarget, SemanticSelection};
use bray_diagnostics::{DiagnosticArg, DiagnosticKind, DiagnosticNoteKind, DiagnosticType};
use bray_symbols::ConstantValueKind;

#[test]
fn panic_arguments_require_one_message_before_lowering() {
    for (call, count) in [("panic()", 0), ("panic(\"one\", \"two\")", 2)] {
        for modifier in ["", "async "] {
            for statement in [
                format!("{call};"),
                format!("for item in 0..2 {{ {call}; }}"),
            ] {
                let source = format!("module app; {modifier}func main() {{ {statement} }}");
                let compilation = compilation(&source);
                let diagnostics = compilation.check_diagnostics();

                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    DiagnosticKind::BindingPanicArgumentCountMismatch,
                );

                let diagnostic = diagnostics
                    .iter()
                    .find(|diagnostic| diagnostic.kind() == DiagnosticKind::BindingPanicArgumentCountMismatch)
                    .expect("panic argument count retains its specific cause");

                assert!(diagnostic.args().contains(&DiagnosticArg::actual_count(count)));

                let lowered = compilation
                    .lowered_unit(source_callable_body_key(&compilation))
                    .expect("invalid panic arguments preserve binding diagnostics");

                assert!(lowered.value().is_none(), "{source}");
            }
        }
    }
}

#[test]
fn panic_arguments_reject_names_before_the_mapping_is_erased() {
    for name in ["message", "other"] {
        let source = format!("module app; func main() {{ panic({name} = \"message\"); }}");
        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::BindingNamedPanicArgument);

        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.kind() == DiagnosticKind::BindingNamedPanicArgument)
            .expect("panic argument name retains its specific cause");

        assert!(diagnostic.args().contains(&DiagnosticArg::spelling(
            bray_diagnostics::DiagnosticArgName::ReferencedName,
            bray_testing::diagnostic_snippet(name),
        )));

        let span = diagnostic.primary_span().expect("argument name retains its source");

        assert_eq!(
            compilation
                .source(span.source_id())
                .expect("source exists")
                .text_slice(compilation.text_span(span).range()),
            Some(name)
        );

        let lowered = compilation
            .lowered_unit(source_callable_body_key(&compilation))
            .expect("named panic arguments preserve binding diagnostics");

        assert!(lowered.value().is_none());
    }
}

#[test]
fn panic_arguments_accept_one_string_with_an_optional_trailing_comma() {
    for call in [
        "panic(\"message\")",
        "panic(\"message\",)",
        "panic(make_message(text = \"message\"))",
    ] {
        for modifier in ["", "async "] {
            let source = format!(
                "module app; func make_message(text: string) -> string {{ return text; }} \
                 {modifier}func main() {{ for item in 0..2 {{ {call}; }} }}"
            );

            let compilation = compilation(&source);

            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{source}: {:?}",
                compilation.check_diagnostics()
            );

            let lowered = crate::test_support::source_function_lowering(&compilation, "main");

            let mir = lowered
                .value()
                .as_ref()
                .and_then(bray_lowering::LoweredUnit::mir)
                .expect("valid panic retains executable MIR");

            assert_eq!(mir.validate(), Ok(()), "{source}: {mir:?}");
        }
    }
}

#[test]
fn panic_and_assertion_arguments_preserve_required_message_and_condition_types() {
    for call in ["panic(42)", "panic(true)", "assert(42)", "assert(true, 42)"] {
        let source = format!("module app; func main() {{ {call}; }}");
        let compilation = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::CheckingIncompatibleExpressionType,
        );
    }
}

#[test]
fn assertion_arguments_keep_their_condition_and_optional_message_grammar() {
    for call in [
        "assert()",
        "assert(true, \"one\", \"two\")",
        "assert(condition = true)",
    ] {
        let source = format!("module app; func main() {{ {call}; }}");
        let compilation = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::SyntaxExpectedToken,
        );
    }
}

#[test]
fn incompatible_pointer_handle_reports_a_call_error_before_lowering() {
    let compilation = compilation_with_sources_and_worker_budget(
        &[
            r#"trusted module app;

using core.memory;
using internal app.platform;

trusted func main()
{
    let mut transferred: u64 = 99;
    let progress: DataPointer<u64> = core.memory.address_of_mut<u64>(&mut transferred);
    let handle: DataPointer<u8> = core.memory.null<u8>();

    let read: u32 = trusted internal app.platform.handle_read(
        handle,
        destination = handle,
        length = 0,
        transferred = progress,
    );
}
"#,
            r#"trusted internal module app.platform;

trusted internal func handle_read(
    pos handle: u64,
    standard_stream: u32 = 0,
    destination: DataPointer<u8>,
    length: u64,
    transferred: DataPointer<u64>,
) -> u32
{
    return 0;
}
"#,
        ],
        bray_compilation::WorkerBudget::serial(),
    );

    let key = source_function_body_key(&compilation, "main");

    let selections = compilation
        .semantic_selections(key.clone())
        .expect("fixture callable must have semantic selections");

    let diagnostic = selections
        .diagnostics()
        .by_kind(DiagnosticKind::CheckingIncompatibleExpressionType)
        .next()
        .expect("invalid handle must retain its type diagnostic");

    bray_testing::assert_goal_state_diagnostic(diagnostic);

    assert!(diagnostic.args().contains(&DiagnosticArg::expected_type(DiagnosticType::U64)));

    let span = diagnostic.primary_span().expect("type error must retain its argument span");

    let source = compilation
        .source(span.source_id())
        .expect("fixture `source` call must succeed");

    assert_eq!(source.text_slice(span.resolve(source).range()).map(str::trim), Some("handle"));

    let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

    assert!(lowered.value().is_none());
    assert!(lowered.diagnostics().has_errors());
}

#[test]
fn yielded_diverging_calls_preserve_never_at_a_value_join() {
    for expression in [
        "match choice { case true { yield 1; } case false { yield trusted core.target.abort(); } }",
        "if choice { yield 1; } else { yield trusted core.target.abort(); }",
        "loop { if choice { break 1; } break trusted core.target.abort(); }",
    ] {
        let source = format!(
            r#"trusted module app;

using core.target;
trusted func choose(pos choice: bool) -> usize uses(intrinsic) {{ return {expression}; }}"#
        );

        let compilation = compilation(&source);
        let key = source_callable_body_key(&compilation);

        let selections = compilation
            .semantic_selections(key.clone())
            .expect("diverging call must retain its selected signature");

        assert!(selections.diagnostics().is_empty(), "{:?}", selections.diagnostics());

        let lowered = compilation.lowered_unit(key).expect("diverging join must lower");

        assert!(lowered.diagnostics().is_empty(), "{:?}", lowered.diagnostics());

        assert!(lowered.value().as_ref().and_then(|unit| unit.mir()).is_some());
    }
}

#[test]
fn unrepresentable_literals_publish_recovery_values_and_diagnostics() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main()\n",
        "{\n",
        "    let value: i8 = 128;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let values = match compilation.literal_values(key) {
        Ok(values) => values,
        Err(error) => panic!("invalid literal values must recover: {error:?}"),
    };

    assert_eq!(
        values
            .diagnostics()
            .by_kind(DiagnosticKind::CheckingConstantLiteralNotRepresentable)
            .count(),
        1
    );

    let [entry] = values.value().entries() else {
        panic!("source must publish one literal value");
    };

    let semantic_values = match compilation.semantic_value_store() {
        Ok(values) => values,
        Err(error) => panic!("semantic values must publish: {error:?}"),
    };

    let value = semantic_values.constant_value_data(entry.value());

    assert!(matches!(value.kind(), ConstantValueKind::Error));
}

#[test]
fn contextual_numeric_operations_do_not_retain_provisional_diagnostics() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func padding(pos width: usize, pos length: usize) -> usize\n",
        "{\n",
        "    let remaining: usize = width - length;\n",
        "\n",
        "    return remaining;\n",
        "}\n",
    ));

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn conversion_targets_adapt_the_literals_they_convert() {
    let adapted = compilation(concat!(
        "module app;\n",
        "func main()\n",
        "{\n",
        "    let small = 100 as i8;\n",
        "    let negative = (-100) as i8;\n",
        "    let negated = -100 as i8;\n",
        "    let wide = 5_000_000_000 as i64;\n",
        "    let real = 0.5 as r32;\n",
        "}\n",
    ));

    assert!(!adapted.check_diagnostics().has_errors(), "{:#?}", adapted.check_diagnostics());

    let unrepresentable = compilation("module app; func main() { let value = 200 as i8; }");

    bray_testing::assert_goal_state_diagnostic_kind(
        unrepresentable.check_diagnostics(),
        DiagnosticKind::CheckingConstantLiteralNotRepresentable,
    );
}

#[test]
fn callable_values_are_classified_from_converged_types() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main()\n",
        "{\n",
        "    let operation: func(pos value: i32) -> i32 = identity;\n",
        "    let result = operation(1);\n",
        "}\n",
        "func identity(pos value: i32) -> i32\n",
        "{\n",
        "    return value;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let types = match compilation.expression_types(key.clone()) {
        Ok(types) => types,
        Err(error) => panic!("callable-value expression types must publish: {error:?}"),
    };

    let selections = match compilation.semantic_selections(key) {
        Ok(selections) => selections,
        Err(error) => panic!("callable-value selection must publish: {error:?}"),
    };

    let selection = only_call_selection(selections.value());

    let SemanticSelection::Call(call) = selection.selection() else {
        panic!("callable value must publish a call selection");
    };

    assert!(matches!(call.target(), BoundCallableTarget::Indirect(_)));

    assert!(!types.value().is_recovered());
}

#[test]
fn direct_lambda_calls_use_nested_callable_types_and_identities() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main()\n",
        "{\n",
        "    let result = lambda(pos value: i32) -> i32\n",
        "    {\n",
        "        return value;\n",
        "    }(1);\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let types = match compilation.expression_types(key.clone()) {
        Ok(types) => types,
        Err(error) => panic!("lambda expression types must publish: {error:?}"),
    };

    let selections = match compilation.semantic_selections(key) {
        Ok(selections) => selections,
        Err(error) => panic!("lambda call selection must publish: {error:?}"),
    };

    assert!(!types.value().is_recovered());

    let selection = only_call_selection(selections.value());

    let SemanticSelection::Call(call) = selection.selection() else {
        panic!("direct lambda invocation must publish a call selection");
    };

    assert!(matches!(call.target(), BoundCallableTarget::Anonymous(_)));
}

#[test]
fn nullable_destinations_do_not_become_async_initializer_evidence() {
    let compilation = compilation(
        r#"
        module app;

        struct Capture
        {
            value: i32;
        }

        async func body(pos capture: Capture)
        {
        }

        func optional() -> Future<unit>?
        {
            return none;
        }

        func main()
        {
            let pending: Future<unit>? = body(Capture { value = 1 });
            let inferred = body(Capture { value = 2 });
            let lifted: Future<unit>? = inferred;
            let aggregate: (i32, i32)? = (3, 4);
        }

        // A synchronous body can't end a future that it didn't create, so this one hands it on.
        func forward() -> Future<unit>?
        {
            let already_nullable: Future<unit>? = optional();

            return already_nullable;
        }
    "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn nullable_initializers_do_not_satisfy_present_destinations() {
    let compilation = compilation(
        r#"
        module app;

        func optional() -> Future<unit>?
        {
            return none;
        }

        func main()
        {
            let required: Future<unit> = optional();
        }
    "#,
    );

    assert!(
        compilation
            .check_diagnostics()
            .by_kind(DiagnosticKind::CheckingIncompatibleExpressionType)
            .next()
            .is_some()
    );
}

#[test]
fn directional_initializers_preserve_contextual_variant_types() {
    let compilation = compilation(
        r#"
        module app;

        union Choice
        {
            Empty;
            Value(value: i32);
        }

        func receive(pos choice: Choice = Empty)
        {
        }

        func main()
        {
            let empty: Choice = Empty;
            let value: Choice = Value(value = 1);
            let dotted: Choice = .Value(value = 2);
            let optional: Choice? = Value(value = 3);

            receive(Value(value = 4));
            receive();
        }
        "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn byte_extents_report_incorrect_argument_counts() {
    let compilation = compilation(
        r#"
            module app;

            func sample()
            {
                let buffer: bytes<1, 2> = [0; 1];
            }
        "#,
    );

    let key = source_callable_body_key(&compilation);

    let declared = compilation
        .declared_value_type_templates(key.clone())
        .expect("fixture `declared_value_type_templates` call must succeed");

    let diagnostic = declared
        .diagnostics()
        .by_kind(DiagnosticKind::BindingGenericArgumentCountMismatch)
        .next()
        .expect("invalid byte extent arity retains its source diagnostic");

    bray_testing::assert_goal_state_diagnostic(diagnostic);

    assert!(diagnostic.args().contains(&DiagnosticArg::expected_count(1)));

    assert!(diagnostic.args().contains(&DiagnosticArg::actual_count(2)));

    let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

    assert!(lowered.value().is_none());

    assert!(
        lowered
            .diagnostics()
            .by_kind(DiagnosticKind::BindingGenericArgumentCountMismatch)
            .next()
            .is_some()
    );
}

#[test]
fn embedded_type_equality_extents_do_not_assume_their_unchecked_header() {
    let compilation = compilation(
        r#"
        module app;

        const func extent() -> usize
        {
            return 1;
        }

        func accept<T>(pos value: T) -> [bool; extent()]
            with ([bool; extent()] == T)
        {
            return value;
        }

        func caller() -> [bool; 1]
        {
            return accept<[bool; 1]>([true]);
        }
        "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    assert!(
        crate::test_support::source_function_lowering(&compilation, "caller")
            .value()
            .is_some()
    );
}

#[test]
fn a_body_treats_types_that_its_premises_equate_as_one_type() {
    for body in [
        "func accept<T>(pos value: T) -> bool with (bool == T) { return value; }",
        "func accept<T>(pos value: bool) -> T with (bool == T) { return value; }",
        "func accept<T>(pos value: T) -> bool with (T == bool) { let copy: bool = value; return copy; }",
        "func accept<T>(pos value: bool) -> [T; 2] with (bool == T) { let pair: [T; 2] = [value, value]; return pair; }",
    ] {
        let source = format!("module app;\n{body}\n");
        let compilation = compilation(&source);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{body}\n{:#?}",
            compilation.check_diagnostics()
        );

        let lowered = crate::test_support::source_function_lowering(&compilation, "accept");

        assert!(lowered.value().is_some(), "{body}\n{:#?}", lowered.diagnostics());
    }
}

#[test]
fn source_predicate_extents_reuse_checked_type_and_trait_headers() {
    for premise in ["T == bool", "T: Copyable"] {
        let source = r#"
            module app;

            const func extent<T>() -> usize
                with ($PREMISE)
            {
                return 1;
            }

            const func allowed<T>() -> bool
            {
                return true;
            }

            func accept<T>()
                with ($PREMISE, allowed<[bool; extent<T>()]>())
            {
            }

            func caller()
            {
                accept<bool>();
            }
        "#
        .replace("$PREMISE", premise);

        let compilation = compilation(&source);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{source}\n{:#?}",
            compilation.check_diagnostics()
        );

        assert!(
            crate::test_support::source_function_lowering(&compilation, "caller")
                .value()
                .is_some()
        );
    }
}

#[test]
fn inherited_trait_premises_follow_scoped_type_equalities() {
    for (left, valid) in [("bool", true), ("u8", false)] {
        let source = r#"
            module app;

            func constrained<T>(pos value: T)
                with (T: Copyable)
            {
            }

            struct Holder<T, U>
            {
                value: U;
            }

            impl Holder<T, U>
                with (T == T, U: Copyable)
            {
                consume func convert()
                    with (T == U)
                {
                    constrained(self.value);
                }
            }

            func caller()
            {
                let value: Holder<$LEFT, bool> = { value = true };
                value.convert();
            }
        "#
        .replace("$LEFT", left);

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{source}\n{diagnostics:#?}");

            assert!(
                crate::test_support::source_function_lowering(&compilation, "caller")
                    .value()
                    .is_some()
            );
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingNoApplicableCandidate);
        }
    }
}

#[test]
fn diverging_catch_operands_take_the_expected_success_type() {
    for (success, operand) in [
        ("unit", "{ panic(\"abandon\"); }"),
        ("i32", "{ panic(\"abandon\"); }"),
        ("i32", "panic(\"abandon\")"),
    ] {
        let source = format!(
            r#"module app;

func observe<T>(pos result: Result<T, PanicReport>) with(disposable<T>()) {{}}

func main()
{{
    let caught: Result<{success}, PanicReport> = catch {operand};
    observe<{success}>(caught);
}}"#
        );

        let compilation = compilation(&source);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{source}: {:#?}",
            compilation.check_diagnostics()
        );
    }
}

#[test]
fn a_lambda_in_a_default_value_does_not_replace_the_body() {
    let compilation = compilation(
        r#"
        module app;

        const func described(pos value: usize = (const lambda(pos inner: usize) -> usize { return inner; })(1)) -> i32
        {
            return -1;
        }

        const DESCRIBED: i32 = described();
    "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn a_propagated_value_must_have_a_form_that_propagates() {
    for (body, kind) in [
        (
            "func given(pos input: u8) -> Result<u8, bool> { let value: u8 = try input; return Ok(value); }",
            DiagnosticKind::CheckingTriedValueNotResult,
        ),
        (
            "func given(pos input: u8?) -> Result<u8, bool> { let value: u8 = try input; return Ok(value); }",
            DiagnosticKind::CheckingTriedValueNotResult,
        ),
        (
            "func given(pos input: u8) -> u8? { let value: u8 = input?; return value; }",
            DiagnosticKind::CheckingPropagatedValueNotNullable,
        ),
    ] {
        let source = format!("module app; {body}");
        let compilation = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), kind);
    }
}

#[test]
fn a_conditional_without_an_else_body_yields_only_where_its_condition_holds() {
    let source = r#"
        module app;

        func proven(pos value: u32) -> u32
            requires(value < 10)
        {
            return if value < 10 { yield value; };
        }

        func unproven(pos count: u32) -> u32
        {
            return if count < 10 { yield count; };
        }

        func statement(pos limit: u32)
        {
            if limit < 10 { return; }
        }
    "#;

    let compilation = compilation(source);

    let errors = compilation
        .check_diagnostics()
        .iter()
        .map(|diagnostic| {
            let span = compilation
                .text_span(diagnostic.primary_span().expect("an error has a source"))
                .range();

            let notes = diagnostic.notes().iter().map(|note| note.kind()).collect::<Vec<_>>();

            (
                diagnostic.kind(),
                span.slice_str(source).expect("an error lies in the source"),
                notes,
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(
        errors,
        [(
            DiagnosticKind::CheckingElseBodyRequired,
            "if count < 10 { yield count; }",
            vec![DiagnosticNoteKind::AddElseBody]
        )]
    );
}

#[test]
fn a_target_and_a_tuple_element_keep_their_own_type() {
    for (parameter, body, wrong) in [
        ("&i32", "return a.*;", None),
        ("&i32", "let other: bool = a.*; return 1;", Some("a.*")),
        ("&&i32", "return a.*.*;", None),
        ("&&i32", "return a.*;", Some("a.*")),
        ("&&i32", "let other: i32 = 1; return other + a.*;", Some("a.*")),
        ("&mut i32", "let other: bool = a.*; return 1;", Some("a.*")),
        ("box[Heap] i32", "let other: bool = a.*; return 1;", Some("a.*")),
        ("(i32, bool)", "return a.0;", None),
        ("(bool, bool)", "return a.0;", Some("a.0")),
        ("&(bool, bool)", "return a.1;", Some("a.1")),
    ] {
        let source = format!("module app; func check(pos a: {parameter}) -> i32 {{ {body} }}");

        let expected = wrong
            .into_iter()
            .map(|text| (DiagnosticKind::CheckingIncompatibleExpressionType, text.to_owned()))
            .collect::<Vec<_>>();

        assert_eq!(source_errors(&source), expected, "{parameter}: {body}");
    }
}

#[test]
fn a_module_has_only_its_declarations_as_members() {
    for member in ["missing", "0"] {
        let source = format!("module app; func read() -> usize {{ return app.{member}; }}");

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation(&source).check_diagnostics(),
            DiagnosticKind::BindingUnresolvedName,
        );
    }
}

#[test]
fn expressions_as_deep_as_the_parser_allows_are_checked_and_lowered() {
    let chain = |operand: &str, operator: &str| [operand; 1000].join(operator);

    let source = format!(
        r#"
            module app;

            const TOTAL: u32 = {};

            func mixed(pos value: u32) -> u32 {{ return {}; }}
            func scaled(pos value: r64) -> r64 {{ return {}; }}
            func all(pos value: bool) -> bool {{ return {}; }}

            func chosen(pos value: u32) -> u32 {{
                {} else {{ return TOTAL; }}
            }}
        "#,
        chain("1", " + "),
        chain("value", " ^ "),
        chain("value", " * "),
        chain("value", " && "),
        chain("if value == 3 { return 1; }", " else "),
    );

    assert_eq!(source_errors(&source), []);
}

#[test]
fn a_borrow_of_a_value_with_the_wrong_type_has_one_error() {
    for body in ["let number: &u8 = &value;", "take(&value);"] {
        let source = format!("module app; func take(pos number: &u8) {{}} func caller(pos value: u32) {{ {body} }}");

        assert_eq!(
            source_errors(&source),
            [(DiagnosticKind::CheckingIncompatibleExpressionType, "value".to_owned())],
            "{body}"
        );
    }
}
