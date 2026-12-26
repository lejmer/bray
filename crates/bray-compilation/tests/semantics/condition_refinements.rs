use crate::test_support::{compilation, source_callable_body_key};
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_outcome;

#[test]
fn payload_field_access_accepts_a_proven_active_variant() {
    for body in [
        "if shape matches Circle(..) { return shape.radius; } return 0;",
        "if !(shape matches Circle(..)) { return 0; } return shape.radius;",
        "if shape matches Circle(..) && shape.radius > 2 { return 1; } return 0;",
        "if shape matches Circle(..) { shape.radius = 3; } return 0;",
        "return match shape { case Circle(..) { yield shape.radius; } case Square(..) { yield shape.side; } case Cube(..) { yield 0; } };",
    ] {
        let source = shape_source(body);
        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert!(diagnostics.is_empty(), "{source}: {diagnostics:#?}");

        let lowered = compilation
            .lowered_unit(source_callable_body_key(&compilation))
            .expect("accepted payload access must lower successfully");

        assert!(lowered.value().is_some(), "{source}: {lowered:?}");
    }
}

#[test]
fn payload_field_access_requires_a_proven_active_variant() {
    for (body, expected) in [
        (
            "if shape matches Square(..) { shape.side = 3; } return 0;",
            DiagnosticKind::CheckingMissingMutationAuthority,
        ),
        ("return shape.radius;", DiagnosticKind::CheckingInactiveUnionPayload),
        (
            "if shape matches Square(..) { return shape.radius; } return 0;",
            DiagnosticKind::CheckingInactiveUnionPayload,
        ),
        (
            "if shape matches Circle(..) { shape = Square(side = 1, depth = 1); return shape.radius; } return 0;",
            DiagnosticKind::CheckingInactiveUnionPayload,
        ),
        (
            "if shape matches Square(..) { return shape.depth; } return 0;",
            DiagnosticKind::BindingAmbiguousName,
        ),
        ("return Shape.radius;", DiagnosticKind::CheckingNoApplicableCandidate),
    ] {
        let compilation = compilation(&shape_source(body));

        bray_testing::assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), expected);
    }
}

#[test]
fn patterns_prove_what_the_parts_of_a_constant_hold() {
    for body in [
        "return FLAGS[1] matches ?false;",
        "let flags: [bool?; 2] = FLAGS; return flags[1] matches ?false;",
        "return PAIR.0 matches ?false;",
        "match HOLDER.flag { case none { return false; } case ?flag { return flag; } }",
        "match CONTENT.0 { case .Empty { return false; } case .Full(number) { return number == 3; } }",
    ] {
        let source = format!(
            r"
            module app;

            struct Holder
            {{
                flag: bool?;
            }}

            union Content
            {{
                Empty;
                Full(pos number: i32);
            }}

            const FLAGS: [bool?; 2] = [none, false];
            const PAIR: (bool?, i32) = (false, 1);
            const HOLDER: Holder = {{ flag = false }};
            const CONTENT: (Content, i32) = (Content.Full(3), 1);

            func inspect() -> bool
            {{
                {body}
            }}

            func main() {{}}
            "
        );

        let compilation = compilation(&source);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{body}: {:#?}",
            compilation.check_diagnostics()
        );
    }
}

#[test]
fn pattern_bindings_end_when_the_matched_storage_no_longer_holds_the_value() {
    for (body, expected) in [
        ("if let ?item = holder.boxed { return item.id; } return 0;", None),
        (
            "if let ?item = holder.boxed { let id = item.id; holder.boxed = none; return id; } return 0;",
            None,
        ),
        (
            "if let ?item = holder.boxed { holder.other = none; return item.id; } return 0;",
            None,
        ),
        (
            "if let ?item = holder.direct { holder.direct = none; return item.id; } return 0;",
            Some(DiagnosticKind::CheckingAbsentNullableValue),
        ),
        (
            "if let ?item = holder.boxed { holder.boxed = none; return item.id; } return 0;",
            Some(DiagnosticKind::CheckingAbsentNullableValue),
        ),
        (
            "if let ?item = holder.boxed { clear(holder); return item.id; } return 0;",
            Some(DiagnosticKind::CheckingAbsentNullableValue),
        ),
        (
            "while let ?mut item = holder.boxed { holder.boxed = none; item.id = 1; } return 0;",
            Some(DiagnosticKind::CheckingAbsentNullableValue),
        ),
        (
            "if let ?mut item = holder.boxed { item.id = { holder.boxed = none; yield 1; }; } return 0;",
            Some(DiagnosticKind::CheckingAbsentNullableValue),
        ),
        (
            "if let .Boxed(item = item) = holder.content { return item.id; } return 0;",
            None,
        ),
        (
            "if let .Boxed(item = item) = holder.content { holder.content = .Empty; return item.id; } return 0;",
            Some(DiagnosticKind::CheckingInactiveUnionPayload),
        ),
        (
            "if let .Boxed(item = item) = holder.content { clear(holder); return item.id; } return 0;",
            Some(DiagnosticKind::CheckingInactiveUnionPayload),
        ),
    ] {
        let source = format!(
            r"
            module app;

            struct Item
            {{
                mut id: i32;
            }}

            union Content
            {{
                Boxed(mut item: box Item);
                Empty;
            }}

            struct Holder
            {{
                mut direct: Item?;
                mut boxed: (box Item)?;
                mut other: (box Item)?;
                mut content: Content;
            }}

            func clear(pos holder: &mut Holder)
            {{
                holder.boxed = none;
                holder.content = .Empty;
            }}

            func read(pos holder: &mut Holder) -> i32
            {{
                {body}
            }}
            "
        );

        let compilation = compilation(&source);

        assert_goal_state_diagnostic_outcome(compilation.check_diagnostics(), expected, body);
    }
}

