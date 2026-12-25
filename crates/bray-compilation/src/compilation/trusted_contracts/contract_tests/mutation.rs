use super::fixtures::standard_library;
use crate::test_support::{FixtureCases, compilation};
use bray_diagnostics::DiagnosticKind;

#[test]
fn sibling_writes_preserve_stored_shared_reference_evidence() {
    let cases = [
        ("", "access.lease", true),
        ("access.payload = none;", "access.lease", true),
        ("let value = std.memory.take<u64>(&mut access.payload);", "access.lease", true),
        ("access.lease = other;", "access.lease", false),
        ("selected = other;", "selected", false),
    ];

    let sources = cases.map(|(mutation, observed, _)| {
        format!(
            r#"
            trusted module app;

            using std.memory;

            struct Marker
            {{
            }}

            struct Lease
            {{
                acquisition: Marker;
            }}

            struct Access
            {{
                mut lease: &Lease;
                mut payload: u64?;
            }}

            trusted predicate live(owner: &Marker);

            func observe(pos lease: &Lease)
                requires(trusted live(owner = &lease.acquisition))
                executes(pure, total)
            {{
            }}

            trusted func caller(pos access: &mut Access, pos mut selected: &Lease, pos other: &Lease)
                requires(
                    trusted live(owner = &access.lease.acquisition),
                    trusted live(owner = &selected.acquisition)
                )
            {{
                trusted observe(selected);
                {mutation}
                observe({observed});
            }}
        "#
        )
    });

    let fixture = FixtureCases::new(&standard_library(), sources);

    for (case, (_, observed, valid)) in cases.into_iter().enumerate() {
        let source = fixture.source(case);
        let source_id = fixture.function_body_key(case, "caller").source().source_id();
        let checked = fixture.function_lowering(case, "caller");
        let expected = (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven);

        bray_testing::assert_goal_state_diagnostic_outcome(checked.diagnostics(), expected, source);

        if !valid {
            assert!(
                checked.diagnostics().iter().any(|diagnostic| {
                    diagnostic.kind() == DiagnosticKind::CheckingTrustedObligationNotProven
                        && super::fixtures::diagnostic_at_call(
                            fixture.compilation(),
                            diagnostic,
                            source_id,
                            source,
                            &format!("observe({observed})"),
                        )
                }),
                "replacement must reject the final observation: {:#?}",
                checked.diagnostics()
            );
        }
    }
}

#[test]
fn sibling_mutation_preserves_a_returned_component_witness() {
    for (mutation, valid) in [
        ("", true),
        ("access.payload = 1;", true),
        ("access.lease.active = false;", false),
    ] {
        let source = format!(
            r#"
            trusted module app;
            trusted predicate live(value: &Lease);
            struct Lease
            {{
                mut active: bool;
            }}
            struct Access
            {{
                mut payload: u64;
                mut lease: Lease;
            }}
            trusted func acquire() -> Access
                ensures(trusted live(&result.lease))
            {{
                return
                {{
                    payload = 0, lease =
                    {{
                        active = true
                    }}
                }};
            }}
            func observe(pos lease: &Lease)
                requires(trusted live(lease))
                ensures(trusted live(lease)) executes(pure, total) {{}}
            func caller()
            {{
                let mut access = acquire();
                trusted observe(&access.lease);
                {mutation}
                trusted observe(&access.lease);
            }}
            "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
            &source,
        );
    }
}

#[test]
fn extracted_fields_survive_sibling_extraction_and_parent_replacement() {
    let cases = [
        ("let right = trusted take_marker(pair, true); consume_marker(right);", true),
        ("pair.* = replacement;", true),
        ("trusted change_owner(&mut left);", false),
    ];

    let sources = cases.map(|(continuation, _)| {
        format!(
            r#"
            trusted module app;
            using std.memory;

            @layout(c)
            struct Marker
            {{
            }}

            callable Enter = @abi(c) trusted func(pos owner: Owner) -> Owner
                requires(trusted acquired(owner = &owner.marker))
                ensures(trusted acquired(owner = &result.marker));

            @layout(c)
            struct Owner
            {{
                marker: Marker;
                bind: Enter;
            }}

            struct Pair
            {{
                mut left: Owner?;
                mut right: Owner?;
            }}

            trusted predicate acquired(owner: &Marker);

            const func present_owner(pos owner: &(Owner?)) -> &Owner
                requires(owner matches ?_)
                executes(pure, total)
            {{
                return match owner
                {{
                    case ?value
                    {{
                        yield &value;
                    }}
                    case none
                    {{
                        panic("missing owner");
                    }}
                }};
            }}

            predicate optional_owner(owner: &(Owner?)) = owner matches none || acquired(owner = &present_owner(owner).marker);

            @link(name = "native")
            @symbol(name = "change_owner")
            extern trusted func change_owner(pos owner: &mut(Owner?));

            func consume_marker(pos marker: Owner?)
                requires(trusted optional_owner(owner = &marker))
            {{
            }}

            trusted func take_marker(pos pair: &mut Pair, pos right: bool) -> Owner?
                requires(trusted optional_owner(owner = &pair.left), trusted optional_owner(owner = &pair.right))
                ensures(
                    trusted optional_owner(owner = &result),
                    trusted optional_owner(owner = &pair.left),
                    trusted optional_owner(owner = &pair.right)
                )
            {{
                if right
                {{
                    return std.memory.replace<(Owner?)>(&mut pair.right, none);
                }}

                return std.memory.replace<(Owner?)>(&mut pair.left, none);
            }}

            trusted func caller(pos pair: &mut Pair, pos replacement: Pair)
                requires(trusted optional_owner(owner = &pair.left), trusted optional_owner(owner = &pair.right))
            {{
                let mut left = trusted take_marker(pair, false);
                {continuation}
                consume_marker(left);
            }}
        "#
        )
    });

    let fixture = FixtureCases::new(&standard_library(), sources);

    for (case, (continuation, valid)) in cases.into_iter().enumerate() {
        let checked = fixture.function_lowering(case, "caller");

        bray_testing::assert_goal_state_diagnostic_outcome(
            checked.diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
            continuation,
        );
    }
}

