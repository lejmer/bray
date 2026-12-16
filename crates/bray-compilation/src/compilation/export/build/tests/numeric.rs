use bray_diagnostics::DiagnosticKind;
use bray_symbols::ConstantValueKind;

use super::fixtures::{execution_consumer, source_constant_value, standard_library_compilation};

const NUMERIC_SOURCES: [&str; 3] = [
    include_str!("../../../../../../../standard-library/std/src/std.bray"),
    include_str!("../../../../../../../standard-library/std/src/numeric/policy.bray"),
    include_str!("../../../../../../../standard-library/std/src/numeric/limits.bray"),
];

#[test]
fn numeric_truncation_values_agree_in_source_and_imported_constants() {
    let provider = standard_library_compilation(NUMERIC_SOURCES);

    for (source_type, target_type, value, expected) in [
        ("u16", "u8", "257", "1"),
        ("u16", "i8", "255", "-1"),
        ("i16", "u8", "-1", "255"),
        ("r64", "i8", "-128.75", "std.numeric.I8_MIN"),
        ("r64", "u8", "-0.75", "0"),
        ("r32", "i32", "1.75", "1"),
        ("r32", "u32", "65504.0", "65504"),
        ("r32", "r64", "1.5", "1.5"),
        ("i32", "r64", "2147483647", "2147483647.0"),
        ("u32", "r64", "42", "42.0"),
    ] {
        let source = format!(
            r#"
            module app;

            using std.numeric;

            const INPUT: {source_type} = {value};
            const VALUE: {target_type} = std.numeric.truncate_to<{target_type}>(INPUT);
            const CORRECT: bool = VALUE == {expected};
        "#
        );

        let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source.as_str()]));

        let imported = execution_consumer(&provider, &source);

        for compilation in [&local, &imported] {
            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{source}: {:#?}",
                compilation.check_diagnostics()
            );

            assert_eq!(
                source_constant_value(compilation, "CORRECT").kind(),
                &ConstantValueKind::Boolean(true)
            );
        }
    }
}

#[test]
fn numeric_truncation_rejects_invalid_constant_domains_with_requirement_context() {
    let provider = standard_library_compilation(NUMERIC_SOURCES);

    for (target_type, value) in [
        ("i8", "-129.0"),
        ("i8", "128.0"),
        ("u8", "-1.0"),
        ("u8", "256.0"),
    ] {
        let source = format!(
            r#"
            module app;

            using std.numeric;

            const INPUT: r64 = {value};
            const VALUE: {target_type} = std.numeric.truncate_to<{target_type}>(INPUT);
        "#
        );

        let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source.as_str()]));

        let imported = execution_consumer(&provider, &source);

        for compilation in [&local, &imported] {
            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                DiagnosticKind::CheckingConstantCallRequirementNotProven,
            );

            let diagnostic = compilation
                .check_diagnostics()
                .by_kind(DiagnosticKind::CheckingConstantCallRequirementNotProven)
                .next()
                .expect("invalid truncation reports its precondition");

            assert!(diagnostic.primary_span().is_some(), "{diagnostic:#?}");
        }
    }
}

#[test]
fn numeric_truncation_rejects_unsupported_types_before_lowering() {
    let provider = standard_library_compilation(NUMERIC_SOURCES);

    for (source_type, target_type) in [
        ("bool", "u8"),
        ("char", "u8"),
        ("u8", "bool"),
        ("r64", "r32"),
        ("i64", "r32"),
        ("u128", "r64"),
        ("c64", "r64"),
        ("[u8; 1]", "u8"),
    ] {
        let source = format!(
            r#"
            module app;

            using std.numeric;

            func invalid(pos value: {source_type}) -> {target_type}
            {{
                return std.numeric.truncate_to<{target_type}>(value);
            }}
        "#
        );

        let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source.as_str()]));

        let imported = execution_consumer(&provider, &source);

        for compilation in [&local, &imported] {
            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                DiagnosticKind::CheckingNoApplicableCandidate,
            );
        }
    }
}