fn shape_source(body: &str) -> String {
    format!(
        r"
        module app;

        union Shape
        {{
            Circle(mut radius: u32);
            Square(side: u32, depth: u32);
            Cube(depth: u32);
        }}

        func main(mut shape: Shape) -> u32
        {{
            {body}
        }}
        "
    )
}

#[test]
fn payload_field_access_supports_borrows_moves_and_constants() {
    for declarations in [
        "trait Reader { func value() -> u32; } union Other { Some(value: bool); } impl OtherReader = Other(Reader) { func value() -> u32 { return 1; } } func read(pos input: &Other) -> u32 { return input.value(); }",
        "func read(pos input: &Maybe<u32>) -> u32 { if input matches Some(..) { return input.value; } return 0; }",
        "func borrow(pos input: &Maybe<Item>) -> &u32 { return match input { case Some(..) { yield &input.value.count; } case Empty { panic(\"empty\"); } }; }",
        "func take(pos input: Maybe<Item>) -> Item { if input matches Some(..) { return input.value; } return Item { count = 0 }; }",
        r"
        const func read(pos input: Maybe<usize>) -> usize
        {
            if input matches Some(..)
            {
                return input.value;
            }

            return 0;
        }

        const COUNT: usize = read(.Some(value = 2));

        func pair() -> [u8; COUNT]
        {
            return [1, 2];
        }
        ",
    ] {
        let source = format!(
            r"
            module app;

            struct Item
            {{
                count: u32;
            }}

            union Maybe<T>
            {{
                Some(value: T);
                Empty;
            }}

            {declarations}
            "
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
    }
}

#[test]
fn copied_pattern_payload_fields_preserve_refinements_between_call_arguments() {
    let compilation = compilation(
        r#"module app;
func produce() -> Result<(i64, u32), unit> {
    let seconds: i64 = 1;
    let nanos: u32 = 2;
    return Ok((seconds, nanos));
}
func combine(seconds: i64, nanos: u32) -> i64 { return seconds + nanos as i64; }
func main() -> i64 {
    return match produce() {
        case Ok(parts) { yield combine(seconds = parts.0, nanos = parts.1); }
        case Error(_) { yield 0; }
    };
}
"#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");
}

#[test]
fn shared_nullable_discriminants_survive_independent_mutation() {
    for read in ["selected.value", "selected.callback(owner.frame)"] {
        let source = format!(
            r#"
            module app;

            struct Owner
            {{
                mut frame: usize;
            }}

            struct Service
            {{
                value: usize;
                callback: func(pos frame: usize) -> usize;
            }}

            func run(pos owner: &mut Owner, pos service: &(Service?)) -> usize
            {{
                if let ?selected = service
                {{
                    owner.frame = 0;

                    return {read};
                }}

                return 0;
            }}
            "#
        );

        let compilation = compilation(&source);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{read}: {:#?}",
            compilation.check_diagnostics()
        );
    }
}

#[test]
fn mutable_payload_loans_preserve_only_their_parent_discriminants() {
    for (declaration, input, subject, pattern) in [
        ("", "&mut(Service?)", "service", "?mut selected"),
        (
            "struct Holder { mut service: Service?; }",
            "&mut Holder",
            "service.service",
            "?mut selected",
        ),
        (
            "union Choice { Use(pos mut service: Service); Other; }",
            "&mut Choice",
            "service",
            "Use(mut selected)",
        ),
    ] {
        let source = format!(
            r#"
            module app;

            struct Cell
            {{
                mut value: usize;
            }}

            struct Owner
            {{
                mut frame: Cell;
            }}

            struct Service
            {{
                mut value: Cell;
                mut other: Cell;
            }}

            {declaration}

            func swap(pos left: &mut Cell, pos right: &mut Cell)
            {{
                let previous: usize = left.value;

                left.value = right.value;
                right.value = previous;
            }}

            func run(pos owner: &mut Owner, pos service: {input}) -> usize
            {{
                if let {pattern} = {subject}
                {{
                    swap(&mut owner.frame, &mut selected.value);
                    swap(&mut owner.frame, &mut selected.other);

                    return selected.value.value;
                }}

                return 0;
            }}
            "#
        );

        let compilation = compilation(&source);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{input}: {:#?}",
            compilation.check_diagnostics()
        );
    }
}

#[test]
fn replacing_a_borrowed_nullable_invalidates_total_call_evidence() {
    let source = r#"
        module app;

        struct Service
        {
            value: usize;
        }

        struct Holder
        {
            mut service: Service?;
        }

        func clear(pos holder: &mut Holder)
            executes(total)
        {
            holder.service = none;
        }

        func read(pos service: &(Service?)) -> usize
            requires(service matches ?_)
            executes(pure, total)
        {
            return match service
            {
                case ?selected { yield selected.value; }
                case none { yield 0; }
            };
        }

        func run(pos holder: &mut Holder) -> usize
            executes(total)
        {
            if holder.service matches ?_
            {
                clear(holder);

                return read(&holder.service);
            }

            return 0;
        }
    "#;

    let compilation = compilation(source);

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingRequirementNotProven,
    );
}

