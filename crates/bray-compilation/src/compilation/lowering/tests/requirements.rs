use bray_ir::{MirCallTarget, MirOperationKind, MirTerminatorKind};

use crate::test_support::{compilation, source_function_body_key, source_trait_callable_fulfillment_body_key};

use super::support::lowered_mir;

#[test]
fn unproved_asserted_requirements_execute_before_declared_calls() {
    for (callee, invocation, capabilities) in [
        (
            r#"
            func selected(pos value: i32)
                requires(assert(value > 0), assert(value < 100))
                executes(total)
            {
            }
        "#,
            "selected(input);",
            "",
        ),
        (
            r#"
            @link(name = "native")
            @symbol(name = "selected")
            @abi(c)
            extern trusted func selected(pos value: i32)
                requires(assert(value > 0), assert(value < 100))
                uses(foreign_call);
        "#,
            "trusted selected(input);",
            "uses(foreign_call)",
        ),
    ] {
        let source = format!(
            r#"
                trusted module app;

                {callee}

                trusted func caller(pos input: i32)
                    {capabilities}
                {{
                    {invocation}
                }}
            "#
        );

        let options = crate::CompilationOptions::new(
            crate::WorkerBudget::default(),
            bray_symbols::ProductKind::Library,
            crate::SelectedTarget::baseline(),
        )
        .with_native_link_inputs([bray_symbols::NativeLinkRequirement::new(
            bray_base::NonEmptySharedStr::try_new("native").expect("fixture non empty shared str must be valid"),
            bray_symbols::NativeLinkKind::Dynamic,
        )]);

        let compilation = crate::Compilation::load(crate::CompilationRequest::with_options(
            bray_symbols::PackageIdentity::try_new("example.package").expect("fixture package identity must be valid"),
            vec![crate::test_support::source_input(&source, 0)],
            options,
        ));

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        let result = crate::test_support::source_function_lowering(&compilation, "caller");

        assert!(!result.diagnostics().has_errors(), "{:#?}", result.diagnostics());

        let mir = lowered_mir(&result);

        assert_runtime_requirements_guard_invocation(mir, 2..=2, |target| {
            matches!(target, MirCallTarget::Direct(_) | MirCallTarget::Indirect { .. })
        });
    }
}

#[test]
fn a_member_that_ends_values_keeps_the_mark_of_its_entry_check() {
    for body in ["return value;", "let held = box(value); return value;"] {
        let source = format!(
            "module application;
            trait Source {{ func read(pos value: i32) -> i32; }}
            impl NumberSource = i32(Source)
            {{
                func read(pos value: i32) -> i32
                    requires(assert(value < 3))
                {{ {body} }}
            }}"
        );

        let compilation = compilation(&source);
        let key = source_trait_callable_fulfillment_body_key(&compilation, "read");
        let lowered = compilation.lowered_unit(key).expect("the member must lower");
        let mir = lowered_mir(&lowered);

        assert_eq!(mir.entry_checks().len(), 1, "{body}: {mir:#?}");

        let direct = bray_lowering::enter_directly(mir.clone()).expect("the direct entry must fit");

        assert!(direct.blocks().len() < mir.blocks().len(), "{body}: {direct:#?}");
    }
}

#[test]
fn unproven_ordinary_requirements_are_rejected() {
    let source = r#"
        module app;

        func positive(pos value: i32) -> i32
            requires(value > 0)
        {
            return value;
        }

        func caller(pos input: i32) -> i32
        {
            let checked = positive(input);

            return checked;
        }
    "#;

    let compilation = compilation(source);
    let diagnostics = compilation.check_diagnostics();

    bray_testing::assert_goal_state_diagnostic_kind(
        diagnostics,
        bray_diagnostics::DiagnosticKind::CheckingRequirementNotProven,
    );

    let [failure] = diagnostics
        .by_kind(bray_diagnostics::DiagnosticKind::CheckingRequirementNotProven)
        .collect::<Vec<_>>()[..]
    else {
        panic!("only the call is rejected: {diagnostics:#?}");
    };

    let span = failure.primary_span().expect("the failure names the call");

    assert!(
        crate::test_support::diagnostic_at_call(&compilation, failure, span.source_id(), source, "positive(input)"),
        "{failure:#?}"
    );

    let rendered = bray_messages::DiagnosticRenderer::english().render(failure);

    let labels = rendered.labels().iter().map(|label| label.message()).collect::<Vec<_>>();

    let notes = rendered.notes().iter().map(|note| note.message()).collect::<Vec<_>>();

    let [origin] = rendered.related_locations() else {
        panic!("the failure points at the declaration of the requirement: {failure:#?}");
    };

    let declaration = source.find("func positive").expect("the fixture declares the callee");

    assert_eq!(rendered.message(), "cannot establish call requirement `(input > 0)`");

    assert_eq!(
        labels,
        [
            "the required condition is not established here",
            "requirement of 'positive'"
        ]
    );

    assert_eq!(
        notes,
        [
            "establish the condition first, for example with a branch or an assertion, or require it in the enclosing declaration"
        ]
    );

    assert_eq!(origin.message(), "requirement introduced here");

    assert_eq!(
        u32::from(compilation.text_span(origin.span()).start()),
        u32::try_from(declaration).expect("the fixture is small"),
        "{failure:#?}"
    );
}

#[test]
fn an_assertion_establishes_an_ordinary_requirement() {
    for (statement, accepted) in [("", false), ("assert(input > 0);", true)] {
        let source = format!(
            r#"
            module app;

            func positive(pos value: i32) -> i32
                requires(value > 0)
            {{
                return value;
            }}

            func caller(pos input: i32) -> i32
            {{
                {statement}
                let checked = positive(input);

                return checked;
            }}
        "#
        );

        let compilation = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation.check_diagnostics(),
            (!accepted).then_some(bray_diagnostics::DiagnosticKind::CheckingRequirementNotProven),
            &source,
        );

        if accepted {
            assert!(!caller_emits_runtime_predicates(&compilation));
        }
    }
}

#[test]
fn an_assertion_with_a_negative_literal_establishes_an_ordinary_requirement() {
    for (ty, bound) in [("i8", "-128"), ("i32", "-5"), ("r64", "-1.5")] {
        let source = format!(
            r#"
            module app;

            func above(pos value: {ty})
                requires(value > {bound}) {{}}

            func caller(pos input: {ty})
            {{
                assert(input > {bound});
                above(input);
            }}
        "#
        );

        let compilation = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_outcome(compilation.check_diagnostics(), None, &source);
    }
}

#[test]
fn established_requirements_do_not_emit_runtime_predicates() {
    let compilation = compilation(
        r#"
        module app;

        func selected(pos value: i32)
            requires(value > 0) {}

        func caller(pos input: i32)
            requires(input > 0)
        {
            selected(input);
        }
    "#,
    );

    assert!(!caller_emits_runtime_predicates(&compilation));
}

#[test]
fn constant_bodies_do_not_check_established_assertions() {
    // A constant body must establish even an asserted requirement, so it never checks one.
    for (modifier, established, checked) in [
        ("const ", "input > 0", false),
        ("", "input > 0", false),
        ("", "input >= 0", true),
    ] {
        let compilation = compilation(&format!(
            r#"
            module app;

            const func selected(pos value: i32) -> i32
                requires(assert(value > 0))
            {{
                return value;
            }}

            {modifier}func caller(pos input: i32) -> i32
                requires({established})
            {{
                return selected(input);
            }}
        "#
        ));

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        assert_eq!(
            caller_emits_runtime_predicates(&compilation),
            checked,
            "{modifier}{established}"
        );
    }
}