#[test]
fn numeric_truncation_preserves_callable_value_and_predicate_contracts() {
    let source = r#"
        module app;

        using std.numeric;

        callable Narrow = const func(pos source: r64) -> i8
            requires(source > -129.0 && source < 128.0);

        callable QueriedNarrow = const func(pos source: r64) -> i8
            requires(std.numeric.in_truncation_domain<i8>(source));

        callable IntegerNarrow = const func(pos source: u16) -> u8
            requires(std.numeric.in_truncation_domain<u8>(source));

        const func queried_convert(pos value: r64) -> i8
            requires(value > -129.0, value < 128.0)
        {
            let selected: QueriedNarrow = std.numeric.truncate_to<i8, r64>;

            return selected(value);
        }

        public func runtime_integer(pos value: u16) -> u8
        {
            let selected: IntegerNarrow = std.numeric.truncate_to<u8, u16>;

            return selected(value);
        }

        const func convert(pos value: r64) -> i8
            requires(value > -129.0, value < 128.0)
        {
            let selected: Narrow = std.numeric.truncate_to<i8, r64>;

            return selected(value);
        }

        predicate guarded(value: r64) = if value > -129.0 && value < 128.0
        {
            yield std.numeric.truncate_to<i8>(value) >= std.numeric.I8_MIN;
        }
        else
        {
            yield true;
        };

        const VALUE: i8 = convert(-128.75);
        const CORRECT: bool = VALUE == std.numeric.I8_MIN && queried_convert(-128.75) == VALUE;

        public func runtime(pos value: r64) -> i8
            requires(value > -129.0 && value < 128.0)
        {
            let selected: Narrow = std.numeric.truncate_to<i8, r64>;

            return selected(value);
        }
    "#;

    let provider = standard_library_compilation(NUMERIC_SOURCES);
    let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source]));
    let imported = execution_consumer(&provider, source);

    for compilation in [&local, &imported] {
        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        assert_eq!(
            source_constant_value(compilation, "CORRECT").kind(),
            &ConstantValueKind::Boolean(true)
        );

        assert!(
            compilation
                .codegen_instance_count_for_test(|key| matches!(key, bray_ir::MirUnitKey::CompilerProvidedCallable(_)))
                .expect("fixture `codegen_instance_count_for_test` call must succeed")
                > 0
        );
    }
}

#[test]
fn numeric_truncation_keeps_unproved_real_domains_out_of_predicates() {
    let provider = standard_library_compilation(NUMERIC_SOURCES);

    let source = r#"
        module app;

        using std.numeric;

        predicate invalid(value: r64) = std.numeric.truncate_to<i8>(value) >= 0;
    "#;

    let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source]));
    let imported = execution_consumer(&provider, source);

    for compilation in [&local, &imported] {
        assert!(
            compilation.check_diagnostics().has_errors(),
            "unproved real conversion must be rejected"
        );
    }
}

#[test]
fn integer_truncation_has_no_runtime_requirement_helper_before_llvm() {
    let source = r#"
        module app;

        using std.numeric;

        public func narrow(pos value: u128) -> u8
        {
            return std.numeric.truncate_to<u8>(value);
        }
    "#;

    let provider = standard_library_compilation(NUMERIC_SOURCES);
    let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source]));
    let imported = execution_consumer(&provider, source);

    for compilation in [&local, &imported] {
        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        assert_eq!(
            compilation
                .codegen_instance_count_for_test(|key| matches!(key, bray_ir::MirUnitKey::Predicate(_)))
                .expect("fixture `codegen_instance_count_for_test` call must succeed"),
            0
        );
    }
}

