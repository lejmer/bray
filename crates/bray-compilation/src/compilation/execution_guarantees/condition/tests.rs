use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;

#[test]
fn nullable_borrow_contracts_keep_the_actual_contained_owner() {
    for (body, valid) in [
        ("return owner;", true),
        ("let result: (&Owner)? = owner; return result;", true),
        ("let result: (&Owner)? = lend(owner); return result;", true),
        ("return trusted project(owner, other);", true),
        (
            "let stored: (&Owner)? = other; if let ?value = stored { return trusted project(owner, value); } return none;",
            true,
        ),
        (
            "if let ?value = fetch(owner) { return trusted project(owner, value); } return none;",
            true,
        ),
        (
            "let issue = trusted lambda(pos owner: &Owner, pos stored: &Owner) -> &Owner requires(trusted held(owner = &owner.acquisition)) ensures(trusted held(owner = &result.acquisition)) executes(pure, total) { return stored; }; return trusted issue(owner, other);",
            true,
        ),
        ("return other;", false),
        (
            "let fabricated: Owner = { acquisition = Marker {}, pointer = owner.pointer }; return &fabricated;",
            false,
        ),
    ] {
        let source = format!(
            r#"
                trusted module app;
                using core.memory;
                struct Marker {{}}
                struct Owner {{ acquisition: Marker; pointer: DataPointer<u32>; }}
                trusted predicate held(owner: &Marker);
                extern func lend(pos owner: &Owner) -> &Owner
                    requires(trusted held(owner = &owner.acquisition))
                    ensures(trusted held(owner = &result.acquisition));
                extern func fetch(pos owner: &Owner) -> (&Owner)?
                    requires(trusted held(owner = &owner.acquisition))
                    ensures(trusted held(owner = &owner.acquisition));
                trusted func project(pos owner: &Owner, pos stored: &Owner) -> &Owner
                    requires(trusted held(owner = &owner.acquisition))
                    ensures(trusted held(owner = &result.acquisition))
                    executes(pure, total)
                {{
                    return stored;
                }}
                const func marker(pos owner: &((&Owner)?)) -> &Marker
                    requires(owner matches ?_)
                    executes(pure, total)
                {{
                    return match owner {{
                        case ?value {{ yield &value.acquisition; }}
                        case none {{ panic("missing owner"); }}
                    }};
                }}
                const func contained(pos owner: &((&Owner)?)) -> &Owner
                    requires(owner matches ?_)
                    executes(pure, total)
                {{
                    return match owner {{
                        case ?value {{ yield value; }}
                        case none {{ panic("missing owner"); }}
                    }};
                }}
                func forward(pos owner: &Owner, pos other: &Owner) -> (&Owner)?
                    requires(trusted held(owner = &owner.acquisition))
                    ensures(result matches none || trusted held(owner = marker(&result)))
                    ensures(result matches none || trusted held(owner = &contained(&result).acquisition))
                {{ {body} }}
            "#
        );

        let app = compilation(&source);

        let checked = crate::test_support::source_function_lowering(&app, "forward");

        assert_eq!(!checked.diagnostics().has_errors(), valid, "{body}: {checked:#?}");
    }
}

#[test]
fn forwarded_shared_scalars_remain_protected_after_exposure() {
    for (operation, valid) in [
        ("change();", true),
        ("replace(core.memory.address_of<u64>(owner));", true),
    ] {
        let source = format!(
            r#"
                trusted module app;
                using core.memory;
                trusted predicate held(owner: &u64);
                extern func change();
                extern func replace(pos pointer: DataPointer<u64>);
                extern trusted func observe(pos owner: &u64)
                    requires(trusted held(owner = owner));
                trusted func forward(pos owner: &u64)
                    requires(trusted held(owner = owner))
                {{
                    {operation}
                    trusted observe(owner);
                }}
            "#
        );

        let app = compilation(&source);

        let checked = crate::test_support::source_function_lowering(&app, "forward");

        assert_eq!(!checked.diagnostics().has_errors(), valid, "{operation}: {checked:#?}");
    }
}

#[test]
fn completion_observation_publishes_its_checked_result_meaning() {
    for (body, valid) in [
        (
            "if value.is_complete() { return; } value.open = false; value.pending = false;",
            true,
        ),
        (
            "if value.is_complete() { value.open = true; return; } value.open = false; value.pending = false;",
            false,
        ),
        ("if !value.is_complete() { value.open = false; value.pending = false; }", true),
        (
            "let done = value.is_complete(); value.open = true; if done { return; } value.open = false; value.pending = false;",
            false,
        ),
    ] {
        let source = format!(
            r#"
                module app;

                struct Resource
                {{
                    mut open: bool;
                    mut pending: bool;
                    predicate complete(value: &Resource) = !value.open && !value.pending;

                    func is_complete() -> bool
                        executes(pure, total)
                        ensures(result == Resource.complete(value = &self))
                    {{
                        return !self.open && !self.pending;
                    }}
                }}

                func close(pos value: &mut Resource)
                    ensures(Resource.complete(value = &value))
                    when(Resource.complete(value = &value))
                    {{
                        executes(pure, total)
                    }}
                {{
                    {body}
                }}
            "#
        );

        bray_testing::assert_error_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}

#[test]
fn completion_after_opaque_execution_requires_a_terminal_state() {
    for (call, completion, valid) in [
        ("opaque(&mut value);", "value.open = false;", false),
        ("opaque(&mut value);", "value = { open = false, pending = false };", true),
        ("opaque_unrelated();", "value.open = false;", true),
    ] {
        let source = format!(
            r#"
                trusted module app;
                struct Resource {{ mut open: bool; mut pending: bool; }}
                extern trusted func opaque(pos value: &mut Resource);
                extern trusted func opaque_unrelated();
                trusted func close(pos value: &mut Resource)
                    ensures(!value.open && !value.pending)
                {{
                    value.pending = false;
                    {call}
                    {completion}
                }}
            "#
        );

        let compilation = compilation(&source);

        let checked = compilation
            .execution_properties(crate::test_support::source_function_body_key(&compilation, "close"))
            .expect("fixture callable must resolve its execution properties");

        let diagnostics = checked.diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, &source);
    }
}

#[test]
fn predicate_calls_require_contract_expression_context() {
    use bray_diagnostics::{DiagnosticArgValue, DiagnosticSelectionRejectionReason};

    for declaration in [
        "func root() -> bool { return ready(value = true); }",
        "func root() { let action = lambda() -> bool { return ready(value = true); }; }",
        "func root(value: bool = ready(value = true)) {}",
        "struct Owner { predicate complete(value: bool) = value; } func root() -> bool { return Owner.complete(value = true); }",
    ] {
        let source = format!("module app; predicate ready(value: bool) = value; {declaration}");
        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert!(
            diagnostics.iter().flat_map(|diagnostic| diagnostic.args()).any(|argument| {
                matches!(argument.value(), DiagnosticArgValue::SelectionRejections(rejections)
                    if rejections.rejections().iter().any(|rejection| matches!(
                        rejection.reason(), DiagnosticSelectionRejectionReason::PredicateOutsideContract)))
            }),
            "{source}: {diagnostics:?}"
        );
    }
}

#[test]
fn ordinary_predicate_meaning_tracks_completion_and_mutation() {
    for (body, valid) in [
        ("value.open = false;", true),
        ("value.open = true;", false),
        ("value.open = false; value.open = true;", false),
        ("if value.open { value.open = false; }", true),
    ] {
        let source = format!(
            r#"
                module app;

                struct Resource {{
                    mut open: bool;
                    predicate complete(value: &Resource) = !value.open;
                }}

                predicate finished(value: &Resource) = Resource.complete(value = value);

                func root(pos value: &mut Resource)
                    executes(total)
                    ensures(finished(value = &value))
                {{
                    {body}
                }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingPostconditionNotProven),
            &source,
        );
    }
}