#[test]
fn a_fact_from_one_branch_establishes_requirements_where_a_later_condition_selects_that_branch() {
    for (call, accepted) in [
        ("if flag { bounded(limit); }", true),
        ("bounded(limit);", false),
    ] {
        let source = format!(
            r#"
            module app;

            func bounded(pos limit: i32)
                requires(limit < 10) {{}}

            func caller(pos flag: bool, pos limit: i32)
            {{
                if flag {{ assert(limit < 10); }}

                {call}
            }}
        "#
        );

        expect_proof(&source, accepted);
    }
}

#[test]
fn ordinary_parts_of_trusted_requirements_establish_requirements() {
    let compilation = compilation(
        r#"
        trusted module app;

        trusted predicate marked(value: u32);

        func small(pos value: u32)
            requires(value < 6) {}

        trusted func caller(pos input: u32)
            requires(input < 4 || input == 4 && trusted marked(value = input))
        {
            small(input);
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    assert!(!caller_emits_runtime_predicates(&compilation));
}

#[test]
fn a_fact_from_one_arm_of_three_needs_both_other_arms_ruled_out_in_any_arm_order() {
    let orders = [
        ["A", "B", "C"],
        ["A", "C", "B"],
        ["B", "A", "C"],
        ["B", "C", "A"],
        ["C", "A", "B"],
        ["C", "B", "A"],
    ];

    for order in orders {
        for asserted in ["A", "B", "C"] {
            let arms = order
                .map(|arm| {
                    if arm == asserted {
                        format!("case .{arm} {{ assert(limit < 10); }}")
                    } else {
                        format!("case .{arm} {{}}")
                    }
                })
                .join(" ");

            let other = order
                .into_iter()
                .find(|arm| *arm != asserted)
                .expect("three arms have another arm");

            // Ruling out both other arms establishes the fact. Ruling out only one of them doesn't.
            for (condition, accepted) in [
                (format!("pick matches .{asserted}"), true),
                (format!("!(pick matches .{other})"), false),
            ] {
                let source = format!(
                    r#"
                    module app;

                    union Pick {{ A; B; C; }}

                    func bounded(pos limit: i32)
                        requires(limit < 10) {{}}

                    func caller(pos pick: &Pick, pos limit: i32)
                    {{
                        match pick {{ {arms} }}

                        if {condition} {{ bounded(limit); }}
                    }}
                "#
                );

                expect_proof(&source, accepted);
            }
        }
    }
}

#[test]
fn an_arm_with_its_own_merge_can_be_ruled_out_in_any_arm_order() {
    let orders = [
        ["A", "B", "C"],
        ["A", "C", "B"],
        ["B", "A", "C"],
        ["B", "C", "A"],
        ["C", "A", "B"],
        ["C", "B", "A"],
    ];

    for order in orders {
        let arms = order
            .map(|arm| match arm {
                "A" => "case .A { assert(limit < 10); }",
                "B" => "case .B {}",
                _ => "case .C { if flag { assert(first < 0); } else { assert(second < 0); } }",
            })
            .join(" ");

        // The third arm is ruled out only when neither of its own branches can have run.
        for (condition, accepted) in [
            ("!(pick matches .B) && first >= 0 && second >= 0", true),
            ("!(pick matches .B) && first >= 0", false),
        ] {
            let source = format!(
                r#"
                module app;

                union Pick {{ A; B; C; }}

                func bounded(pos limit: i32)
                    requires(limit < 10) {{}}

                func caller(pos pick: &Pick, pos flag: bool, pos first: i32, pos second: i32, pos limit: i32)
                {{
                    match pick {{ {arms} }}

                    if {condition} {{ bounded(limit); }}
                }}
            "#
            );

            expect_proof(&source, accepted);
        }
    }
}

#[test]
fn a_merged_variable_equals_its_value_on_each_alternative() {
    // `picked` holds `limit` on one alternative and `0` on the other, so a later `limit < 10` establishes
    // `picked < 10`.
    for (call, accepted) in [
        ("if limit < 10 { bounded(picked); }", true),
        ("bounded(picked);", false),
    ] {
        let source = format!(
            r#"
            module app;

            func bounded(pos picked: u32)
                requires(picked < 10) {{}}

            func caller(pos flag: bool, pos limit: u32)
            {{
                let mut picked: u32 = 0;

                if flag {{ picked = limit; }}

                {call}
            }}
        "#
        );

        expect_proof(&source, accepted);
    }
}

#[test]
fn a_converted_constant_keeps_its_value_in_a_condition() {
    // The conversion is the first operation of the condition, and nothing else in it has the constant's type.
    let compilation = compilation(
        r#"
        module app;

        const LIMIT: u32 = 4294967295;

        predicate counted(count: usize) = count > 0;

        func measure(pos length: u64) -> bool
            ensures(!result || length <= LIMIT as u64 - 1 && counted(count = length as usize + 2))
            executes(total)
        {
            return length < 100;
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

/// Checks that the requirement of the call in `source` is proven without a runtime check, or reported as unproven.
fn expect_proof(source: &str, accepted: bool) {
    let compilation = compilation(source);

    bray_testing::assert_goal_state_diagnostic_outcome(
        compilation.check_diagnostics(),
        (!accepted).then_some(bray_diagnostics::DiagnosticKind::CheckingRequirementNotProven),
        source,
    );

    if accepted {
        assert!(!caller_emits_runtime_predicates(&compilation), "{source}");
    }
}

#[test]
fn execution_requirements_remain_compile_time_obligations() {
    let compilation = compilation(
        r#"
        module app;

        func selected()
            requires(same_thread_execution()) {}

        func caller()
            requires(same_thread_execution())
        {
            selected();
        }
    "#,
    );

    assert!(!caller_emits_runtime_predicates(&compilation));
}

#[test]
fn opaque_predicate_aliases_remain_compile_time_obligations() {
    let compilation = compilation(
        r#"
        trusted module app;

        trusted predicate admitted(value: i32);
        predicate permitted(value: i32) = admitted(value);

        trusted func issue(pos value: i32) -> i32
            ensures(trusted admitted(result))
        {
            return value;
        }

        trusted func selected(pos value: i32)
            requires(permitted(value)) {}

        func caller(pos value: i32)
        {
            let admitted_value = issue(value);
            trusted selected(admitted_value);
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    assert!(!caller_emits_runtime_predicates(&compilation));
}

#[test]
fn represented_indirect_requirements_execute_before_invocation() {
    let compilation = compilation(
        r#"
        module app;

        callable Action = func(pos value: i32)
            requires(assert(value > 0));

        func caller(pos action: Action, pos input: i32)
        {
            action(input);
        }
    "#,
    );

    let result = crate::test_support::source_function_lowering(&compilation, "caller");

    assert!(!result.diagnostics().has_errors(), "{:#?}", result.diagnostics());

    let mir = lowered_mir(&result);

    assert_runtime_requirements_guard_invocation(mir, 1..=1, |target| matches!(target, MirCallTarget::Indirect { .. }));
}

#[test]
fn asserted_requirements_check_with_their_message() {
    // Each message is the literal, or the condition as diagnostics show it.
    for (requirement, message) in [
        (r#"assert(value > 0, "positive")"#, "positive"),
        ("assert(value >\n                0)", "(value > 0)"),
        ("assert(value  >  0, none)", "(value > 0)"),
        (
            "assert(all({ each item in 0..value { yield item < value; } }))",
            "all({ each index in 0..value { yield index < value; } })",
        ),
    ] {
        let source = format!(
            r#"
            module app;

            func selected(pos value: i32)
                requires({requirement}) {{}}

            func caller(pos input: i32)
            {{
                selected(input);
            }}
        "#
        );

        let compilation = checked(&source);
        let result = lowered_function(&compilation, "caller");
        let mir = lowered_mir(&result);

        assert_runtime_requirements_guard_invocation(mir, 1..=1, |target| matches!(target, MirCallTarget::Direct(_)));
        assert_eq!(reported_messages(&compilation, mir), [message]);
    }
}

#[test]
fn asserted_requirements_without_a_portable_condition_report_a_plain_assertion() {
    // The generator of the second condition does more than yield, so the condition has no portable form.
    let compilation = checked(
        r#"
        module app;

        func selected(pos count: i32)
            requires(
                assert(count > 0),
                assert(
                    all(
                        {
                            each item in 0..count
                            {
                                let limit = count;

                                yield item < limit;
                            }
                        }
                    )
                )
            )
        {
        }

        func caller(pos input: i32)
        {
            selected(input);
        }
    "#,
    );

    let result = lowered_function(&compilation, "caller");
    let mir = lowered_mir(&result);

    assert_runtime_requirements_guard_invocation(mir, 2..=2, |target| matches!(target, MirCallTarget::Direct(_)));
    assert_eq!(reported_messages(&compilation, mir), ["(count > 0)"]);

    let plain = mir
        .operations()
        .iter()
        .filter(|operation| {
            matches!(
                operation.kind(),
                MirOperationKind::PanicReport(bray_ir::MirPanicCause::Assertion(None))
            )
        })
        .count();

    assert_eq!(plain, 1);
}

#[test]
fn calls_follow_the_assertions_of_their_callable_type() {
    let compilation = checked(
        r#"
        module app;

        callable Asserted = func(pos value: i32)
            requires(assert(value > 0, "typed"));

        callable Plain = func(pos value: i32)
            requires(value > 0);

        callable Unlabeled = func(pos value: i32)
            requires(assert(value > 0));

        func plain(pos value: i32)
            requires(value > 0) {}

        func asserted(pos value: i32)
            requires(assert(value > 0, "declared")) {}

        func caller(pos first_input: i32, pos second_input: i32, pos third_input: i32)
            requires(second_input > 0)
        {
            let first: Asserted = plain;
            let second: Plain = asserted;
            let third: Unlabeled = plain;

            first(first_input);
            second(second_input);
            third(third_input);
        }
    "#,
    );

    let result = lowered_function(&compilation, "caller");
    let mir = lowered_mir(&result);

    assert_runtime_requirements_guard_invocation(mir, 2..=2, |target| matches!(target, MirCallTarget::Indirect { .. }));
    assert_eq!(reported_messages(&compilation, mir), ["typed", "(value > 0)"]);
}

/// Returns the constant messages of the assertion reports in `mir`.
fn reported_messages(compilation: &crate::Compilation, mir: &bray_ir::MirUnit) -> Vec<String> {
    let values = compilation.semantic_value_store().expect("compilation retains its value store");

    mir.operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            MirOperationKind::PanicReport(bray_ir::MirPanicCause::Assertion(Some(bray_ir::MirOperand::Constant {
                value,
                ..
            }))) => match values.constant_value_data(*value).kind() {
                bray_symbols::ConstantValueKind::String(message) => Some(message.to_string()),
                kind => panic!("an assertion message is a string: {kind:?}"),
            },
            _ => None,
        })
        .collect()
}

#[test]
fn proven_asserted_requirements_emit_no_check() {
    let compilation = checked(
        r#"
        module app;

        func selected(pos value: i32)
            requires(assert(value > 0, "positive")) {}

        func caller(pos input: i32)
            requires(input > 0)
        {
            selected(input);
        }
    "#,
    );

    assert!(!caller_emits_runtime_predicates(&compilation));
}

#[test]
fn an_asserted_check_after_assembly_that_gets_a_pointer_to_the_value_stays() {
    let compilation = checked(
        r#"
        trusted module app;

        using core.target;
        using core.memory;

        trusted func changed()
            uses(device_memory, intrinsic, raw_memory, unchecked_alias, unchecked_init)
        {
            let mut value: u8 = 11;
            let pointer = core.memory.address_of_mut<u8>(&mut value);

            trusted core.target.assembly<(DataPointer<u8>,), unit>(
                template = "",
                constraints = "m",
                clobbers = "memory",
                features = "",
                options = 0,
                inputs = (pointer,),
            );

            assert(value == 11);
        }
    "#,
    );

    let result = crate::test_support::source_function_lowering(&compilation, "changed");

    // The assembly may write to `value` through the pointer, so the check stays for run time.
    assert!(
        lowered_mir(&result)
            .blocks()
            .iter()
            .any(|block| matches!(block.terminator().kind(), bray_ir::MirTerminatorKind::Branch { .. }))
    );
}

#[test]
fn asserted_requirements_follow_from_types_and_the_path_of_the_call() {
    for (body, proven) in [
        // The type of the argument contains no other values.
        ("limited(value);", true),
        ("if other > 3 { above(other); }", true),
        ("if other > 3 { seen(&other); }", true),
        ("above(other);", false),
        // The change happens between the branch and the call.
        ("let mut next = other; if next > 3 { next = value; above(next); }", false),
    ] {
        let source = format!(
            r#"
            module app;

            func limited(pos value: u32)
                requires(assert(value >= 0, "limited")) {{}}

            func above(pos value: u32)
                requires(assert(value > 3, "above")) {{}}

            func seen(pos value: &u32)
                requires(assert(value > 3, "seen")) {{}}

            func caller(pos value: u32, pos other: u32)
            {{
                {body}
            }}
        "#
        );

        assert_eq!(!caller_emits_runtime_predicates(&checked(&source)), proven, "{body}");
    }
}

#[test]
fn asserted_postconditions_check_each_normal_return() {
    let compilation = checked(&format!(
        r#"
        module app;

        {OPAQUE}

        func clamp(pos value: i32) -> i32
            ensures(assert(result > 0, "returned"))
        {{
            if value > 0 {{
                return value;
            }}

            return opaque(value);
        }}

        func touch(pos value: &mut i32, pos early: bool)
            ensures(assert(value > 0, "touched"))
        {{
            if early {{
                return;
            }}

            value.* = opaque(1);
        }}

        func forward(pos value: Result<i32, i32>, pos early: bool) -> Result<i32, i32>
            ensures(assert(early, "forwarded"))
        {{
            let unwrapped: i32 = try value;

            if early {{
                return Ok(unwrapped);
            }}

            return Ok(0);
        }}

        func present(pos value: i32?, pos early: bool) -> i32?
            ensures(assert(early, "present"))
        {{
            let unwrapped: i32 = value?;

            return unwrapped;
        }}

        func proven(pos value: i32) -> i32
            requires(value > 0)
            ensures(assert(result > 0, "proven"))
        {{
            return value;
        }}
    "#
    ));

    // Every normal completion checks once: explicit returns, falling through, and propagating an
    // error or an absent value out of the callable. A completion that proves the entry needs no
    // check, such as the first return of `clamp` and the early return of `forward`.
    for (name, message, checks) in [
        ("clamp", Some("returned"), [0, 1].as_slice()),
        ("touch", Some("touched"), &[1]),
        ("forward", Some("forwarded"), &[0, 1]),
        ("present", Some("present"), &[1]),
        ("proven", None, &[0]),
    ] {
        let result = lowered_function(&compilation, name);
        let mir = lowered_mir(&result);

        assert_eq!(
            predicate_calls_on_paths(mir, None),
            checks.iter().copied().collect(),
            "{name}: {mir:?}"
        );

        assert_eq!(
            reported_message_set(&compilation, mir),
            message.into_iter().collect::<Vec<_>>(),
            "{name}"
        );
    }
}

#[test]
fn implementations_check_the_asserted_postconditions_of_the_trait_member() {
    for (member, declared, promise, messages) in [
        ("i32 ensures(assert(result == 1, \"shape\"))", "i32", "", &["shape"][..]),
        ("i32? ensures(assert(result matches ?1, \"shape\"))", "i32?", "", &["shape"]),
        ("i32? ensures(assert(result matches ?1, \"shape\"))", "i32", "", &["shape"]),
        (
            "i32? ensures(assert(result matches ?1, \"shape\"))",
            "i32",
            "ensures(assert(result < 9, \"own\"))",
            &["own", "shape"],
        ),
    ] {
        let compilation = checked(&format!(
            r#"
            module app;

            {OPAQUE}

            trait Shape
            {{
                func sides() -> {member};
            }}

            struct Line
            {{
            }}

            impl Line(Shape)
            {{
                func sides() -> {declared}
                    {promise}
                {{
                    return opaque(0);
                }}
            }}
        "#
        ));

        let result = compilation
            .lowered_unit(source_trait_callable_fulfillment_body_key(&compilation, "sides"))
            .unwrap_or_else(|error| panic!("the member must lower: {error:?}"));

        let mir = lowered_mir(&result);

        assert_eq!(reported_message_set(&compilation, mir), messages, "{mir:?}");
        assert_eq!(predicate_calls_on_paths(mir, None).last(), Some(&messages.len()), "{mir:?}");
    }
}

#[test]
fn asserted_postconditions_check_after_with_exits() {
    let compilation = checked(
        r#"
        module app;

        struct Lock
        {
            mut held: bool;

            mut enter() -> &mut Lock { return &mut self; }

            exit(pos lease: &mut Lock) { lease.held = false; }
        }

        func hold(pos lock: &mut Lock)
            ensures(assert(lock.held, "held"))
        {
            lock.held = true;

            with guard = lock
            {
                return;
            }
        }
    "#,
    );

    let result = lowered_function(&compilation, "hold");
    let mir = lowered_mir(&result);

    let block = |matches: &dyn Fn(&MirCallTarget) -> bool| {
        mir.blocks_with_ids()
            .find(|(_, block)| {
                block.operations().iter().any(|id| {
                    matches!(
                        mir.operation(*id).expect("MIR block retains its operations").kind(),
                        MirOperationKind::Call(call) if matches(call.target())
                    )
                })
            })
            .map(|(id, _)| id)
            .expect("the body calls the exit and checks the postcondition")
    };

    let exit = block(&|target| {
        matches!(target, MirCallTarget::Direct(reference)
        if matches!(reference.instance().definition().callable_symbol(), bray_symbols::CallableSymbolId::ScopeExit(_)))
    });

    let check = block(&|target| matches!(target, MirCallTarget::Predicate(_)));

    // The exit runs first and can clear the flag, so the check observes its effect.
    assert!(
        bray_ir::reachable_blocks(mir, [exit], &Default::default()).contains(&check),
        "{mir:?}"
    );

    assert!(
        !bray_ir::reachable_blocks(mir, [check], &Default::default()).contains(&exit),
        "{mir:?}"
    );

    assert_eq!(reported_messages(&compilation, mir), ["held"]);
}

#[test]
fn asserted_postconditions_check_after_body_locals_are_destroyed() {
    for body in ["return;", ""] {
        let source = format!(
            r#"
            module app;

            struct Lock
            {{
                mut held: bool;
            }}

            struct Release
            {{
                lock: &mut Lock;

                destruct() {{ self.lock.held = false; }}
            }}

            func hold(pos lock: &mut Lock)
                ensures(assert(lock.held, "held"))
            {{
                lock.held = true;

                let release = Release {{ lock = lock }};

                {body}
            }}
        "#
        );

        let compilation = checked(&source);
        let result = lowered_function(&compilation, "hold");
        let mir = lowered_mir(&result);

        let blocks = |matches: &dyn Fn(&MirOperationKind) -> bool| {
            mir.blocks_with_ids()
                .filter(|(_, block)| {
                    block
                        .operations()
                        .iter()
                        .any(|id| matches(mir.operation(*id).expect("MIR block retains its operations").kind()))
                })
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
        };

        // The only parameter is a borrow, so each destruction belongs to the local.
        let destroys =
            blocks(&|kind| matches!(kind, MirOperationKind::Destroy { .. } | MirOperationKind::Cleanup { .. }));

        let [check] = blocks(&|kind| {
            matches!(kind, MirOperationKind::Call(call)
            if matches!(call.target(), MirCallTarget::Predicate(_)))
        })[..] else {
            panic!("the body checks its postcondition once: {mir:?}");
        };

        // The local's destructor runs first and clears the flag, and a failed check doesn't
        // destroy the local again.
        assert!(!destroys.is_empty(), "{body}: {mir:?}");

        assert!(
            bray_ir::reachable_blocks(mir, destroys.iter().copied(), &Default::default()).contains(&check),
            "{body}: {mir:?}"
        );

        assert!(
            !destroys
                .iter()
                .any(|destroy| bray_ir::reachable_blocks(mir, [check], &Default::default()).contains(destroy)),
            "{body}: {mir:?}"
        );
    }
}

#[test]
fn guarded_asserted_postconditions_evaluate_their_guard_once_at_entry() {
    let compilation = checked(&format!(
        r#"
        module app;

        {OPAQUE}

        func reset(pos value: &mut i32) -> i32
            when(value == 0) {{ ensures(assert(result == 1, "reset")) }}
        {{
            if value == 0 {{
                value.* = 1;

                return opaque(0);
            }}

            return 0;
        }}
    "#
    ));

    let result = lowered_function(&compilation, "reset");
    let mir = lowered_mir(&result);

    // The guard is evaluated once, before the body writes `value`. Each return then checks the
    // entry only where the guard held.
    let assigns = |kind: &MirOperationKind| assigns_guard_input(mir, kind);

    assert_eq!(predicate_calls_on_paths(mir, Some(&assigns)), [1].into(), "{mir:?}");
    assert_eq!(predicate_calls_on_paths(mir, None), [1, 2].into(), "{mir:?}");
    assert_eq!(reported_message_set(&compilation, mir), ["reset"]);
}

#[test]
fn asserted_postconditions_borrow_only_the_inputs_they_read() {
    let compilation = checked(&format!(
        r#"
        module app;

        {OPAQUE}

        struct Box {{ count: u32; }}

        func sink(pos item: Box) {{}}

        func spend(pos item: Box, pos value: i32) -> i32
            ensures(assert(result > value, "grown"))
        {{
            sink(item);

            return opaque(value);
        }}
    "#
    ));

    let result = lowered_function(&compilation, "spend");
    let mir = lowered_mir(&result);

    let moved = mir
        .storages_with_ids()
        .find(|(_, storage)| *storage.kind() == bray_ir::MirStorageKind::Parameter(0))
        .map(|(id, _)| id)
        .expect("`item` has its parameter storage");

    // The check borrows `value` and the result, and never the moved `item`.
    assert!(
        !mir.operations().iter().any(|operation| matches!(operation.kind(),
        MirOperationKind::Borrow { place, .. } if place.storage() == moved)),
        "{mir:?}"
    );

    assert!(
        mir.operations().iter().any(|operation| matches!(operation.kind(),
        MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::Predicate(_))
            && call.arguments().len() == 2)),
        "{mir:?}"
    );

    assert_eq!(reported_messages(&compilation, mir), ["grown"]);
}

#[test]
fn asynchronous_bodies_check_guarded_asserted_postconditions() {
    let compilation = checked(&format!(
        r#"
        module app;

        {OPAQUE}

        async func later(pos value: i32) -> i32
        {{
            return value;
        }}

        // The body clears the guard's input and suspends before each return.
        async func pick(pos mut flag: bool, pos value: i32) -> i32
            when(flag) {{ ensures(assert(result > value, "picked")) }}
        {{
            let entered = flag;

            flag = false;

            let resumed = await later(value);

            if entered {{
                return opaque(resumed);
            }}

            return 0;
        }}
    "#
    ));

    let result = lowered_function(&compilation, "pick");
    let mir = lowered_mir(&result);

    // The guard is evaluated once, before the body clears `flag`. A run that doesn't suspend then
    // checks the entry where the guard held. A resumed run reaches each return with at most the
    // check, because the frame keeps the guard's entry value.
    assert!(mir.frame_descriptor().is_some());

    let assigns = |kind: &MirOperationKind| assigns_guard_input(mir, kind);

    assert_eq!(predicate_calls_on_paths(mir, Some(&assigns)), [1].into(), "{mir:?}");
    assert_eq!(predicate_calls_on_paths(mir, None), [0, 1, 2].into(), "{mir:?}");
    assert_eq!(reported_message_set(&compilation, mir), ["picked"]);
}

#[test]
fn anonymous_asserted_postconditions_check_each_normal_return() {
    let compilation = checked(&format!(
        r#"
        module app;

        {OPAQUE}

        func discard(pos text: string) {{}}

        func reset_value()
        {{
            let reset = lambda(pos value: &mut i32) -> i32
                when(value == 0) {{ ensures(assert(result == 1, "reset")) }}
            {{
                if value == 0 {{
                    value.* = 1;

                    return opaque(0);
                }}

                return 0;
            }};

            let mut value: i32 = 0;

            _ = reset(&mut value);
        }}

        func spend_text()
        {{
            let spend = lambda(pos text: string, pos value: i32) -> i32
                ensures(assert(result > value, "grown"))
            {{
                discard(text);

                return opaque(value);
            }};

            _ = spend("moved", 0);
        }}
    "#
    ));

    // The guard is evaluated once, and each return checks the entry where the guard held. Each
    // helper takes only the inputs that its entry reads, so `spend` never borrows the moved
    // `text`.
    for (name, message, paths, arguments) in [
        ("reset_value", "reset", [1, 2].as_slice(), [1].as_slice()),
        ("spend_text", "grown", &[1], &[2]),
    ] {
        let result = lowered_lambda(&compilation, name);
        let mir = lowered_mir(&result);

        let calls = mir.operations().iter().filter_map(|operation| match operation.kind() {
            MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::Predicate(_)) => {
                Some(call.arguments().len())
            }
            _ => None,
        });

        assert_eq!(
            predicate_calls_on_paths(mir, None),
            paths.iter().copied().collect(),
            "{name}: {mir:?}"
        );

        assert_eq!(reported_message_set(&compilation, mir), [message], "{name}");

        assert_eq!(
            calls.collect::<std::collections::BTreeSet<_>>(),
            arguments.iter().copied().collect(),
            "{name}"
        );
    }
}

/// Returns whether `kind` can change the input of a guard in `mir`. A guard reads only parameters, so only a write to a
/// parameter or through a reference can change it. Cleanup writes only whole drop flags and initialization guards.
fn assigns_guard_input(mir: &bray_ir::MirUnit, kind: &MirOperationKind) -> bool {
    matches!(kind, MirOperationKind::Store { kind: bray_ir::MirStoreKind::Assign, destination, .. }
        if !destination.projections().is_empty()
            || matches!(mir.storage(destination.storage()).expect("MIR storage exists").kind(),
                bray_ir::MirStorageKind::Parameter(_)))
}

/// Returns the distinct constant messages of the assertion reports in `mir`, in order.
fn reported_message_set(compilation: &crate::Compilation, mir: &bray_ir::MirUnit) -> Vec<String> {
    let mut messages = reported_messages(compilation, mir);

    messages.sort();
    messages.dedup();

    messages
}

/// Returns the numbers of runtime predicate calls, capped at three, on the paths from the entry
/// to each normal return of `mir`. With `stop`, the paths end at the first operation that it
/// matches instead.
fn predicate_calls_on_paths(
    mir: &bray_ir::MirUnit,
    stop: Option<&dyn Fn(&MirOperationKind) -> bool>,
) -> std::collections::BTreeSet<usize> {
    let mut reached = std::collections::BTreeSet::new();
    let mut pending = vec![(mir.entry(), 0)];
    let mut ends = std::collections::BTreeSet::new();

    'paths: while let Some((id, mut count)) = pending.pop() {
        if !reached.insert((id, count)) {
            continue;
        }

        let block = mir.block(id).expect("MIR block exists");

        for operation in block.operations() {
            let kind = mir.operation(*operation).expect("MIR block retains its operations").kind();

            if stop.is_some_and(|stop| stop(kind)) {
                ends.insert(count);
                continue 'paths;
            }

            if matches!(kind, MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::Predicate(_))) {
                count = (count + 1).min(3);
            }
        }

        let terminator = block.terminator().kind();

        if stop.is_none() && matches!(terminator, MirTerminatorKind::Return { .. }) {
            ends.insert(count);
        }

        terminator.for_each_successor(|next| pending.push((next, count)));
    }

    ends
}

/// Returns whether the lowered `caller` function calls any runtime predicate.
fn caller_emits_runtime_predicates(compilation: &crate::Compilation) -> bool {
    let result = crate::test_support::source_function_lowering(compilation, "caller");

    lowered_mir(&result).operations().iter().any(|operation| {
        matches!(operation.kind(),
        MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::Predicate(_)))
    })
}

fn assert_runtime_requirements_guard_invocation(
    mir: &bray_ir::MirUnit,
    expected: impl std::ops::RangeBounds<usize>,
    invokes: impl Fn(&MirCallTarget) -> bool,
) {
    let operations = |block: bray_ir::MirBlockId| {
        mir.block(block)
            .expect("MIR block exists")
            .operations()
            .iter()
            .map(|id| mir.operation(*id).expect("MIR block retains its operations").kind())
    };

    let invoked = mir
        .blocks_with_ids()
        .filter_map(|(id, _)| {
            operations(id)
                .any(|operation| {
                    matches!(operation, MirOperationKind::Call(call)
            if invokes(call.target()))
                })
                .then_some(id)
        })
        .collect::<std::collections::BTreeSet<_>>();

    assert!(!invoked.is_empty(), "the checked call must be emitted");

    let raises_panic = |id| operations(id).any(|operation| matches!(operation, MirOperationKind::PanicReport(_)));

    let reachable = |start, stop_on_panic| {
        bray_base::transitive_dependencies([start], |id| {
            let mut children = Vec::new();

            if stop_on_panic && raises_panic(*id) {
                return children;
            }

            mir.block(*id)
                .expect("successor belongs to the unit")
                .terminator()
                .kind()
                .for_each_successor(|next| children.push(next));

            children
        })
    };

    let mut checks = 0;

    for (id, block) in mir.blocks_with_ids() {
        let predicates = operations(id)
            .filter(|operation| {
                matches!(operation, MirOperationKind::Call(call)
            if matches!(call.target(), MirCallTarget::Predicate(_)))
            })
            .count();

        if predicates == 0 {
            continue;
        }

        assert_eq!(predicates, 1, "each requirement has its own checked branch");
        checks += 1;

        let branch = match block.terminator().kind() {
            MirTerminatorKind::CheckCallOutcome { completed, .. } => mir
                .block(completed.target())
                .expect("predicate completion has a block")
                .terminator()
                .kind(),
            branch => branch,
        };

        let MirTerminatorKind::Branch { then_edge, else_edge, .. } = branch else {
            panic!("a runtime requirement must branch on its result: {branch:?}");
        };

        let failure = reachable(else_edge.target(), true);

        assert!(
            reachable(then_edge.target(), true).iter().any(|id| invoked.contains(id)),
            "precondition success at {id:?} must reach one of {invoked:?}"
        );

        assert!(
            !failure.iter().any(|id| invoked.contains(id)),
            "precondition failure at {id:?} reached an invocation before raising its panic"
        );

        assert!(failure.iter().copied().any(raises_panic), "{mir:?}");
    }

    assert!(expected.contains(&checks), "found {checks} requirement checks");
}

#[test]
fn constructors_and_receivers_check_requirements() {
    for (declaration, parameters, invocation) in [
        (
            r#"
            struct Value
            {
                construct(pos input: i32) -> Self
                    requires(assert(input > 0))
                {
                    return Value {};
                }
            }
        "#,
            "pos input: i32",
            "let value: Value = Value(input);",
        ),
        (
            r#"
            struct Value
            {
                ready: bool;
            }

            impl Value
            {
                func selected()
                    requires(assert(self.ready))
                {
                }
            }
        "#,
            "pos value: Value",
            "value.selected();",
        ),
        (
            r#"
            struct Value
            {
                ready: bool;
            }

            impl Value
            {
                mut func selected()
                    requires(assert(self.ready))
                {
                }
            }
        "#,
            "pos mut value: Value",
            "value.selected();",
        ),
        (
            r#"
            struct Value
            {
                ready: bool;
            }

            impl Value
            {
                consume func selected()
                    requires(assert(self.ready))
                {
                }
            }
        "#,
            "pos value: Value",
            "value.selected();",
        ),
    ] {
        let compilation = compilation(&format!(
            r#"
            module app;

            {declaration}

            func caller({parameters})
            {{
                {invocation}
            }}
        "#
        ));

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        assert!(caller_emits_runtime_predicates(&compilation));
    }
}

#[test]
fn scoped_requirements_check_entry_and_exit() {
    for requirements in [
        ("requires(assert(self.ready))", ""),
        ("", "requires(assert(lease))"),
    ] {
        let (entry, exit) = requirements;

        let compilation = compilation(&format!(
            r#"
            module app;

            struct Resource
            {{
                ready: bool;
            }}

            impl Resource
            {{
                enter() -> bool
                    {entry}
                {{
                    return self.ready;
                }}

                exit(pos lease: bool)
                    {exit}
                {{
                }}
            }}

            func caller(pos resource: Resource) -> bool
            {{
                return with lease = resource
                {{
                    yield lease;
                }};
            }}
        "#
        ));

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "caller");

        let selections = compilation
            .semantic_selections(key.clone())
            .expect("with selects entry and exit");

        let selected = selections
            .value()
            .entries()
            .iter()
            .find_map(|entry| match entry.selection() {
                bray_bound_tree::SemanticSelection::ScopedUse(selected) => Some(selected),
                _ => None,
            })
            .expect("the caller contains one with expression");

        let checked = if entry.is_empty() {
            selected.exit().0
        } else {
            selected.enter().0
        };

        let result = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        let mir = lowered_mir(&result);

        assert_runtime_requirements_guard_invocation(
            mir,
            1..,
            |target| matches!(target, MirCallTarget::Direct(reference) if reference.instance() == checked),
        );
    }
}