#[test]
fn numeric_truncation_composes_with_open_generic_contracts() {
    let source = r#"
        module app;

        using std.numeric;

        func convert<Target, Source>(pos source: Source) -> Target
            with(Source: Copyable, std.numeric.supports_truncation<Target, Source>())
            requires(std.numeric.in_truncation_domain<Target, Source>(source))
        {
            return std.numeric.truncate_to<Target>(source);
        }

        func checked_convert<Target, Source>(pos source: Source) -> Target
            with(Target: Copyable, Source: Copyable, std.numeric.supports_truncation<Target, Source>())
            requires(std.numeric.in_truncation_domain<Target, Source>(source))
        {
            return std.numeric.truncate_to<Target>(source);
        }

        func indirect<Target, Source>(pos source: Source) -> Target
            with(Source: Copyable, std.numeric.supports_truncation<Target, Source>())
            requires(std.numeric.in_truncation_domain<Target, Source>(source))
        {
            let selected: const func(pos source: Source) -> Target
                requires(std.numeric.in_truncation_domain<Target, Source>(source)) =
                std.numeric.truncate_to<Target, Source>;

            return selected(source);
        }

        public func indirect_real(pos value: r64) -> i8
            requires(value > -129.0 && value < 128.0)
        {
            return indirect<i8, r64>(value);
        }

        public func checked_real(pos value: r64) -> i8
            requires(value > -129.0 && value < 128.0)
        {
            return checked_convert<i8, r64>(value);
        }

        public func runtime_integer(pos value: u16) -> u8
        {
            return convert<u8, u16>(value);
        }

        public func runtime_real(pos value: r64) -> i8
            requires(value > -129.0 && value < 128.0)
        {
            return convert<i8, r64>(value);
        }
    "#;

    let provider = standard_library_compilation(NUMERIC_SOURCES);
    let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source]));
    let imported = execution_consumer(&provider, source);

    for compilation in [&local, &imported] {
        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        assert!(
            compilation
                .codegen_instance_count_for_test(|key| matches!(key, bray_ir::MirUnitKey::Bound(_)))
                .expect("fixture `codegen_instance_count_for_test` call must succeed")
                > 0
        );
    }
}

#[test]
fn numeric_truncation_does_not_invent_a_different_generic_type_domain() {
    let source = r#"
        module app;

        using std.numeric;

        func invalid<Target, Source, Other>(pos source: Source) -> Other
            with(Target: Copyable, Source: Copyable, std.numeric.supports_truncation<Target, Source>())
        {
            return std.numeric.truncate_to<Other>(source);
        }
    "#;

    let provider = standard_library_compilation(NUMERIC_SOURCES);
    let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source]));
    let imported = execution_consumer(&provider, source);

    for compilation in [&local, &imported] {
        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::CheckingNoApplicableCandidate,
        );
    }
}

#[test]
fn numeric_truncation_static_queries_use_type_premises_without_assuming_their_own_predicate() {
    for (premise, valid) in [("T: Copyable,", true), ("", false)] {
        let source = format!(
            r#"
            module app;

            const func supported<T>() -> bool
                with(T: Copyable)
            {{
                return true;
            }}

            func constrained<T>()
                with({premise} supported<T>())
            {{
            }}
        "#
        );

        let compilation = crate::test_support::compilation(&source);

        bray_testing::assert_error_free(compilation.check_diagnostics(), valid, &source);
    }
}

#[test]
fn numeric_truncation_respects_optional_target_formats() {
    let provider = standard_library_compilation(NUMERIC_SOURCES);

    for source_type in ["r16", "r128"] {
        let source = format!(
            r#"
            module app;

            using std.numeric;

            func unavailable(pos value: {source_type}) -> i32
            {{
                return std.numeric.truncate_to<i32>(value);
            }}
        "#
        );

        let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source.as_str()]));

        let imported = execution_consumer(&provider, &source);

        for compilation in [&local, &imported] {
            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                DiagnosticKind::CheckingTargetRepresentationUnavailable,
            );
        }
    }
}