#[test]
fn ordinary_predicate_meaning_proves_guarded_completion() {
    let compilation = compilation(
        r#"
            module app;

            struct Resource {
                mut open: bool;
                predicate complete(value: &Resource) = !value.open;
            }

            func close(pos value: &mut Resource)
                ensures(Resource.complete(value = &value))
                when(Resource.complete(value = &value)) {
                    executes(pure, total)
                }
            {
                if !value.open {
                    return;
                }

                value.open = false;
            }
        "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");
}

#[test]
fn anonymous_total_proof_uses_its_own_field_requirements() {
    for (requirement, valid) in [("value.ready", true), ("!value.ready", false)] {
        let source = format!(
            r#"
                module app;
                struct Flags {{ ready: bool; }}
                func observe(pos value: &Flags) requires(value.ready) executes(total) {{}}
                func root(pos outer: Flags) {{
                    let action = lambda(pos value: &Flags)
                        requires({requirement}) executes(total)
                    {{ observe(value); }};
                }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingRequirementNotProven),
            &source,
        );
    }
}

#[test]
fn ordinary_predicate_meaning_proves_result_completion() {
    for body in [
        "value.open = false; return Ok(unit);",
        "if fail { return Error(false); } value.open = false; return Ok(unit);",
        "try status(fail); value.open = false; return Ok(unit);",
    ] {
        let source = format!(
            r#"
                module app;

                struct Resource {{
                    mut open: bool;
                    predicate complete(value: &Resource) = !value.open;
                }}

                func status(pos fail: bool) -> Result<unit, bool> executes(total) {{
                    if fail {{ return Error(false); }}
                    return Ok(unit);
                }}

                func close(pos value: &mut Resource, pos fail: bool) -> Result<unit, bool>
                    ensures(result matches Error(_) || Resource.complete(value = &value))
                    when(Resource.complete(value = &value)) {{
                        executes(pure, total)
                        ensures(result matches Ok(_))
                    }}
                {{
                    if !value.open {{ return Ok(unit); }}
                    {body}
                }}

                func wrapper(pos value: &mut Resource, pos fail: bool) -> Result<unit, bool>
                    ensures(result matches Error(_) || Resource.complete(value = &value))
                    when(Resource.complete(value = &value)) {{
                        executes(pure, total)
                        ensures(result matches Ok(_))
                    }}
                {{
                    return close(&mut value, fail);
                }}
            "#
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}: {diagnostics:?}");
    }
}

#[test]
fn successful_propagation_retains_the_borrowed_completion_condition() {
    for valid in [true, false] {
        let mutation = if valid {
            ""
        } else {
            "value.open = true;"
        };

        let source = format!(
            r#"
                module app;

                struct Resource
                {{
                    mut open: bool;
                }}

                func close(pos value: &mut Resource, pos fail: bool) -> Result<unit, bool>
                    executes(total)
                    ensures(result matches Error(_) || !value.open)
                {{
                    if fail {{ return Error(false); }}
                    value.open = false;
                    return Ok(unit);
                }}

                func wrapper(pos value: &mut Resource, pos fail: bool) -> Result<unit, bool>
                    executes(total)
                    ensures(result matches Error(_) || !value.open)
                {{
                    try close(&mut value, fail);
                    {mutation}
                    return Ok(unit);
                }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingPostconditionNotProven),
            &source,
        );
    }
}

#[test]
fn propagation_publishes_only_its_selected_boundary_result() {
    for (body, valid) in [
        ("let value: bool? = none; value?; return true;", true),
        ("let value: bool? = true; value?; return true;", false),
        (
            "let value: bool? = none; let nested: bool? = { value?; yield true; }; return true;",
            false,
        ),
        (
            "let value: bool? = none; let nested: bool? = { value?; yield true; }; return nested;",
            true,
        ),
    ] {
        let source = format!(
            r#"
                module app;

                func root() -> bool?
                    executes(total)
                    ensures(result matches none)
                {{
                    {body}
                }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingPostconditionNotProven),
            &source,
        );
    }
}

#[test]
fn anonymous_postconditions_check_mutated_owned_parameters() {
    for (modifier, value, valid, failure) in [
        ("mut", "true", true, DiagnosticKind::CheckingPostconditionNotProven),
        ("mut", "false", false, DiagnosticKind::CheckingPostconditionNotProven),
        ("", "true", false, DiagnosticKind::CheckingMissingMutationAuthority),
    ] {
        let source = format!(
            r#"
                module app;
                struct Flags {{ mut ready: bool; }}
                func root() {{
                    let action = lambda(pos {modifier} value: Flags) -> Flags
                        ensures(result.ready) executes(total)
                    {{
                        value.ready = {value};
                        return value;
                    }};
                }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(failure),
            &source,
        );
    }
}

#[test]
fn anonymous_owned_parameter_borrow_requires_mutable_mode() {
    for (modifier, valid) in [("mut", true), ("", false)] {
        let source = format!(
            r#"
                module app;
                struct Flags {{ mut ready: bool; }}
                func root() {{
                    let action = lambda(pos {modifier} value: Flags) {{
                        let borrowed: &mut Flags = &mut value;
                        borrowed.ready = true;
                    }};
                }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingMissingMutationAuthority),
            &source,
        );
    }
}

/// The owned-input errors as each mention's offset, its text and the reported change.
fn changed_owned_inputs(source: &str) -> Vec<(usize, String, bray_diagnostics::DiagnosticOwnedInputChange)> {
    let compilation = compilation(source);
    let diagnostics = compilation.check_diagnostics();

    let changed = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingPostconditionChangedOwnedInput)
        .map(|diagnostic| {
            let span = diagnostic.primary_span().expect("owned input error names its mention");
            let range = span.range();

            let change = diagnostic.args().iter().find_map(|argument| match argument.value() {
                bray_diagnostics::DiagnosticArgValue::OwnedInputChange(change) => Some(*change),
                _ => None,
            });

            (
                range.start().bytes() as usize,
                range.slice_str(source).expect("mention text").to_owned(),
                change.expect("owned input error says how the body leaves the input"),
            )
        })
        .collect::<Vec<_>>();

    let others = diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.severity() == bray_diagnostics::SeverityKind::Error
                && diagnostic.kind() != DiagnosticKind::CheckingPostconditionChangedOwnedInput
        })
        .count();

    assert_eq!(others, 0, "{source}: {diagnostics:#?}");

    changed
}

/// The offset of `name` inside the first occurrence of `context`.
fn mention(source: &str, context: &str, name: &str) -> usize {
    source.find(context).expect("context occurs in source") + context.find(name).expect("name occurs in context")
}

#[test]
fn postconditions_reject_owned_inputs_the_body_changes() {
    use bray_diagnostics::DiagnosticOwnedInputChange::Changed;

    // Callers substitute their argument for `n`, so `inc(5)` could prove both 5 and 6.
    let source = r#"
            module app;

            func inc(pos mut n: u32) -> u32
                requires(n < 100)
                ensures(result == n)
            {
                n = n + 1;
                return n;
            }
        "#;

    assert_eq!(
        changed_owned_inputs(source),
        [(mention(source, "ensures(result == n)", "n)"), "n".to_owned(), Changed)],
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation(source).check_diagnostics(),
        DiagnosticKind::CheckingPostconditionChangedOwnedInput,
    );

    let guarded = r#"
            module app;

            struct Box { mut count: u32; }

            func set(pos mut item: Box, pos flag: bool) -> u32
                when(flag) { ensures(result == item.count) }
            {
                item.count = 5;
                return 5;
            }
        "#;

    assert_eq!(
        changed_owned_inputs(guarded),
        [(mention(guarded, "result == item.count", "item"), "item".to_owned(), Changed)],
    );
}