#[test]
fn replacement_guarantees_follow_the_remaining_partition() {
    for (moved, valid) in [("interference", true), ("producer", false)] {
        let source = format!(
            r#"
            trusted module app;
            trusted predicate ready();
            struct Producer
            {{
                tag: u8;
                trusted destruct() ensures(trusted ready()) executes(total) {{}}
            }}
            struct Interference
            {{
                tag: u8;
                destruct() executes(total) {{}}
            }}
            struct Pair
            {{
                interference: Interference;
                producer: Producer;
            }}
            func observe()
                requires(trusted ready())
                executes(pure, total)
            {{
            }}
            func caller(pos mut value: Pair, pos replacement: Pair)
            {{
                let moved = value.{moved};
                value = replacement;
                trusted observe();
            }}
        "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
            &source,
        );
    }
}

#[test]
fn input_postconditions_retain_the_complete_owner_after_replacement() {
    for (input, replacement, subject) in [
        ("Parent", "replace_child(&mut parent)", "parent.child"),
        ("Child", "replace_root(&mut parent)", "parent"),
    ] {
        for (output, expression, valid) in [
            ("Child", subject.to_owned(), true),
            ("Marker", format!("{subject}.marker"), false),
        ] {
            let source = format!(
                r#"
                trusted module app;
                struct Marker
                {{
                }}
                struct Child
                {{
                    marker: Marker;
                    number: u32;
                }}
                struct Parent
                {{
                    mut child: Child;
                }}
                trusted predicate held(marker: &Marker);
                trusted func replace_child(pos parent: &mut Parent)
                    ensures(trusted held(marker = &parent.child.marker))
                {{
                    parent.child = Child
                    {{
                        marker = Marker {{}}, number = 0
                    }};
                }}
                @link(name = "native")
                @symbol(name = "replace_root")
                extern trusted func replace_root(pos child: &mut Child)
                    ensures(trusted held(marker = &child.marker));
                func caller(pos mut parent: {input}) -> {output}
                {{
                    {replacement};
                    return {expression};
                }}
            "#
            );

            bray_testing::assert_goal_state_diagnostic_outcome(
                compilation(&source).check_diagnostics(),
                (!valid).then_some(DiagnosticKind::CheckingTrustedWitnessTransferNotProven),
                &source,
            );
        }
    }
}

#[test]
fn field_mutation_preserves_only_independent_carrier_observations() {
    for (ty, result, input, valid) in [
        ("Marker", "&result.marker", "&guard.marker", true),
        ("Guard", "&result", "guard", false),
    ] {
        for mutation in [
            "guard.payload = true;",
            "if flag { guard.payload = true; }",
            "if flag { guard.payload = true; } else { guard.payload = false; }",
        ] {
            let source = format!(
                r#"
            trusted module app;
            struct Marker
            {{
            }}
            struct Guard
            {{
                marker: Marker;
                mut payload: bool;
            }}
            trusted predicate held(value: &{ty});
            trusted func acquire() -> Guard
                ensures(trusted held({result})) executes(pure, total)
            {{
                return
                {{
                    marker = Marker {{}}, payload = false
                }};
            }}
            func observe(pos guard: &Guard)
                requires(trusted held({input})) executes(pure, total) {{}}
            func caller(pos flag: bool)
            {{
                let mut guard = acquire();
                {mutation}
                trusted observe(&guard);
            }}
        "#
            );

            bray_testing::assert_goal_state_diagnostic_outcome(
                compilation(&source).check_diagnostics(),
                (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
                &source,
            );
        }
    }
}

#[test]
fn joined_mutated_values_do_not_inherit_their_entry_contents() {
    for (mutation, valid) in [
        ("if flag { value.ready = false; }", false),
        ("if flag { value.ready = false; } else { value.ready = false; }", false),
        ("if flag { value.ready = true; }", true),
    ] {
        let source = format!(
            r#"
            module app;
            @copy struct State
            {{
                mut ready: bool;
            }}
            func make() -> State
                ensures(result.ready)
            {{
                return
                {{
                    ready = true
                }};
            }}
            func update(pos flag: bool) -> State
                ensures(result.ready)
            {{
                let mut value = make();
                {mutation}
                return value;
            }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, &source);
    }
}

#[test]
fn input_referent_mutations_preserve_only_proven_disjoint_component_witnesses() {
    for (mutated, right_type, field, valid) in [
        ("left", "&mut Pair", "first", true),
        ("right", "&mut Pair", "first", true),
        ("left", "&mut Pair", "second", false),
        ("right", "&mut Pair", "second", true),
        // Two active mutable borrows don't overlap, so what `right` reaches through its inner borrow isn't `left`.
        ("right", "&mut (&mut Pair)", "first", true),
    ] {
        let source = format!(
            r#"
            trusted module app;
            struct Cell
            {{
                mut value: bool;
            }}
            struct Pair
            {{
                mut first: Cell;
                mut second: Cell;
            }}
            trusted predicate held(value: &Cell);
            func observe(pos value: &Cell)
                requires(trusted held(value)) executes(pure, total) {{}}
            func caller(pos left: &mut Pair, pos right: {right_type})
                requires(trusted held(&left.second))
            {{
                {mutated}.{field}.value = false;
                trusted observe(&left.second);
            }}
        "#
        );

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
            &source,
        );
    }
}