#[test]
fn numeric_truncation_callable_values_cannot_erase_the_input_domain() {
    let source = r#"
        module app;

        using std.numeric;

        callable Erased = const func(pos source: r64) -> i8;

        func invalid()
        {
            let selected: Erased = std.numeric.truncate_to<i8, r64>;
        }
    "#;

    let provider = standard_library_compilation(NUMERIC_SOURCES);
    let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source]));
    let imported = execution_consumer(&provider, source);

    for compilation in [&local, &imported] {
        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::CheckingIncompatibleExpressionType,
        );
    }
}

#[test]
fn numeric_truncation_query_values_keep_their_static_domains() {
    let provider = standard_library_compilation(NUMERIC_SOURCES);

    for (source_type, valid) in [("r64", true), ("bool", false)] {
        let source = format!(
            r#"
            module app;

            using std.numeric;

            public func query(pos value: {source_type}) -> bool
            {{
                let selected: const func(pos source: {source_type}) -> bool =
                    std.numeric.in_truncation_domain<i8, {source_type}>;

                return selected(value);
            }}

            public func supported() -> bool
            {{
                let selected: const func() -> bool = std.numeric.supports_truncation<i8, {source_type}>;

                return selected();
            }}
        "#
        );

        let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source.as_str()]));

        let imported = execution_consumer(&provider, &source);

        for compilation in [&local, &imported] {
            if valid {
                assert!(
                    !compilation.check_diagnostics().has_errors(),
                    "{:#?}",
                    compilation.check_diagnostics()
                );

                assert!(
                    compilation
                        .codegen_instance_count_for_test(|key| matches!(
                            key,
                            bray_ir::MirUnitKey::CompilerProvidedCallable(_)
                        ))
                        .expect("fixture `codegen_instance_count_for_test` call must succeed")
                        >= 2
                );
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    compilation.check_diagnostics(),
                    DiagnosticKind::CheckingStaticConstraintUnsatisfied,
                );
            }
        }
    }
}

#[test]
fn numeric_truncation_unsupported_support_queries_are_false_without_runtime_helpers() {
    let source = r#"
        module app;

        using std.numeric;

        const SUPPORTED: bool = std.numeric.supports_truncation<i8, bool>();

        public func supported() -> bool
        {
            return std.numeric.supports_truncation<i8, bool>();
        }
    "#;

    let provider = standard_library_compilation(NUMERIC_SOURCES);
    let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source]));
    let imported = execution_consumer(&provider, source);

    for compilation in [&local, &imported] {
        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        assert_eq!(
            source_constant_value(compilation, "SUPPORTED").kind(),
            &ConstantValueKind::Boolean(false)
        );

        assert_eq!(
            compilation
                .codegen_instance_count_for_test(|key| matches!(
                    key,
                    bray_ir::MirUnitKey::CompilerProvidedCallable(_) | bray_ir::MirUnitKey::Predicate(_)
                ))
                .expect("fixture `codegen_instance_count_for_test` call must succeed"),
            0
        );
    }
}

#[test]
fn numeric_truncation_inherits_predicates_through_type_equalities() {
    let source = r#"
        module app;

        using std.numeric;

        struct Holder<T, U>
        {
            value: U;
        }

        impl Holder<T, U>
            with (U: Copyable, std.numeric.supports_truncation<usize, T>())
        {
            consume func convert() -> usize
                with (T == U)
                requires(std.numeric.in_truncation_domain<usize, U>(self.value))
            {
                return std.numeric.truncate_to<usize>(self.value);
            }
        }

        public func converted(pos input: u8) -> usize
        {
            let value: Holder<u8, u8> = { value = input };
            return value.convert();
        }
    "#;

    let provider = standard_library_compilation(NUMERIC_SOURCES);
    let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source]));
    let imported = execution_consumer(&provider, source);

    for compilation in [&local, &imported] {
        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        assert!(
            compilation
                .codegen_instance_count_for_test(|key| matches!(key, bray_ir::MirUnitKey::Bound(_)))
                .expect("fixture `codegen_instance_count_for_test` call must succeed")
                > 0
        );
    }
}