#[test]
fn compound_completion_refinements_do_not_prune_effectful_entry_paths() {
    for ty in ["usize?", "&(usize?)", "&mut(usize?)"] {
        for body in [
            "if value matches ?_ { panic(\"unreachable\"); }",
            "if value matches none { panic(\"unreachable\"); }",
            "match value { case ?_ { panic(\"unreachable\"); } case none {} }",
            "while value matches ?_ { panic(\"unreachable\"); }",
        ] {
            let source = format!("module app; func run(pos value: {ty}) executes(total) {{ {body} }}");

            let compilation = compilation(&source);

            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            );
        }
    }

    let compilation = compilation(
        r#"
        module app;
        struct Counter { mut value: usize; }
        func run(pos value: usize?, pos counter: &mut Counter) executes(pure)
        {
            if value matches ?_
            {
                counter.value = 1;
                return;
            }
        }
    "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingExecutionGuaranteeNotProven,
    );
}

#[test]
fn inexact_tag_free_stores_preserve_unrelated_nullable_discriminants() {
    for assignment in [
        "counters[index].value = 1;",
        "counters[index].value += 1;",
        "counters[index] = { value = 1 };",
    ] {
        let guarantee = if assignment.contains("+=") {
            ""
        } else {
            "executes(total)"
        };

        let source = format!(
            r#"
            module app;
            struct Counter {{ mut value: usize; }}
            struct Service {{ value: usize; }}

            func read(pos service: &mut(Service?)) -> usize
                requires(service matches ?_)
                executes(pure, total)
            {{
                return match service
                {{
                    case ?selected {{ yield selected.value; }}
                    case none {{ yield 0; }}
                }};
            }}

            func run(pos counters: &mut [Counter; 2], pos service: &mut(Service?), pos index: usize) -> usize
                {guarantee}
            {{
                if index < 2
                {{
                    if let ?mut selected = service
                    {{
                        {assignment}
                        _ = selected.value;

                        return read(service);
                    }}
                }}

                return 0;
            }}
        "#
        );

        let compilation = compilation(&source);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{assignment}: {:#?}",
            compilation.check_diagnostics()
        );
    }
}

#[test]
fn inexact_nullable_replacement_invalidates_possibly_aliased_presence() {
    let compilation = compilation(
        r#"
        module app;
        struct Service { value: usize; }
        func read(pos service: &(Service?)) -> usize
            requires(service matches ?_)
            executes(pure, total)
        {
            return match service
            {
                case ?selected { yield selected.value; }
                case none { yield 0; }
            };
        }

        func run(pos services: &mut [Service?; 2], pos index: usize) -> usize executes(total)
        {
            if index < 2 && services[0] matches ?_
            {
                services[index] = none;

                return read(&services[0]);
            }

            return 0;
        }
    "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingRequirementNotProven,
    );
}