#[test]
fn postconditions_reject_owned_inputs_the_body_moves() {
    use bray_diagnostics::DiagnosticOwnedInputChange::Moved;

    let source = r#"
            module app;

            struct Box { count: u32; }

            func keep(pos item: Box) -> Box
                ensures(result.count == item.count)
            {
                return item;
            }
        "#;

    assert_eq!(
        changed_owned_inputs(source),
        [(mention(source, "== item.count", "item"), "item".to_owned(), Moved)],
    );
}

#[test]
fn postconditions_reject_a_consumed_receiver_the_body_changes() {
    use bray_diagnostics::DiagnosticOwnedInputChange::Changed;

    let source = r#"
            module app;

            struct Box
            {
                mut count: u32;

                consume mut func bump() -> u32
                    requires(self.count < 100)
                    ensures(result == self.count)
                {
                    self.count = self.count + 1;
                    return self.count;
                }
            }
        "#;

    assert_eq!(
        changed_owned_inputs(source),
        [(
            mention(source, "ensures(result == self.count)", "self"),
            "self".to_owned(),
            Changed
        )],
    );
}

#[test]
fn postconditions_reject_a_destructor_receiver_the_body_changes() {
    use bray_diagnostics::DiagnosticOwnedInputChange::Changed;

    let source = r#"
            module app;

            struct Box
            {
                mut count: u32;

                destruct()
                    ensures(self.count == 0)
                {
                    self.count = 0;
                }
            }
        "#;

    assert_eq!(
        changed_owned_inputs(source),
        [(mention(source, "ensures(self.count == 0)", "self"), "self".to_owned(), Changed)],
    );
}

#[test]
fn anonymous_postconditions_reject_owned_inputs_the_body_changes() {
    use bray_diagnostics::DiagnosticOwnedInputChange::Changed;

    let source = r#"
            module app;

            struct Flags { mut ready: bool; }

            func root() {
                let action = lambda(pos mut value: Flags) -> bool
                    ensures(result == value.ready)
                {
                    value.ready = true;
                    return true;
                };
            }
        "#;

    assert_eq!(
        changed_owned_inputs(source),
        [(mention(source, "result == value.ready", "value"), "value".to_owned(), Changed)],
    );
}

#[test]
fn postconditions_accept_unchanged_owned_and_borrowed_inputs() {
    for declaration in [
        // The body only reads its owned input.
        "func read(pos item: Box) -> u32 ensures(result == item.count) { return item.count; }",
        // A mutable borrow describes the caller's storage after the change.
        "func store(pos item: &mut Box) ensures(item.count == 5) { item.count = 5; }",
        // Lending the owned input to a reader leaves it unchanged.
        "func lend(pos item: Box) -> u32 ensures(result == item.count) { look(&item); return item.count; }",
        // A change on a path that panics never reaches a normal completion.
        "func guard(pos mut item: Box) -> u32 ensures(result == item.count) { if item.count > 9 { item.count = 0; panic(\"too large\"); } return item.count; }",
    ] {
        let source = format!(
            r#"
                module app;

                struct Box
                {{
                    mut count: u32;

                    consume func get() -> u32
                        ensures(result == self.count)
                    {{
                        return self.count;
                    }}

                    mut func set()
                        ensures(self.count == 3)
                    {{
                        self.count = 3;
                    }}
                }}

                func look(pos item: &Box) {{}}

                {declaration}
            "#
        );

        assert_eq!(changed_owned_inputs(&source), [], "{source}");
    }
}

#[test]
fn postconditions_describe_the_state_after_with_exits() {
    for (body, valid) in [
        // The exit runs after `return` and clears the flag.
        ("lock.held = true; with guard = lock { return; }", false),
        ("with guard = lock {} lock.held = true;", true),
    ] {
        let source = format!(
            r#"
                module app;

                struct Lock
                {{
                    mut held: bool;

                    mut enter() -> &mut Lock {{ return &mut self; }}

                    exit(pos lease: &mut Lock) {{ lease.held = false; }}
                }}

                func hold(pos lock: &mut Lock)
                    ensures(lock.held)
                {{
                    {body}
                }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingPostconditionNotProven),
            &source,
        );
    }
}

#[test]
fn returned_owned_fields_use_the_latest_mutation() {
    for (body, valid) in [
        ("value.ready = true;", true),
        ("value.ready = false;", false),
        ("value.ready = true; value.ready = false;", false),
        ("value.ready = false; value.ready = true;", true),
        ("value.ready = true; change(&mut value);", false),
    ] {
        let source = format!(
            r#"
                module app;
                struct Flags {{ mut ready: bool; }}
                func change(pos value: &mut Flags) {{ value.ready = false; }}
                func root(pos mut value: Flags) -> Flags ensures(result.ready)
                {{ {body} return value; }}
            "#
        );

        let compilation = compilation(&source);

        let checked = compilation
            .execution_properties(crate::test_support::source_function_body_key(&compilation, "root"))
            .expect("fixture callable must resolve its execution properties");

        assert_eq!(!checked.diagnostics().has_errors(), valid, "{source}: {checked:#?}");
    }
}

#[test]
fn projection_preserves_completion_until_mutation() {
    for (body, valid) in [
        ("let projected: &mut Flags = &mut value; _ = projected.ready;", true),
        ("observe(&mut value);", true),
        ("mutate(&mut value);", false),
        ("let projected = project(&mut value); _ = projected.ready;", true),
        ("let projected = project(&mut value); projected.ready = false;", false),
        ("let projected: &mut Flags = &mut value; projected.ready = false;", false),
    ] {
        let source = format!(
            r#"
                module app;

                struct Flags {{ mut ready: bool; }}

                func observe(pos value: &mut Flags) executes(pure, total) {{}}

                func mutate(pos value: &mut Flags) {{ value.ready = false; }}

                func project(pos value: &mut Flags) -> &mut Flags executes(pure, total)
                {{
                    return &mut value;
                }}

                func root(pos value: &mut Flags)
                    when(value.ready) {{ ensures(value.ready) }}
                {{
                    {body}
                }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingPostconditionNotProven),
            &source,
        );
    }
}