#[test]
fn integer_truncation_keeps_a_value_that_fits_the_target() {
    let source = r#"
        module app;

        using std.numeric;

        public func doubled(pos length: i32) -> u64
            ensures(result <= 4294967294)
            executes(total)
        {
            if length < 0
            {
                return 0;
            }

            return std.numeric.truncate_to<u64>(length) * 2;
        }
    "#;

    let compilation = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source]));

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn the_integer_query_holds_only_for_integer_types() {
    let provider = standard_library_compilation(NUMERIC_SOURCES);

    for (ty, integer) in [
        ("u8", true),
        ("i128", true),
        ("usize", true),
        ("isize", true),
        ("bool", false),
        ("r64", false),
        ("char", false),
        ("[u8; 1]", false),
    ] {
        let source = format!(
            r#"
            module app;

            using std.numeric;

            const INTEGER: bool = std.numeric.integer<{ty}>();
        "#
        );

        let local = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source.as_str()]));
        let imported = execution_consumer(&provider, &source);

        for compilation in [&local, &imported] {
            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{ty}: {:#?}",
                compilation.check_diagnostics()
            );

            assert_eq!(
                source_constant_value(compilation, "INTEGER").kind(),
                &ConstantValueKind::Boolean(integer),
                "{ty}"
            );
        }
    }
}

#[test]
fn an_integer_policy_with_another_type_says_that_it_takes_integer_types() {
    for (ty, result, call) in [
        ("bool", "bool?", "std.numeric.checked_add(left, right)"),
        ("r64", "r64", "std.numeric.wrapping_multiply(left, right)"),
        ("char", "char", "std.numeric.saturating_subtract<char>(left, right)"),
    ] {
        let source = format!(
            r#"
            module app;

            using std.numeric;

            func invalid(pos left: {ty}, pos right: {ty}) -> {result}
            {{
                return {call};
            }}
        "#
        );

        let compilation = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source.as_str()]));

        let notes = compilation
            .check_diagnostics()
            .by_kind(DiagnosticKind::CheckingNoApplicableCandidate)
            .map(|diagnostic| diagnostic.notes().iter().map(|note| note.kind()).collect::<Vec<_>>())
            .collect::<Vec<_>>();

        assert_eq!(
            notes,
            [vec![
                bray_diagnostics::DiagnosticNoteKind::IntegerPolicyNeedsIntegerType
            ]],
            "{call}: {:#?}",
            compilation.check_diagnostics()
        );
    }
}

#[test]
fn integer_policies_have_a_compiler_provided_body_for_each_integer_type() {
    let operations = [
        ("wrapping_add", ""),
        ("wrapping_subtract", ""),
        ("wrapping_multiply", ""),
        ("saturating_add", ""),
        ("saturating_subtract", ""),
        ("saturating_multiply", ""),
        ("checked_add", "?"),
        ("checked_subtract", "?"),
        ("checked_multiply", "?"),
        ("checked_divide", "?"),
        ("checked_remainder", "?"),
        ("checked_shift_left", "?"),
        ("checked_shift_right", "?"),
    ];

    let types = ["u8", "i32", "u128", "i128", "isize"];

    let functions = types
        .iter()
        .flat_map(|ty| {
            operations.iter().map(move |(operation, nullable)| {
                format!(
                    "
            public func {operation}_{ty}(pos left: {ty}, pos right: {ty}) -> {ty}{nullable}
            {{
                return std.numeric.{operation}(left, right);
            }}
        "
                )
            })
        })
        .collect::<String>();

    // A generic caller can rely on the condition that it requires in turn.
    let source = format!(
        r#"
        module app;

        using std.numeric;

        public func either<T>(pos left: T, pos right: T) -> T?
            with(std.numeric.integer<T>())
        {{
            return std.numeric.checked_add(left, right);
        }}

        public func generic_caller(pos left: u16, pos right: u16) -> u16?
        {{
            return either(left, right);
        }}
        {functions}
    "#
    );

    let compilation = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source.as_str()]));

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    // One body for each operation and type, and one for the generic caller's `u16`. Every body is valid MIR.
    assert_eq!(
        compilation
            .codegen_instance_count_for_test(|key| matches!(key, bray_ir::MirUnitKey::CompilerProvidedCallable(_)))
            .expect("the program must reach code generation"),
        operations.len() * types.len() + 1
    );
}