#[test]
fn asynchronous_requirements_fail_before_frame_creation() {
    let compilation = compilation(
        r#"
        module app;

        async func selected(pos input: i32)
            requires(assert(input > 0)) {}

        async func baseline(pos input: i32) {}

        func caller(pos input: i32)
        {
            _ = selected(input);
            _ = baseline(input);
        }
    "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let key = source_function_body_key(&compilation, "caller");

    let selections = compilation
        .semantic_selections(key.clone())
        .expect("fixture callable must have semantic selections");

    let selected = selections
        .value()
        .entries()
        .iter()
        .find_map(|entry| match entry.selection() {
            bray_bound_tree::SemanticSelection::Call(call) => Some(call),
            _ => None,
        })
        .expect("fixture selection must find its expected value");

    assert!(selected.phase_behaviors().invocation().has_runtime_requirements());

    let baseline = selections
        .value()
        .entries()
        .iter()
        .filter_map(|entry| match entry.selection() {
            bray_bound_tree::SemanticSelection::Call(call) => Some(call),
            _ => None,
        })
        .nth(1)
        .expect("fixture `nth` call must succeed");

    assert_eq!(
        selected
            .phase_behaviors()
            .deferred_execution()
            .expect("fixture `deferred_execution` call must succeed")
            .may_unwind(),
        baseline
            .phase_behaviors()
            .deferred_execution()
            .expect("fixture `deferred_execution` call must succeed")
            .may_unwind()
    );

    let result = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

    let mir = lowered_mir(&result);

    assert!(mir.operations().iter().any(|operation| matches!(operation.kind(), MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::Predicate(_)))));
}