#[test]
fn whole_value_replacement_installs_the_moved_field_evidence() {
    for (requirement, valid) in [("other.ready", true), ("!other.ready", false)] {
        let source = r#"
                module app;

                struct Flags
                {
                    ready: bool;
                }

                func root(pos mut value: Flags, other: Flags) -> Flags
                    requires(REQUIREMENT)
                    when(value.ready)
                    {
                        ensures(result.ready)
                    }
                {
                    value = other;
                    return value;
                }
            "#
        .replace("REQUIREMENT", requirement);

        bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}

#[test]
fn predicate_guards_compare_selected_identity_without_name_special_cases() {
    for (predicate, valid) in [("complete", true), ("other", false)] {
        let source = r#"
                module app;

                predicate complete(value: bool) = value;

                predicate other(value: bool) = !value;

                func root(pos flag: bool)
                    when(complete(flag))
                    {
                        executes(total)
                        ensures(PREDICATE(flag))
                    } {}
            "#
        .replace("PREDICATE", predicate);

        bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}

#[test]
fn error_results_are_normal_exits_and_do_not_invent_completion_values() {
    for (promise, valid) in [("true", true), ("false", false)] {
        let source = r#"
                module app;

                func root() -> Result<unit, unit>
                    when(true)
                    {
                        executes(total)
                        ensures(PROMISE)
                    }
                {
                    return Error(unit);
                }
            "#
        .replace("PROMISE", promise);

        bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}

#[test]
fn field_mutation_preserves_only_disjoint_entry_facts() {
    for (field, valid) in [("other", true), ("ready", false)] {
        let source = r#"
                module app;

                struct Flags
                {
                    mut ready: bool;
                    mut other: bool;
                }

                func update(pos mut value: Flags) -> Flags
                    requires(value.ready)
                    when(true)
                    {
                        ensures(result.ready)
                    }
                {
                    value.FIELD = false;
                    return value;
                }
            "#
        .replace("FIELD", field);

        bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}

#[test]
fn predicates_report_recursion_and_deep_nesting() {
    let chain = |levels: usize| {
        let nested = (1..levels)
            .map(|level| {
                format!(
                    "predicate p{level}(value: u32) = p{}(value);
",
                    level - 1
                )
            })
            .collect::<String>();

        format!(
            "predicate p0(value: u32) = value < 100;
{nested}predicate used(value: u32) = p{}(value);",
            levels - 1
        )
    };

    let limit = crate::SemanticAnalysisLimits::default().recursion_depth();

    let deep = DiagnosticKind::CheckingPredicateNestingLimitExceeded;
    let recursive = DiagnosticKind::CheckingRecursiveCondition;

    for (predicates, kind, reports) in [
        (chain(limit - 1), deep, 0),
        (chain(limit), deep, 1),
        (chain(limit + 20), deep, 1),
        (
            "predicate used(value: u32) = value == 0 || used(value - 1);".to_owned(),
            recursive,
            1,
        ),
        (
            "predicate used(value: u32) = value == 0 || other(value - 1);
predicate other(value: u32) = used(value);"
                .to_owned(),
            recursive,
            2,
        ),
    ] {
        let source = format!(
            "module app;
{predicates}
func checked(pos value: u32) requires(used(value)) {{}}"
        );

        let checked = compilation(&source);

        assert_eq!(
            checked
                .check_diagnostics()
                .iter()
                .map(bray_diagnostics::Diagnostic::kind)
                .collect::<Vec<_>>(),
            vec![kind; reports],
            "{source}",
        );

        if reports > 0 && kind == deep {
            bray_testing::assert_goal_state_diagnostic_kind(
                checked.check_diagnostics(),
                DiagnosticKind::CheckingPredicateNestingLimitExceeded,
            );
        }
    }
}

#[test]
fn contracts_report_conditions_that_depend_on_themselves() {
    for (declarations, expected) in [
        ("const func f(pos x: u32) -> u32 requires(f(x) > 0) { return x; }", vec!["f"]),
        (
            "const func f(pos x: u32) -> u32 ensures(f(x) == result) { return x; }",
            vec!["f"],
        ),
        (
            "const func f(pos x: u32) -> u32 requires(g(x) > 0) { return x; }
              const func g(pos x: u32) -> u32 requires(f(x) > 0) { return x; }",
            vec!["f", "g"],
        ),
        // The body of `g` uses `f`.
        (
            "const func f(pos x: u32) -> u32 requires(g(x) > 0) { return x; }
              const func g(pos x: u32) -> u32 { return f(x); }",
            vec!["f"],
        ),
        (
            "const func f(pos x: u32) -> u32 requires(valid(x)) { return x; }
              predicate valid(x: u32) = f(x) > 0;",
            vec!["f", "valid"],
        ),
        (
            "const func f(pos x: u32) -> u32 { return Owner(x).value; }
              struct Owner
              {
                  value: u32;

                  construct(pos value: u32) -> Self requires(f(value) > 0) { return { value = value }; }
              }",
            vec!["Owner"],
        ),
        (
            "const func f(pos x: u32) -> u32 requires(g(x) > 0 && h(x) > 0) { return x; }
              const func g(pos x: u32) -> u32 requires(f(x) > 0) { return x; }
              const func h(pos x: u32) -> u32 requires(g(x) > 0) { return x; }",
            vec!["f", "g"],
        ),
    ] {
        let source = format!(
            "module app;
{declarations}
func other(pos x: u32) {{ let y = f(x); }}"
        );

        let checked = compilation(&source);

        let reports = checked
            .check_diagnostics()
            .iter()
            .map(|diagnostic| (diagnostic.kind(), diagnostic.args().to_vec()))
            .collect::<Vec<_>>();

        let expected = expected
            .into_iter()
            .map(|name| {
                (
                    DiagnosticKind::CheckingRecursiveCondition,
                    vec![bray_diagnostics::DiagnosticArg::declaration_name(
                        bray_testing::diagnostic_name(&format!("app.{name}")),
                    )],
                )
            })
            .collect::<Vec<_>>();

        assert_eq!(reports, expected, "{source}");

        bray_testing::assert_goal_state_diagnostic_kind(
            checked.check_diagnostics(),
            DiagnosticKind::CheckingRecursiveCondition,
        );
    }
}

#[test]
fn equal_floating_point_numbers_can_still_differ() {
    for (ty, test, first, second, valid) in [
        ("u32", "left == right", "left / 2 == 3", "right / 2 == 3", true),
        ("char", "left == right", "left > other", "right > other", true),
        ("r64", "left == right", "left > 1.0", "right > 1.0", true),
        ("r64", "left == right", "left == 1.0", "right == 1.0", true),
        ("r64", "!(left != right)", "left == 1.0", "right == 1.0", true),
        ("r64", "left != right", "true", "left == right", false),
        (
            "r64",
            "left == right",
            "power(left, other) > 0.0",
            "power(left, other) > 0.0",
            true,
        ),
        ("c64", "left == right", "left == other", "right == other", true),
        // Neither comparison holds for NaN.
        ("u32", "!(left < right)", "true", "left >= right", true),
        ("char", "!(left < right)", "true", "left >= right", true),
        ("char", "left > 'b' && right <= 'a'", "true", "left > right", true),
        ("r64", "!(left < right)", "true", "left >= right", false),
        ("r64", "!(left <= 1.0)", "true", "left > 1.0", false),
        ("r64", "true", "true", "left == left", false),
        ("r64", "true", "true", "left <= left", false),
        // Both zeros are equal, but their powers can have opposite signs.
        (
            "r64",
            "left == right",
            "power(left, other) > 0.0",
            "power(right, other) > 0.0",
            false,
        ),
        (
            "r64",
            "left == 0.0",
            "power(0.0, other) > 0.0",
            "power(left, other) > 0.0",
            false,
        ),
        (
            "r64",
            "match left { case 0.0 { yield true; } case _ { yield false; } }",
            "power(0.0, other) > 0.0",
            "power(left, other) > 0.0",
            false,
        ),
        (
            "c64",
            "left == right",
            "power(left, other) == other",
            "power(right, other) == other",
            false,
        ),
    ] {
        let body = if ["r64", "c64"].contains(&ty) {
            "value ** exponent"
        } else {
            "value"
        };

        let source = format!(
            r#"
                module app;

                const func power(pos value: {ty}, pos exponent: {ty}) -> {ty}
                    executes(pure, total)
                {{
                    return {body};
                }}

                func checked(pos left: {ty}, pos right: {ty}, pos other: {ty})
                    requires({first})
                    ensures({second})
                {{
                    if {test} {{ return; }}

                    panic("the condition doesn't hold");
                }}
            "#
        );

        let checked = compilation(&source);

        let expected = (!valid).then_some(DiagnosticKind::CheckingPostconditionNotProven);

        assert_eq!(
            checked
                .check_diagnostics()
                .iter()
                .map(bray_diagnostics::Diagnostic::kind)
                .collect::<Vec<_>>(),
            expected.into_iter().collect::<Vec<_>>(),
            "{source}",
        );
    }
}

#[test]
fn proofs_can_follow_any_number_of_operations() {
    for (requirement, valid) in [("value > 200", true), ("value > 201", false)] {
        let source = format!(
            r#"
                module app;

                func required(pos value: i32)
                    requires({requirement})
                    executes(total)
                {{
                }}

                func caller(pos start: i32)
                    requires(start > 0 && start < 10)
                    executes(total)
                {{
                    let mut value = start;
                    {}
                    required(value);
                }}
            "#,
            "value = value + 1;
"
            .repeat(200)
        );

        assert_eq!(compilation(&source).check_diagnostics().is_empty(), valid, "{requirement}");
    }
}

#[test]
fn requirements_use_the_types_of_values_that_only_contracts_mention() {
    for (length, (ty, valid)) in ["span.length", "minimum()"]
        .into_iter()
        .flat_map(|length| [("u32", true), ("i32", false)].map(|case| (length, case)))
    {
        let source = format!(
            r#"
                module app;

                struct Span
                {{
                    length: {ty};
                }}

                const func minimum() -> {ty}
                {{
                    return 1;
                }}

                func required(pos span: &Span)
                    requires({length} > 0)
                    executes(total)
                {{
                }}

                func caller(pos span: &Span)
                    requires({length} != 0)
                    executes(total)
                {{
                    required(span);
                }}
            "#
        );

        assert_eq!(compilation(&source).check_diagnostics().is_empty(), valid, "{length}: {ty}");
    }
}

#[test]
fn contracts_report_calls_that_are_not_const() {
    for (clause, expected) in [
        ("requires", &[DiagnosticKind::CheckingExecutionGuaranteeNotProven][..]),
        (
            "ensures",
            &[
                DiagnosticKind::CheckingExecutionGuaranteeNotProven,
                DiagnosticKind::CheckingPostconditionNotProven,
            ],
        ),
    ] {
        let source = format!(
            r#"
                module app;

                func double(pos value: u32) -> u32
                    executes(pure, total)
                {{
                    return value;
                }}

                func checked(pos value: u32)
                    {clause}(double(value) > 3)
                {{
                }}
            "#
        );

        let checked = compilation(&source);

        assert_eq!(
            checked
                .check_diagnostics()
                .iter()
                .map(bray_diagnostics::Diagnostic::kind)
                .collect::<Vec<_>>(),
            expected,
            "{source}",
        );
    }
}

#[test]
fn numeric_entry_guards_use_checked_values() {
    for (argument, valid) in [("4", true), ("0", false)] {
        let source = r#"
                module app;

                func guarded(pos value: i32)
                    when(value > 0)
                    {
                        executes(total)
                    }
                {
                    if value > 0
                    {
                        return;
                    }

                    panic("outside domain");
                }

                func caller()
                    executes(total)
                {
                    guarded(ARGUMENT);
                }
            "#
        .replace("ARGUMENT", argument);

        bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}

#[test]
fn completion_evidence_composes_through_checked_operators() {
    let compilation = compilation(
        r#"
            module app;

            func leaf() -> bool
                when(true)
                {
                    ensures(result)
                }
            {
                return true;
            }

            func caller() -> bool
                when(true)
                {
                    ensures(!result)
                }
            {
                return !leaf();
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
fn completion_evidence_follows_the_returned_value_and_rejects_false_callee_promises() {
    for (returned, valid) in [("true", true), ("false", false)] {
        let source = r#"
                module app;

                func leaf() -> bool
                    when(true)
                    {
                        ensures(result)
                    }
                {
                    return RETURNED;
                }

                func caller() -> bool
                    when(true)
                    {
                        ensures(result)
                    }
                {
                    let first = leaf();
                    let moved = first;

                    return moved;
                }
            "#
        .replace("RETURNED", returned);

        bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}

#[test]
fn nonreturning_recursion_cannot_supply_a_runtime_completion_witness() {
    let compilation = compilation(
        r#"
            module app;

            func first() -> bool
                when(true)
                {
                    ensures(result)
                }
            {
                return second();
            }

            func second() -> bool
                when(true)
                {
                    ensures(result)
                }
            {
                return first();
            }
        "#,
    );

    // Partial correctness applies only to normal outcomes. This cycle has none,
    // so its completion claims supply no result to a caller and prove no termination.
    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );

    for name in ["first", "second"] {
        let dependencies = crate::compilation::result_dependencies::source_function_dependencies(&compilation, name);

        assert!(!dependencies.normal_completion());
    }
}

#[test]
fn mutation_invalidates_completion_evidence_at_the_changed_location() {
    let compilation = compilation(
        r#"
            module app;

            func leaf() -> bool
                when(true)
                {
                    ensures(result)
                }
            {
                return true;
            }

            func caller() -> bool
                when(true)
                {
                    ensures(result)
                }
            {
                let mut value = leaf();

                value = false;
                return value;
            }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingPostconditionNotProven,
    );
}

#[test]
fn callers_require_proven_callee_entry_guards() {
    for (argument, valid) in [("true", true), ("flag", false), ("false", false)] {
        let source = r#"
                module app;

                func guarded(pos flag: bool)
                    when(flag)
                    {
                        executes(total)
                    }
                {
                    if flag
                    {
                        return;
                    }

                    panic("unguarded input");
                }

                func caller(pos flag: bool)
                    executes(total)
                {
                    guarded(ARGUMENT);
                }
            "#
        .replace("ARGUMENT", argument);

        let compilation = compilation(&source);

        bray_testing::assert_diagnostic_free(compilation.check_diagnostics(), valid, &source);

        if !valid {
            let failure = compilation
                .check_diagnostics()
                .iter()
                .find(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingExecutionGuaranteeNotProven)
                .expect("the caller's guarantee cannot select the guarded callee");

            let label = failure
                .labels()
                .iter()
                .find(|label| label.kind() == bray_diagnostics::DiagnosticLabelKind::ExecutionProofFailure)
                .expect("the failed dependency retains its invocation");

            assert!(label.args().iter().any(|argument| matches!(
                argument.value(),
                bray_diagnostics::DiagnosticArgValue::ExecutionProofFailure(
                    bray_diagnostics::DiagnosticExecutionProofFailure::MissingEvidence
                )
            )));

            let span = label.span();

            assert_eq!(
                &source[usize::try_from(span.start().bytes()).expect("label start fits usize")
                    ..usize::try_from(span.end().bytes()).expect("label end fits usize")],
                format!("guarded({argument})")
            );
        }
    }
}

#[test]
fn a_changed_field_does_not_change_facts_about_its_previous_value() {
    for (prepare, promise, valid) in [
        ("", "result || limit >= 8", true),
        ("", "!result", false),
        ("if refill { fill(buffer); }", "!result", false),
    ] {
        let source = format!(
            r#"
                module app;

                struct Buffer
                {{
                    mut length: usize;
                }}

                extern func fill(pos buffer: &mut Buffer);

                func shortened(pos buffer: &mut Buffer, limit: usize, refill: bool) -> bool
                    requires(buffer.length == 8)
                    ensures({promise})
                {{
                    {prepare}

                    let previous = buffer.length;

                    if limit < buffer.length
                    {{
                        buffer.length = limit;
                    }}

                    return limit < previous;
                }}
            "#
        );

        assert_eq!(
            compilation(&source).check_diagnostics().is_empty(),
            valid,
            "{prepare} {promise}"
        );
    }
}

#[test]
fn calls_change_the_variables_that_start_as_a_constant_but_not_the_constant() {
    for (initial, other, valid) in [
        ("ACTIVE", "ACTIVE", false),
        ("ACTIVE", "right", false),
        ("N", "N", false),
        ("N", "right", false),
        ("T.MAX", "T.MAX", false),
        ("T.MAX", "right", false),
        ("ACTIVE", "left && ACTIVE == 259", true),
    ] {
        let source = format!(
            r#"
                module app;

                const ACTIVE: u32 = 259;

                trait Limit
                {{
                    const MAX: u32;
                }}

                extern func wait();

                extern func change(pos left: &mut u32, pos right: &mut u32);

                func unchanged<T, const N: u32>() -> bool
                    with(T: Limit)
                    ensures(result)
                {{
                    wait();

                    let mut left: u32 = {initial};
                    let mut right: u32 = {initial};

                    change(&mut left, &mut right);

                    return left == {other};
                }}
            "#
        );

        assert_eq!(compilation(&source).check_diagnostics().is_empty(), valid, "{initial} {other}");
    }
}

#[test]
fn flow_joins_keep_common_values_and_discard_conflicting_values() {
    for (alternative, valid) in [("true", true), ("false", false)] {
        let source = r#"
                module app;

                func joined(pos branch: bool) -> bool
                    when(true)
                    {
                        ensures(result)
                    }
                {
                    let mut value: bool = true;

                    if branch
                    {
                        value = true;
                    }
                    else
                    {
                        value = ALTERNATIVE;
                    }

                    return value;
                }
            "#
        .replace("ALTERNATIVE", alternative);

        bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
    }
}

#[test]
fn nested_and_overlapping_groups_hold_independently_of_order() {
    for clauses in [
        r#"
                when(left)
                {
                    ensures(result)
                    when(right)
                    {
                        executes(pure, total)
                    }
                }
                when(right)
                {
                    ensures(result)
                }
            "#,
        r#"
                when(right)
                {
                    ensures(result)
                }
                when(left)
                {
                    when(right)
                    {
                        executes(total, pure)
                    }
                    ensures(result)
                }
            "#,
    ] {
        let source = r#"
                module app;
                func either(pos left: bool, pos right: bool) -> bool
                    CLAUSES
                {
                    return left || right;
                }
            "#
        .replace("CLAUSES", clauses);

        let compilation = compilation(&source);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{source}: {:?}",
            compilation.check_diagnostics()
        );
    }
}

#[test]
fn conditional_execution_checks_only_the_promised_entry_domain() {
    let compilation = compilation(
        r#"
            module app;

            func guarded(pos flag: bool) -> bool
                when(flag)
                {
                    executes(pure, total)
                    ensures(result)
                }
            {
                if flag
                {
                    return true;
                }

                panic("outside promised domain");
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
fn guarded_postconditions_observe_exit_values_after_mutating_the_guard_input() {
    // The guard reads the entry value of `flag`. A postcondition can't mention the changed
    // owned input itself, so it observes the exit value through `result`.
    for (postcondition, valid) in [("!result", true), ("result", false)] {
        let source = r#"
                module app;

                func change(pos mut flag: bool) -> bool
                    when(flag)
                    {
                        executes(total)
                        ensures(POSTCONDITION)
                    }
                {
                    flag = false;
                    return flag;
                }
            "#
        .replace("POSTCONDITION", postcondition);

        let compilation = compilation(&source);

        bray_testing::assert_diagnostic_free(compilation.check_diagnostics(), valid, &source);

        if !valid {
            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                DiagnosticKind::CheckingPostconditionNotProven,
            );
        }
    }
}

#[test]
fn guarded_postconditions_without_execution_properties_are_checked() {
    let compilation = compilation(
        r#"
            module app;

            func invalid()
                when(true)
                {
                    ensures(false)
                } {}
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingPostconditionNotProven,
    );
}

#[test]
fn contract_assertions_check_their_entry() {
    for (prefix, entry, error) in [
        ("", r#"assert(value > 0, "positive")"#, None),
        ("", "assert(value > 0, none)", None),
        (
            "",
            "assert(value > 0, label)",
            Some(DiagnosticKind::CheckingContractAssertionMessageNotLiteral),
        ),
        (
            "trusted predicate admitted(value: i32);",
            "assert(trusted admitted(value))",
            Some(DiagnosticKind::CheckingContractAssertionNotCheckable),
        ),
    ] {
        let source = format!(
            r#"
                trusted module app;

                {prefix}

                func select(pos value: i32, pos label: string)
                    requires({entry}) {{}}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), error, &source);
    }
}

#[test]
fn guards_reject_assertions() {
    // Only a whole `requires` or `ensures` entry can be asserted. An assertion in a guard can
    // panic, so the guard isn't a total predicate.
    for (guard, error) in [
        ("value > 0", None),
        ("assert(value > 0)", Some(DiagnosticKind::CheckingExecutionGuaranteeNotProven)),
    ] {
        let contract = format!("when({guard}) {{ ensures(result > 0) }}");

        for declaration in [
            format!("func select(pos value: i32) -> i32 {contract} {{ return 1; }}"),
            format!("func root() {{ let select = lambda(pos value: i32) -> i32 {contract} {{ return 1; }}; }}"),
            format!("callable Select = func(pos value: i32) -> i32 {contract}; func root(pos select: Select) {{}}"),
        ] {
            let source = format!("module app; {declaration}");

            bray_testing::assert_goal_state_diagnostic_outcome(
                compilation(&source).check_diagnostics(),
                error,
                &source,
            );
        }
    }
}

#[test]
fn condition_spelling_does_not_distinguish_asserted_callable_types() {
    // A mutable borrow requires identical callable types. Only an explicit message belongs to
    // an assertion, so the spelling of its condition doesn't change the type.
    for (spelling, error) in [
        ("assert(value>0)", None),
        ("assert(value > // positive\n 0)", None),
        ("assert(value > 0, none)", None),
        (
            r#"assert(value > 0, "positive")"#,
            Some(DiagnosticKind::CheckingIncompatibleExpressionType),
        ),
    ] {
        let source = format!(
            r#"
                module app;

                callable Spaced = func(pos value: i32) -> i32
                    requires(assert(value > 0));

                callable Spelled = func(pos value: i32) -> i32
                    requires({spelling});

                func rebind(pos spelled: &mut Spelled)
                {{
                    let spaced: &mut Spaced = spelled;
                }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), error, &source);
    }
}

#[test]
fn postconditions_do_not_grant_rebinding_borrowed_parameters() {
    let source = r#"
            module app;

            func pick(pos mut r: &[u8], pos other: &[u8]) -> unit
                requires(other.length() == 0)
                ensures(r.length() == 0)
            {
                r = other;
            }
        "#;

    bray_testing::assert_goal_state_diagnostic_outcome(
        compilation(source).check_diagnostics(),
        Some(DiagnosticKind::CheckingMissingMutationAuthority),
        source,
    );
}

#[test]
fn unproven_asserted_postconditions_are_not_total_for_callers() {
    // A failed check panics, so a caller is total only when the callee proves the entry.
    for (echo, error) in [
        ("", Some(DiagnosticKind::CheckingExecutionGuaranteeNotProven)),
        ("requires(v > 0)", None),
    ] {
        for caller in [
            "func total() -> i32 executes(total) { return echo(1); }",
            "func checked(pos v: i32) -> i32 requires(v > 0 && echo(v) > 0) { return v; }",
            "predicate positive(v: i32) = v > 0 && echo(v) > 0;",
        ] {
            let source = format!(
                r#"
                    module app;

                    const func echo(pos v: i32) -> i32
                        {echo}
                        ensures(assert(result > 0))
                    {{
                        return v;
                    }}

                    {caller}
                "#
            );

            bray_testing::assert_goal_state_diagnostic_outcome(
                compilation(&source).check_diagnostics(),
                error,
                &source,
            );
        }
    }
}

#[test]
fn proven_asserted_postconditions_hold_for_callers() {
    let source = r#"
            module app;

            func positive(pos value: i32) -> i32
                requires(value > 0)
                ensures(assert(result > 0, "positive"))
            {
                return value;
            }

            func caller(pos value: i32) -> i32
                requires(value > 0)
                ensures(result > 0)
            {
                return positive(value);
            }
        "#;

    bray_testing::assert_goal_state_diagnostic_outcome(compilation(source).check_diagnostics(), None, source);
}

#[test]
fn total_bodies_prove_their_asserted_postconditions() {
    let not_proven = Some(DiagnosticKind::CheckingPostconditionNotProven);

    for (contract, error) in [
        ("ensures(assert(result > 1))", None),
        ("executes(total) ensures(assert(result > 1))", not_proven),
        // The entry must hold wherever both guards hold.
        (
            "when(value > 5) { executes(total) } when(value < 10) { ensures(assert(result > 1)) }",
            None,
        ),
        (
            "when(value >= 0) { executes(total) } when(value < 10) { ensures(assert(result > 1)) }",
            not_proven,
        ),
    ] {
        let source = format!(
            r#"
                module app;

                func select(pos value: i32) -> i32
                    {contract}
                {{
                    return value;
                }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), error, &source);
    }
}

#[test]
fn anonymous_asserted_postconditions_hold_for_callers_unless_total() {
    for (properties, error) in [
        ("", None),
        ("executes(total)", Some(DiagnosticKind::CheckingPostconditionNotProven)),
    ] {
        // The caller relies on the entry that the lambda checks before it returns.
        let source = format!(
            r#"
                module app;

                func caller(pos value: i32) -> i32
                    ensures(result > 0)
                {{
                    let pick = lambda(pos value: i32) -> i32
                        ensures(assert(result > 0, "positive"))
                        {properties}
                    {{
                        return value;
                    }};

                    return pick(value);
                }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), error, &source);
    }
}

#[test]
fn constant_calls_reject_false_asserted_requirements() {
    for (argument, error) in [
        ("2", None),
        ("0", Some(DiagnosticKind::CheckingConstantCallRequirementNotProven)),
    ] {
        let source = format!(
            r#"
                module app;

                const func half(pos value: i32) -> i32
                    requires(assert(value > 0, "positive"))
                {{
                    return value / 2;
                }}

                const VALUE: i32 = half({argument});
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), error, &source);
    }
}

#[test]
fn constant_calls_reject_false_asserted_postconditions() {
    for (call, error) in [
        ("echo(2)", None),
        ("echo(0)", Some(DiagnosticKind::CheckingConstantCallPostconditionFailed)),
        // The check runs only when the guard holds at entry.
        ("pick(false, 0)", None),
        ("pick(true, 0)", Some(DiagnosticKind::CheckingConstantCallPostconditionFailed)),
    ] {
        let source = format!(
            r#"
                module app;

                const func echo(pos value: i32) -> i32
                    ensures(assert(result > 0, "positive"))
                {{
                    return value;
                }}

                const func pick(pos flag: bool, pos value: i32) -> i32
                    when(flag) {{ ensures(assert(result > 0)) }}
                {{
                    return value;
                }}

                const VALUE: i32 = {call};
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), error, &source);
    }
}

#[test]
fn constant_calls_evaluate_inner_guards_only_where_outer_guards_hold() {
    let failed = Some(DiagnosticKind::CheckingConstantCallPostconditionFailed);

    // The inner guard divides by the input, so it is defined only where the outer guard holds.
    for (argument, error) in [("0", None), ("20", None), ("5", failed)] {
        let source = format!(
            r#"
                module app;

                const func pick(pos divisor: i32) -> i32
                    when(divisor != 0) {{ when(10 / divisor > 1) {{ ensures(assert(result > 0)) }} }}
                {{
                    return 0;
                }}

                const VALUE: i32 = pick({argument});
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), error, &source);
    }
}

#[test]
fn constant_calls_reject_false_asserted_lambda_postconditions() {
    let failed = Some(DiagnosticKind::CheckingConstantCallPostconditionFailed);

    for (arguments, error) in [
        ("false, 2", None),
        ("false, 0", failed),
        // The check runs only when the guard holds at entry.
        ("true, 0", None),
        ("true, -1", failed),
    ] {
        let source = format!(
            r#"
                module app;

                const VALUE: i32 = (const lambda(pos lenient: bool, pos value: i32) -> i32
                    ensures(assert(result >= 0))
                    when(!lenient) {{ ensures(assert(result > 0, "positive")) }}
                {{
                    return value;
                }})({arguments});
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), error, &source);
    }
}

#[test]
fn constant_callable_bodies_check_asserted_lambda_postconditions() {
    let failed = Some(DiagnosticKind::CheckingConstantCallPostconditionFailed);

    for (argument, error) in [("2", None), ("0", failed)] {
        let source = format!(
            r#"
                module app;

                const func outer(pos value: i32) -> i32
                {{
                    return (const lambda(pos v: i32) -> i32
                        ensures(assert(result > 0, "positive"))
                    {{
                        return v;
                    }})(value);
                }}

                const VALUE: i32 = outer({argument});
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), error, &source);
    }
}

/// Returns the source of the related locations of kind `origin` and the rendered notes of the
/// `kind` diagnostic that `source` reports.
fn contract_failure(
    source: &str,
    kind: DiagnosticKind,
    origin: bray_diagnostics::DiagnosticRelatedLocationKind,
) -> (Vec<String>, Vec<String>) {
    let compilation = compilation(source);
    let diagnostics = compilation.check_diagnostics();

    bray_testing::assert_goal_state_diagnostic_outcome(diagnostics, Some(kind), source);

    let failure = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.kind() == kind)
        .unwrap_or_else(|| panic!("{diagnostics:#?}"));

    let origins = failure
        .related_locations()
        .iter()
        .filter(|location| location.kind() == origin)
        .map(|location| source[location.span().range().to_usize_range().expect("source range fits host")].to_owned())
        .collect();

    let rendered = bray_messages::DiagnosticRenderer::english().render(failure);

    (origins, rendered.notes().iter().map(|note| note.message().to_owned()).collect())
}

#[test]
fn failed_constant_postconditions_point_at_their_entry() {
    let entry = r#"assert(result > 0, "positive")"#;

    let source = format!(
        r#"
            module app;

            const func echo(pos value: i32) -> i32
                ensures({entry})
            {{
                return value;
            }}

            const VALUE: i32 = echo(0);
        "#
    );

    let (origins, notes) = contract_failure(
        &source,
        DiagnosticKind::CheckingConstantCallPostconditionFailed,
        bray_diagnostics::DiagnosticRelatedLocationKind::PostconditionOrigin,
    );

    // The entry's message shows at its origin.
    assert_eq!((origins, notes), (vec![entry.to_owned()], Vec::new()));
}

#[test]
fn failed_constant_postconditions_without_a_message_name_their_condition() {
    let source = r#"
            module app;

            const func echo(pos value: i32) -> i32
                ensures(assert(result > 0))
            {
                return value;
            }

            const VALUE: i32 = echo(0);
        "#;

    let (origins, notes) = contract_failure(
        source,
        DiagnosticKind::CheckingConstantCallPostconditionFailed,
        bray_diagnostics::DiagnosticRelatedLocationKind::PostconditionOrigin,
    );

    assert_eq!(origins, ["assert(result > 0)"]);
    assert_eq!(notes, ["the asserted condition `(result > 0)` is false"]);
}

#[test]
fn failed_lambda_postconditions_in_constant_callable_bodies_point_at_their_entry() {
    let source = r#"
            module app;

            const func outer(pos value: i32) -> i32
            {
                return (const lambda(pos v: i32) -> i32
                    ensures(assert(result > 0))
                {
                    return v;
                })(value);
            }

            const VALUE: i32 = outer(0);
        "#;

    let (origins, notes) = contract_failure(
        source,
        DiagnosticKind::CheckingConstantCallPostconditionFailed,
        bray_diagnostics::DiagnosticRelatedLocationKind::PostconditionOrigin,
    );

    assert_eq!(origins, ["assert(result > 0)"]);
    assert_eq!(notes, ["the asserted condition `(result > 0)` is false"]);
}

#[test]
fn constant_calls_evaluate_predicates_in_their_requirements() {
    let unproven = Some(DiagnosticKind::CheckingConstantCallRequirementNotProven);

    for (argument, error) in [("1", None), ("0", unproven)] {
        let source = format!(
            r#"
                module app;

                predicate positive(value: i32) = value > 0;

                const func check(pos value: i32) -> i32
                    requires(positive(value = value))
                {{
                    return value;
                }}

                const VALUE: i32 = check({argument});
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), error, &source);
    }
}

#[test]
fn failed_lambda_postconditions_in_contracts_defaults_and_predicates_point_at_their_entry() {
    let lambda = "(const lambda(pos v: i32) -> i32 ensures(assert(result > 0)) { return v; })";

    for declarations in [
        // The requirement applies the lambda.
        format!("const func check(pos value: i32) -> i32 requires({lambda}(value) > 0) {{ return value; }}"),
        // The default applies it.
        format!("const func check(pos value: i32, extra: i32 = {lambda}(0)) -> i32 {{ return value + extra; }}"),
        // The predicate applies it.
        format!(
            "predicate positive(value: i32) = {lambda}(value) > 0;
            const func check(pos value: i32) -> i32 requires(positive(value = value)) {{ return value; }}"
        ),
    ] {
        let source = format!(
            r#"
                module app;

                {declarations}

                const VALUE: i32 = check(0);
            "#
        );

        let (origins, notes) = contract_failure(
            &source,
            DiagnosticKind::CheckingConstantCallPostconditionFailed,
            bray_diagnostics::DiagnosticRelatedLocationKind::PostconditionOrigin,
        );

        assert_eq!(origins, ["assert(result > 0)"], "{source}");
        assert_eq!(notes, ["the asserted condition `(result > 0)` is false"], "{source}");
    }
}

#[test]
fn failed_constant_requirements_without_a_message_name_their_condition() {
    let source = r#"
            module app;

            const func half(pos value: i32) -> i32
                requires(assert(value > 0))
            {
                return value / 2;
            }

            const VALUE: i32 = half(0);
        "#;

    let (origins, notes) = contract_failure(
        source,
        DiagnosticKind::CheckingConstantCallRequirementNotProven,
        bray_diagnostics::DiagnosticRelatedLocationKind::RequirementOrigin,
    );

    assert_eq!(origins, ["assert(value > 0)"]);

    assert_eq!(
        notes,
        [
            "supply constant arguments that satisfy the selected callable's requires(...) clauses",
            "the asserted condition `(value > 0)` is false",
        ]
    );
}

#[test]
fn constant_callable_bodies_prove_asserted_lambda_requirements() {
    // A constant callable can't check a requirement at runtime, so even an asserted one
    // must hold at each call in its body. Both kinds of requirement fail the same way.
    for (requirement, valid) in [
        ("v > 0", true),
        ("assert(v > 0)", true),
        ("v > 5", false),
        ("assert(v > 5)", false),
    ] {
        let source = format!(
            r#"
                module app;

                const func outer(pos value: i32) -> i32
                    requires(value > 1)
                {{
                    return (const lambda(pos v: i32) -> i32
                        requires({requirement})
                    {{
                        return v;
                    }})(value);
                }}
            "#
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(DiagnosticKind::CheckingRequirementNotProven),
            &source,
        );

        if valid {
            continue;
        }

        let [failure] = diagnostics
            .by_kind(DiagnosticKind::CheckingRequirementNotProven)
            .collect::<Vec<_>>()[..]
        else {
            panic!("only the call is rejected: {diagnostics:#?}");
        };

        let rendered = bray_messages::DiagnosticRenderer::english().render(failure);
        let labels = rendered.labels().iter().map(|label| label.message()).collect::<Vec<_>>();
        let notes = rendered.notes().iter().map(|note| note.message()).collect::<Vec<_>>();

        assert_eq!(
            rendered.message(),
            "cannot establish call requirement `(value > 5)`",
            "{requirement}"
        );

        assert_eq!(labels, ["the required condition is not established here"], "{requirement}");

        assert_eq!(
            notes,
            [
                "this body is evaluated at compile time, so it can't check a requirement, even an asserted one. Establish the condition first, for example with a branch, or require it in the enclosing declaration"
            ],
            "{requirement}"
        );
    }
}

#[test]
fn postcondition_guards_read_inputs_at_entry() {
    // Each body changes what its guard reads before one of its returns. The guard
    // holds at entry exactly when the body returns zero.
    let entry_guard = [
        ("pos mut n: i32", "n == 0", "if n == 0 { return 0; } n = 0; return 1;"),
        ("pos x: &mut i32", "x == 0", "if x == 0 { return 0; } x = 0; return 1;"),
    ];

    // Each body returns one when its guard holds at entry, after making the guard false.
    let changed_guard = [
        ("pos mut n: i32", "n == 0", "if n == 0 { n = 1; return 1; } return 0;"),
        ("pos x: &mut i32", "x == 0", "if x == 0 { x = 1; return 1; } return 0;"),
    ];

    for (cases, error) in [
        (entry_guard, None),
        (changed_guard, Some(DiagnosticKind::CheckingPostconditionNotProven)),
    ] {
        for (parameter, guard, body) in cases {
            let callable = format!("({parameter}) -> i32 when({guard}) {{ ensures(result == 0) }} {{ {body} }}");

            for source in [
                format!("module app; func select{callable}"),
                format!("module app; func root() {{ let select = lambda{callable}; }}"),
            ] {
                bray_testing::assert_goal_state_diagnostic_outcome(
                    compilation(&source).check_diagnostics(),
                    error,
                    &source,
                );
            }
        }
    }
}

#[test]
fn short_circuit_results_preserve_returned_predicate_meaning() {
    for (condition, returned, valid) in [
        (
            "!state.open && state.input == 0 && state.output == 0",
            "!state.open && state.input == 0 && state.output == 0",
            true,
        ),
        (
            "state.open || state.input != 0 || state.output != 0",
            "state.open || state.input != 0 || state.output != 0",
            true,
        ),
        (
            "!state.open && state.input == 0 && state.output == 0",
            "!state.open && state.input == 0",
            false,
        ),
    ] {
        let compilation = compilation(&format!(
            r#"
                module app;

                struct State
                {{
                    mut open: bool;
                    mut input: u64;
                    mut output: u64;
                }}

                predicate complete(state: &State) = {condition};

                func inspect(pos state: &State) -> bool
                    executes(pure, total)
                    ensures(result == complete(state = state))
                {{
                    return {returned};
                }}
            "#
        ));

        let diagnostics = compilation.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(DiagnosticKind::CheckingPostconditionNotProven),
            condition,
        );
    }
}