#[test]
fn checked_integer_conversion_is_built_in() {
    let pairs = [
        ("i32", "u8"),
        ("u8", "i8"),
        ("u128", "i128"),
        ("i128", "u128"),
        ("isize", "u16"),
        ("u64", "u64"),
    ];

    let functions = pairs
        .iter()
        .map(|(source, target)| {
            format!(
                "
            public func {source}_to_{target}(pos value: {source}) -> Result<{target}, ConversionError>
            {{
                return std.convert<{target}>(value);
            }}
        "
            )
        })
        .collect::<String>();

    let source = format!("module app;\nusing std.convert;\n{functions}");

    let compilation = standard_library_compilation(NUMERIC_SOURCES.into_iter().chain([source.as_str()]));

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let graph = compilation
        .codegen_graph_for_test()
        .expect("the program must reach code generation");

    let bodies = graph
        .instances()
        .iter()
        .filter(|instance| matches!(instance.key().template(), bray_ir::MirUnitKey::CompilerProvidedCallable(_)))
        .collect::<Vec<_>>();

    // One body for each pair of types, and each body is valid MIR.
    assert_eq!(bodies.len(), pairs.len());

    for body in &bodies {
        assert_eq!(body.mir().validate(), Ok(()));
    }

    // The value is compared with the limits of the target type, so a value that wraps into range is still rejected.
    let limits = |instance: &&bray_codegen::CodegenInstance| -> Vec<String> {
        instance
            .mir()
            .operations()
            .iter()
            .filter_map(|operation| match operation.kind() {
                bray_ir::MirOperationKind::Binary {
                    operator: bray_ir::MirBinaryOperator::LessThan | bray_ir::MirBinaryOperator::GreaterThan,
                    right: bray_ir::MirOperand::Constant { value, .. },
                    ..
                } => Some(compilation_integer(&compilation, *value)),
                _ => None,
            })
            .collect()
    };

    let all_limits = bodies.iter().map(limits).collect::<Vec<_>>();

    for expected in [
        vec![0_i128.to_string(), u8::MAX.to_string()],
        vec![i8::MIN.to_string(), i8::MAX.to_string()],
        vec![i128::MIN.to_string(), i128::MAX.to_string()],
        vec![0_i128.to_string(), u128::MAX.to_string()],
    ] {
        assert!(all_limits.contains(&expected), "{expected:?} in {all_limits:?}");
    }
}

/// Returns the decimal digits of an integer constant.
fn compilation_integer(compilation: &crate::Compilation, value: bray_symbols::ConstantValueId) -> String {
    let values = compilation.semantic_value_store().expect("the program has semantic values");

    let ConstantValueKind::Integer(integer) = values.constant_value_data(value).kind() else {
        panic!("a conversion limit is an integer");
    };

    let magnitude = integer
        .magnitude()
        .iter()
        .fold(0_u128, |magnitude, byte| (magnitude << 8) | u128::from(*byte));

    match integer.sign() {
        bray_symbols::IntegerSign::Negative => format!("-{magnitude}"),
        bray_symbols::IntegerSign::NonNegative => magnitude.to_string(),
    }
}