#[test]
fn nested_argument_calls_keep_the_declared_requirement_type() {
    let source = r#"
        @link(name = "native")
        trusted module app;

        @symbol(name = "selected")
        @abi(c)
        extern trusted func selected(pos value: i32) -> i32
            requires(assert(value > 0))
            uses(foreign_call);

        func identity(pos value: i32) -> i32
        {
            return value;
        }

        internal callable Action = @abi(c) trusted func(pos value: i32) -> i32
            requires(assert(value > 0))
            uses(foreign_call);

        trusted func caller()
            uses(foreign_call)
        {
            let action: Action = selected;
            let value: i32 = trusted selected(identity(0));

            assert(trusted selected(identity(7)) == 7);
        }
    "#;

    let options = crate::CompilationOptions::new(
        crate::WorkerBudget::default(),
        bray_symbols::ProductKind::Library,
        crate::SelectedTarget::baseline(),
    )
    .with_native_link_inputs([bray_symbols::NativeLinkRequirement::new(
        bray_base::NonEmptySharedStr::try_new("native").expect("fixture non empty shared str must be valid"),
        bray_symbols::NativeLinkKind::Dynamic,
    )]);

    let compilation = crate::Compilation::load(crate::CompilationRequest::with_options(
        bray_symbols::PackageIdentity::try_new("example.package").expect("fixture package identity must be valid"),
        vec![crate::test_support::source_input(source, 0)],
        options,
    ));

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn caught_scope_exit_requirements_preserve_lifecycle_control_flow() {
    let compilation = compilation(
        r#"
        module app;

        struct Resource
        {
            ready: bool;
        }

        impl Resource
        {
            enter() -> bool
            {
                return self.ready;
            }

            exit(pos lease: bool)
                requires(assert(lease)) {}
        }

        func caller(pos resource: Resource) -> Result<bool, PanicReport>
        {
            return catch
            {
                yield with lease = resource
                {
                    yield lease;
                };
            };
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let result = crate::test_support::source_function_lowering(&compilation, "caller");

    let mir = lowered_mir(&result);

    assert!(mir.operations().iter().any(|operation| matches!(operation.kind(),
        MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::Predicate(_)))));
}

#[test]
fn sibling_lambda_groups_evaluate_their_own_guards() {
    // Both guards compare an `i32` with zero, so they differ only in the parameter they read.
    let compilation = checked(&format!(
        r#"
        module app;

        {OPAQUE}

        func pick()
        {{
            let choose = lambda(pos a: i32, pos b: i32) -> i32
                when(a > 0) {{ ensures(assert(result == 1, "first")) }}
                when(b > 0) {{ ensures(assert(result == 2, "second")) }}
            {{
                return opaque(0);
            }};

            _ = choose(0, 1);
        }}
    "#
    ));

    let result = lowered_lambda(&compilation, "pick");
    let mir = lowered_mir(&result);

    // The checks read only the result, so each borrowed parameter belongs to a guard.
    let borrowed = mir
        .operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            MirOperationKind::Borrow { place, .. } => {
                match mir.storage(place.storage()).expect("MIR place has its storage").kind() {
                    bray_ir::MirStorageKind::Parameter(position) => Some(*position),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect::<std::collections::BTreeSet<_>>();

    assert_eq!(borrowed.len(), 2, "{borrowed:?} {mir:?}");
}

#[test]
fn inner_guards_are_evaluated_only_where_outer_guards_hold() {
    // The inner guard divides by the input, so it is defined only where the outer guard holds.
    let compilation = checked(&format!(
        r#"
        module app;

        {OPAQUE}

        func pick(pos divisor: i32) -> i32
            when(divisor != 0) {{ when(10 / divisor > 1) {{ ensures(assert(result > 0, "positive")) }} }}
        {{
            return opaque(0);
        }}
    "#
    ));

    let result = lowered_function(&compilation, "pick");
    let mir = lowered_mir(&result);

    // The blocks that run on every path from the entry until the first branch.
    let unconditional = bray_base::transitive_dependencies([mir.entry()], |id| {
        let mut children = Vec::new();
        let terminator = mir.block(*id).expect("successor belongs to the unit").terminator().kind();

        if !matches!(terminator, MirTerminatorKind::Branch { .. }) {
            terminator.for_each_successor(|next| children.push(next));
        }

        children
    });

    let calls = unconditional
        .iter()
        .map(|id| {
            mir.block(*id)
                .expect("MIR block exists")
                .operations()
                .iter()
                .filter(|operation| {
                    matches!(
                        mir.operation(**operation).expect("MIR block retains its operations").kind(),
                        MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::Predicate(_))
                    )
                })
                .count()
        })
        .sum::<usize>();

    assert_eq!(calls, 1, "only the outer guard is evaluated unconditionally: {mir:?}");
}

#[test]
fn owned_parameters_are_cleaned_up_once_on_every_completion() {
    // Each destructor can panic. The check runs after `loud` is destroyed and before `token` is.
    let compilation = checked(&format!(
        r#"
        module app;

        {OPAQUE}

        func risky(pos value: i32)
        {{
            assert(value > 0, "risky");
        }}

        struct Token
        {{
            value: i32;

            destruct() {{ risky(self.value); }}
        }}

        struct Loud
        {{
            value: i32;

            destruct() {{ risky(self.value); }}
        }}

        func returned(pos token: Token, pos value: i32) -> i32
            ensures(assert(result > value, "grown"))
        {{
            let loud = Loud {{ value = value }};

            return opaque(value);
        }}

        func fell_through(pos token: Token, pos value: &mut i32)
            ensures(assert(value > 0, "positive"))
        {{
            let loud = Loud {{ value = 1 }};
        }}
    "#
    ));

    for name in ["returned", "fell_through"] {
        let result = lowered_function(&compilation, name);
        let mir = lowered_mir(&result);

        let token = mir
            .storages_with_ids()
            .find(|(_, storage)| *storage.kind() == bray_ir::MirStorageKind::Parameter(0))
            .map(|(id, _)| id)
            .expect("`token` has its parameter storage");

        // Every completion, normal or not, destroys `token` once. That includes a failed check
        // and a panic of the destructor of `loud`.
        assert_eq!(destructions_at_exits(mir, token), [1].into(), "{name}: {mir:?}");
    }
}

#[test]
fn guards_evaluated_at_entry_destroy_no_local() {
    // The guard is evaluated before `release` exists, and the body falls through after it does.
    let compilation = checked(
        r#"
        module app;

        struct Lock
        {
            mut held: bool;
        }

        struct Release
        {
            lock: &mut Lock;

            destruct() { self.lock.held = false; }
        }

        func hold(pos flag: bool, pos lock: &mut Lock)
            when(flag) { ensures(assert(lock.held, "held")) }
        {
            lock.held = true;

            let release = Release { lock = lock };
        }
    "#,
    );

    let result = lowered_function(&compilation, "hold");
    let mir = lowered_mir(&result);

    let operations = |id: bray_ir::MirBlockId| {
        mir.block(id)
            .expect("MIR block exists")
            .operations()
            .iter()
            .map(|operation| mir.operation(*operation).expect("MIR block retains its operations").kind())
    };

    let locals = mir
        .storages_with_ids()
        .filter(|(_, storage)| *storage.kind() == bray_ir::MirStorageKind::Local)
        .map(|(id, _)| id)
        .collect::<Vec<_>>();

    assert!(!locals.is_empty(), "{mir:?}");

    for local in locals {
        let initializes = |id| {
            operations(id).any(|kind| matches!(kind,
            MirOperationKind::Store { kind: bray_ir::MirStoreKind::Initialize, destination, .. } if destination.storage() == local))
        };

        // The blocks that run before the local is initialized.
        let before =
            bray_base::transitive_dependencies([mir.entry()].into_iter().filter(|id| !initializes(*id)), |id| {
                let mut children = Vec::new();

                mir.block(*id)
                    .expect("successor belongs to the unit")
                    .terminator()
                    .kind()
                    .for_each_successor(|next| {
                        if !initializes(next) {
                            children.push(next)
                        }
                    });

                children
            });

        assert!(!before.iter().any(|id| operations(*id).any(|kind| matches!(kind,
            MirOperationKind::Destroy { place, .. } | MirOperationKind::Cleanup { place, .. } if place.storage() == local
        ))), "{local:?} is destroyed before it is initialized: {mir:?}");
    }
}

#[test]
fn failed_local_cleanup_still_broadcasts_to_owned_parameters() {
    // The destructor of `loud` can panic while the locals are cleaned up before the check.
    let compilation = checked(&format!(
        r#"
        module app;

        {OPAQUE}

        func risky(pos value: i32)
        {{
            assert(value > 0, "risky");
        }}

        struct Loud
        {{
            value: i32;

            destruct() {{ risky(self.value); }}
        }}

        async func run(pos task: Task<unit>, pos value: i32) -> i32
            ensures(assert(result > value, "grown"))
        {{
            let loud = Loud {{ value = value }};

            return opaque(value);
        }}
    "#
    ));

    let result = lowered_function(&compilation, "run");
    let mir = lowered_mir(&result);

    let broadcast = |kind: &MirOperationKind| match kind {
        MirOperationKind::Cleanup {
            phase: bray_ir::MirCleanupPhase::TaskCancellation,
            place,
            ..
        } => Some(place.storage()),
        _ => None,
    };

    // Only the storage of `task` receives a cancellation broadcast.
    let task = mir
        .operations()
        .iter()
        .filter_map(|operation| broadcast(operation.kind()))
        .collect::<std::collections::BTreeSet<_>>();

    assert!(!task.is_empty(), "{mir:?}");

    let resolved = |kind: &MirOperationKind| match kind {
        MirOperationKind::Cleanup {
            phase: bray_ir::MirCleanupPhase::LifecycleResolution,
            place,
            ..
        }
        | MirOperationKind::Destroy { place, .. } => Some(place.storage()).filter(|storage| task.contains(storage)),
        _ => None,
    };

    // Every path that resolves the lifecycle of `task` broadcasts to it first, also after the
    // destructor of `loud` panics. A path keeps the values of the flags it branched on, so it
    // never takes both edges of one flag.
    let mut reached = std::collections::BTreeSet::new();

    let mut pending = vec![(
        mir.entry(),
        std::collections::BTreeSet::new(),
        std::collections::BTreeMap::new(),
    )];

    while let Some((id, mut broadcasted, mut flags)) = pending.pop() {
        if !reached.insert((id, broadcasted.clone(), flags.clone())) {
            continue;
        }

        let block = mir.block(id).expect("MIR block exists");

        for operation in block.operations() {
            let kind = mir.operation(*operation).expect("MIR block retains its operations").kind();

            if let Some(storage) = resolved(kind) {
                assert!(
                    broadcasted.contains(&storage),
                    "{id:?} resolves {storage:?} without its broadcast: {mir:?}"
                );
            }

            if let MirOperationKind::Store { destination, .. } = kind {
                flags.remove(&destination.storage());
            }

            broadcasted.extend(broadcast(kind));
        }

        if let MirTerminatorKind::Branch {
            condition: bray_ir::MirOperand::Copy(flag),
            then_edge,
            else_edge,
        } = block.terminator().kind()
        {
            for (edge, value) in [(then_edge, true), (else_edge, false)] {
                if flags.get(&flag.storage()).is_none_or(|known| *known == value) {
                    let mut flags = flags.clone();

                    flags.insert(flag.storage(), value);
                    pending.push((edge.target(), broadcasted.clone(), flags));
                }
            }

            continue;
        }

        block
            .terminator()
            .kind()
            .for_each_successor(|next| pending.push((next, broadcasted.clone(), flags.clone())));
    }
}

/// Returns the numbers of destructions of `storage`, capped at two, on the paths from the entry
/// to each exit of `mir`.
fn destructions_at_exits(mir: &bray_ir::MirUnit, storage: bray_ir::MirStorageId) -> std::collections::BTreeSet<usize> {
    let operations = |id: bray_ir::MirBlockId| {
        mir.block(id)
            .expect("MIR block exists")
            .operations()
            .iter()
            .map(|operation| mir.operation(*operation).expect("MIR block retains its operations").kind())
    };

    let destructions = |id| {
        operations(id).filter(|kind| matches!(kind,
        MirOperationKind::Destroy { place, .. } | MirOperationKind::Cleanup { place, .. } if place.storage() == storage
    )).count()
    };

    // A destruction clears the initialization flag of the storage. A false flag means the storage
    // holds nothing to destroy, which counts as its destruction.
    let flags = mir
        .blocks_with_ids()
        .filter(|(id, _)| destructions(*id) > 0)
        .flat_map(|(id, _)| {
            operations(id)
                .filter_map(|kind| match kind {
                    MirOperationKind::Store {
                        kind: bray_ir::MirStoreKind::Assign, destination, ..
                    } => Some(destination.storage()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect::<std::collections::BTreeSet<_>>();

    let mut reached = std::collections::BTreeSet::new();
    let mut pending = vec![(mir.entry(), 0)];
    let mut exits = std::collections::BTreeSet::new();

    while let Some((id, count)) = pending.pop() {
        let count = (count + destructions(id)).min(2);

        if !reached.insert((id, count)) {
            continue;
        }

        let terminator = mir.block(id).expect("MIR block exists").terminator().kind();
        let mut successors = 0;

        if let MirTerminatorKind::Branch {
            condition: bray_ir::MirOperand::Copy(flag),
            then_edge,
            else_edge,
        } = terminator
            && flags.contains(&flag.storage())
        {
            pending.extend([
                (then_edge.target(), count),
                (else_edge.target(), (count + 1).min(2)),
            ]);

            continue;
        }

        terminator.for_each_successor(|next| {
            successors += 1;
            pending.push((next, count));
        });

        if successors == 0 && !matches!(terminator, MirTerminatorKind::Unreachable) {
            exits.insert(count);
        }
    }

    exits
}

/// A function that hides its result from proofs.
const OPAQUE: &str = r#"
        func opaque(pos value: i32) -> i32
        {
            return value;
        }
"#;

/// Returns the compilation of `source`, which must check without diagnostics.
fn checked(source: &str) -> crate::Compilation {
    let compilation = compilation(source);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    compilation
}

/// Lowers the source function `name`, which must lower without errors.
fn lowered_function(
    compilation: &crate::Compilation,
    name: &str,
) -> std::sync::Arc<bray_diagnostics::DiagnosticResult<Option<bray_lowering::LoweredUnit>>> {
    let result = crate::test_support::source_function_lowering(compilation, name);

    assert!(!result.diagnostics().has_errors(), "{name}: {:#?}", result.diagnostics());

    result
}

/// Lowers the first lambda in the source function `name`, which must lower without errors.
fn lowered_lambda(
    compilation: &crate::Compilation,
    name: &str,
) -> std::sync::Arc<bray_diagnostics::DiagnosticResult<Option<bray_lowering::LoweredUnit>>> {
    let body = compilation
        .bound_unit(source_function_body_key(compilation, name))
        .unwrap_or_else(|error| panic!("`{name}` must bind: {error:?}"));

    let lambda = body.value().nested_units().first().expect("the body has its lambda").clone();

    let result = compilation
        .lowered_unit(lambda)
        .unwrap_or_else(|error| panic!("the lambda in `{name}` must lower: {error:?}"));

    assert!(!result.diagnostics().has_errors(), "{name}: {:#?}", result.diagnostics());

    result
}

#[test]
fn a_predicate_of_a_generic_type_takes_the_type_arguments_of_its_call() {
    // The implementation declares its own type parameter, which is not the one that the predicate's declaration sees.
    let compilation = compilation(
        r#"
        module app;

        struct Holder<T>
        {
            value: T;
            mut count: usize;

            predicate empty(holder: &Holder<T>) = holder.count == 0;
        }

        impl Holder<T>
        {
            mut func clear()
                ensures(Holder<T>.empty(holder = &self))
            {
                self.count = 0;
            }
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn values_of_main_thread_types_are_created_there_and_keep_the_thread() {
    use bray_diagnostics::DiagnosticKind::{CheckingExecutionRequirementNotProven, CheckingRequirementNotProven};

    for (declaration, expected) in [
        ("func make() { let w = Window { id = 1 }; }", Some(CheckingRequirementNotProven)),
        (
            "async func make() { let w = Window { id = 1 }; }",
            Some(CheckingRequirementNotProven),
        ),
        (
            "func make() requires(main_thread_execution()) { let w = Window { id = 1 }; }",
            None,
        ),
        ("func make(pos w: Window) { take(w); }", None),
        ("func make(pos w: &Window) { show(w); }", None),
        ("func make(pos state: &App) { show(&state.window); }", None),
        ("async func make(pos w: &Window) { show(w); await other(); show(w); }", None),
        (
            "func make() requires(main_thread_execution()) { let w = open(); show(&w); }",
            None,
        ),
        (
            "func make() { let w = open(); show(&w); }",
            Some(CheckingExecutionRequirementNotProven),
        ),
    ] {
        let source = format!(
            r#"
            module app;

            struct Window
                requires(main_thread_execution())
            {{
                id: i32;
            }}

            struct App
            {{
                window: Window;
            }}

            func take(pos w: Window) requires(main_thread_execution()) {{}}

            func show(pos w: &Window) requires(main_thread_execution()) {{}}

            func open() -> Window
                requires(main_thread_execution())
            {{
                return Window {{ id = 1 }};
            }}

            async func other() {{}}

            {declaration}
        "#
        );

        let checked = compilation(&source);

        let kinds = checked
            .check_diagnostics()
            .errors()
            .map(|diagnostic| diagnostic.kind())
            .collect::<Vec<_>>();

        assert_eq!(kinds, Vec::from_iter(expected), "{declaration}");
    }
}

#[test]
fn a_value_that_nothing_uses_again_meets_its_requirements_where_the_body_completes() {
    use bray_diagnostics::DiagnosticKind::CheckingRequirementNotProven;

    for (changes, is_accepted) in [
        ("if flag { window.start = value; }", false),
        ("if flag { window.start = value; } else { window.end = 0; }", false),
        ("if flag { window = Window { start = value, end = 7 }; }", false),
        ("while window.end < value { window.end += 1; window.start = value; }", false),
        ("if flag { window.start = 2; }", true),
        ("if flag { window = Window { start = value, end = value }; }", true),
    ] {
        let source = format!(
            r#"
            module app;

            struct Window
                requires(self.start <= self.end)
            {{
                mut start: usize;
                mut end: usize;
            }}

            func change(pos flag: bool, pos value: usize)
                requires(value < 1000)
            {{
                let mut window = Window {{ start = 1, end = 5 }};

                {changes}
            }}
        "#
        );

        let checked = compilation(&source);

        let errors = checked
            .check_diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity() == bray_diagnostics::SeverityKind::Error)
            .map(|diagnostic| diagnostic.kind())
            .collect::<Vec<_>>();

        let expected = (!is_accepted).then_some(CheckingRequirementNotProven);

        assert_eq!(errors, Vec::from_iter(expected), "{changes}");
    }
}
