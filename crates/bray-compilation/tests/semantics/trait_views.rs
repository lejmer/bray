use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

#[test]
fn borrowed_trait_view_forms_and_dispatches() {
    let compilation = compilation(
        r#"
        module app;

        using sink_value;

        trait Value
        {
            func read() -> i32;
        }

        struct Sink
        {
            marker: i32;
        }

        impl sink_value = Sink(Value)
        {
            func read() -> i32
            {
                return self.marker;
            }
        }

        func main() -> i32
        {
            let sink = Sink
            {
                marker = 1,
            };

            let selected: &view Value = &sink;

            return selected.read();
        }
        "#,
    );

    let checked = crate::test_support::source_function_lowering(&compilation, "main");

    assert!(!checked.diagnostics().has_errors(), "{:?}", checked.diagnostics());

    assert!(checked.value().is_some());
}

#[test]
fn borrowed_trait_view_preserves_mutability_and_reborrows() {
    let compilation = compilation(
        r#"
        module app;

        trait Counter
        {
            func read() -> i32
                executes(pure, total);

            mut func increment();
        }

        struct Cell
        {
            mut value: i32;
        }

        impl cell_counter = Cell(Counter)
        {
            func read() -> i32
                executes(pure, total)
            {
                return self.value;
            }

            mut func increment()
            {
                self.value += 1;
            }
        }

        func read(pos counter: &view Counter) -> i32
        {
            return counter.read();
        }

        func exercise() -> i32
        {
            let mut cell = Cell
            {
                value = 1,
            };

            let counter: &mut view Counter = &mut cell;

            counter.increment();

            let observed: &view Counter = &counter.*;

            return read(observed);
        }
        "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "exercise");

    assert!(lowered.value().is_some(), "{:?}", lowered.diagnostics());
}

#[test]
fn borrowed_trait_view_forms_at_argument_and_return_boundaries() {
    let compilation = compilation(
        r#"
        module app;

        trait Value
        {
            func read() -> i32
                executes(pure, total);
        }

        struct Cell
        {
            value: i32;
        }

        impl cell_value = Cell(Value)
        {
            func read() -> i32
                executes(pure, total)
            {
                return self.value;
            }
        }

        func read(pos value: &view Value) -> i32
        {
            return value.read();
        }

        func erase<T>(pos value: &T) -> &view Value
            with(T: Value)
        {
            return &value.*;
        }

        func exercise() -> i32
        {
            let cell = Cell
            {
                value = 20,
            };

            let selected = erase<Cell>(&cell);

            return read(&cell) + selected.read();
        }
        "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    for name in ["erase", "exercise"] {
        let lowered = crate::test_support::source_function_lowering(&compilation, name);

        assert!(lowered.value().is_some(), "{name}: {:?}", lowered.diagnostics());
    }
}

#[test]
fn borrowed_trait_view_rejects_missing_and_mismatched_implementations() {
    for (implemented, application, valid) in [
        (true, "Value<i32>", true),
        (true, "Value<bool>", false),
        (false, "Value<i32>", false),
    ] {
        let implementation = if implemented {
            r#"
            impl cell_value = Cell(Value<i32>)
            {
                func read() -> i32
                {
                    return self.value;
                }
            }
            "#
        } else {
            ""
        };

        let source = format!(
            r#"
            module app;

            trait Value<T>
            {{
                func read() -> T;
            }}

            struct Cell
            {{
                value: i32;
            }}

            {implementation}

            func exercise()
            {{
                let cell = Cell
                {{
                    value = 1,
                }};

                let selected: &view {application} = &cell;
            }}
            "#
        );

        let compilation = compilation(&source);

        if valid {
            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{:?}",
                compilation.check_diagnostics()
            );
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingMissingViewImplementation,
            );
        }
    }
}

#[test]
fn borrowed_trait_view_rejects_members_outside_its_surface() {
    for call in [
        "",
        "selected.create()",
        "selected.generic<i32>()",
        "selected.same()",
        "selected.take()",
        "selected.item()",
        "selected.compare(&cell)",
        "selected.mutate()",
        "selected.value",
        "selected.constrained()",
        "let upgraded: &mut view Surface = &mut selected;\n                upgraded.mutate()",
    ] {
        let statement = if call.is_empty() {
            String::new()
        } else {
            format!("{call};")
        };

        let source = format!(
            r#"
            module app;

            trait Other
            {{
            }}

            trait Surface
            {{
                func constrained() -> i32
                    with(Self: Other)
                {{
                    return 1;
                }}

                type Item;

                func item() -> Item;

                static func create() -> i32;

                func generic<T>() -> i32;

                func same() -> Self;

                func compare(pos other: &Self) -> bool;

                consume func take();

                mut func mutate();
            }}

            struct Cell
            {{
                mut value: i32;
            }}

            impl cell_surface = Cell(Surface)
            {{
                type Item = i32;

                func item() -> i32
                {{
                    return 1;
                }}

                static func create() -> i32
                {{
                    return 1;
                }}

                func generic<T>() -> i32
                {{
                    return 1;
                }}

                func same() -> Self
                {{
                    return Cell
                    {{
                        value = 1,
                    }};
                }}

                func compare(pos other: &Self) -> bool
                {{
                    return true;
                }}

                consume func take()
                {{
                }}

                mut func mutate()
                {{
                    self.value += 1;
                }}
            }}

            impl cell_other = Cell(Other)
            {{
            }}

            func exercise()
            {{
                let cell = Cell
                {{
                    value = 1,
                }};

                let concrete = cell.constrained();
                let mut selected: &view Surface = &cell;

                {statement}
            }}
            "#
        );

        let compilation = compilation(&source);

        if call.is_empty() {
            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{:?}",
                compilation.check_diagnostics()
            );
        } else {
            assert!(compilation.check_diagnostics().has_errors(), "{call}");

            assert!(
                compilation
                    .check_diagnostics()
                    .iter()
                    .all(|diagnostic| diagnostic.kind().code().raw() >= 7000),
                "{call}: {:?}",
                compilation.check_diagnostics()
            );
        }
    }
}

#[test]
fn borrowed_trait_view_checks_cleanup_before_erasing_unused_members() {
    let compilation = compilation(
        r#"
        module app;

        using sink_dispose;

        async func pause()
        {
        }

        struct Owner
        {
            async finalize()
            {
                await pause();
            }
        }

        trait Dispose<T>
        {
            func dispose(pos value: T);
        }

        struct Sink<T>
        {
            marker: i32;
        }

        impl sink_dispose = Sink<T>(Dispose<T>) with(disposable<T>())
        {
            func dispose(pos value: T)
            {
            }
        }

        async func main()
        {
            let sink: Sink<Owner> =
            {
                marker = 0,
            };

            let selected: &view Dispose<Owner> = &sink;
        }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingMissingViewImplementation,
    );
}

#[test]
fn borrowed_trait_view_preserves_stored_borrows() {
    let application = compilation(
        r#"
        module app;

        trait Value
        {
            func read() -> i32
                executes(pure, total);
        }

        struct Cell
        {
            mut value: i32;
        }

        impl cell_value = Cell(Value)
        {
            func read() -> i32
                executes(pure, total)
            {
                return self.value;
            }
        }

        struct Stored
        {
            selected: &view Value;
        }

        func forward(pos source: &Cell) -> Stored
        {
            return
            {
                selected = &source.*,
            };
        }

        func exercise() -> i32
        {
            let cell = Cell
            {
                value = 2,
            };

            let stored = forward(&cell);

            return stored.selected.read();
        }
        "#,
    );

    assert!(
        application.check_diagnostics().is_empty(),
        "{:?}",
        application.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&application, "exercise");

    assert!(lowered.value().is_some(), "{:?}", lowered.diagnostics());
}

#[test]
fn borrowed_trait_view_rejects_local_storage_escape() {
    let application = compilation(
        r#"
        module app;

        trait Value
        {
            func read() -> i32
                executes(pure, total);
        }

        struct Cell
        {
            mut value: i32;
        }

        impl cell_value = Cell(Value)
        {
            func read() -> i32
                executes(pure, total)
            {
                return self.value;
            }
        }

        func bad() -> &view Value
        {
            let cell = Cell
            {
                value = 1,
            };

            return &cell;
        }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn borrowed_trait_view_rejects_mutation_while_shared() {
    let application = compilation(
        r#"
        module app;

        trait Value
        {
            func read() -> i32
                executes(pure, total);
        }

        struct Cell
        {
            mut value: i32;
        }

        impl cell_value = Cell(Value)
        {
            func read() -> i32
                executes(pure, total)
            {
                return self.value;
            }
        }

        func bad() -> i32
        {
            let mut cell = Cell
            {
                value = 1,
            };

            let selected: &view Value = &cell;

            cell.value = 2;

            return selected.read();
        }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow,
    );
}

#[test]
fn borrowed_trait_view_lowers_async_methods() {
    let application = compilation(
        r#"
        module app;

        trait Value
            with(transferable<Self>())
        {
            async func read() -> i32;
        }

        struct Cell
        {
            value: i32;
        }

        impl cell_value = Cell(Value)
        {
            async func read() -> i32
            {
                return self.value;
            }
        }

        async func read(pos selected: &view Value) -> i32
        {
            return await selected.read();
        }

        async func exercise()
        {
            let cell = Cell
            {
                value = 2,
            };

            let selected: &view Value = &cell;
            let result = await selected.read();
        }
        "#,
    );

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&application, "read");

    assert!(lowered.value().is_some(), "{:?}", lowered.diagnostics());

    let lowered = crate::test_support::source_function_lowering(&application, "exercise");

    assert!(lowered.value().is_some(), "{:?}", lowered.diagnostics());
}

#[test]
fn borrowed_trait_view_preserves_parameter_preconditions() {
    let application = compilation(
        r#"
        module app;

        trait Value
        {
            func read(pos value: i32) -> i32
                requires(assert(value > 0))
                executes(pure, total);
        }

        struct Cell
        {
            value: i32;
        }

        impl cell_value = Cell(Value)
        {
            func read(pos value: i32) -> i32
                requires(assert(value > 0))
                executes(pure, total)
            {
                return value;
            }
        }

        func read(pos selected: &view Value, pos input: i32) -> i32
        {
            return selected.read(input);
        }

        func exercise(pos input: i32) -> i32
        {
            let cell = Cell
            {
                value = 2,
            };

            let selected: &view Value = &cell;

            return read(selected, input);
        }
        "#,
    );

    assert!(
        application.check_diagnostics().is_empty(),
        "{:?}",
        application.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&application, "read");

    let mir = lowered
        .value()
        .as_ref()
        .and_then(|unit| unit.mir())
        .expect("read retains its MIR");

    let reached = bray_ir::reachable_blocks(mir, [mir.entry()], &Default::default());

    let operations = || {
        reached
            .iter()
            .flat_map(|id| mir.block(*id).expect("reached block exists").operations())
            .map(|id| mir.operation(*id).expect("reached block retains its operations").kind())
    };

    assert!(
        operations().any(|operation| matches!(operation, bray_ir::MirOperationKind::Call(call)
        if matches!(call.target(), bray_ir::MirCallTarget::Indirect { .. })))
    );

    assert!(operations().any(|operation| matches!(operation, bray_ir::MirOperationKind::PanicReport(_))));
}

#[test]
fn borrowed_trait_view_checks_cleanup_of_unused_default_providers() {
    for (argument, valid) in [("i32", true), ("Owner", false)] {
        let application = compilation(&format!(
            r#"
            module app;

            async func pause()
            {{
            }}

            struct Owner
            {{
                async finalize()
                {{
                    await pause();
                }}
            }}

            func discard<T>(pos value: T) with(disposable<T>())
            {{
            }}

            func demand<T>() -> i32 with(disposable<T>())
            {{
                let handler: func(pos value: T) = discard<T>;

                return 0;
            }}

            trait Value<T> with(disposable<T>())
            {{
                func read(value: i32 = demand<T>()) -> i32;
            }}

            struct Sink<T>
            {{
                marker: i32;
            }}

            impl sink_value = Sink<T>(Value<T>) with(disposable<T>())
            {{
                func read(value: i32 = 0) -> i32
                {{
                    return value;
                }}
            }}

            async func exercise()
            {{
                let sink: Sink<{argument}> =
                {{
                    marker = 1,
                }};

                let selected: &view Value<{argument}> = &sink;
            }}
            "#
        ));

        if valid {
            assert!(
                !application.check_diagnostics().has_errors(),
                "{:?}",
                application.check_diagnostics()
            );
        } else {
            // `Value<Owner>` doesn't meet the trait's `with(disposable<T>())`, where the view type is written.
            bray_testing::assert_goal_state_diagnostic_kind(
                application.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingGenericTypeConstraintUnsatisfied,
            );
        }
    }
}

#[test]
fn borrowed_trait_view_requires_matching_trusted_evidence() {
    for valid in [true, false] {
        let requirement = if valid {
            "requires(trusted live(value))"
        } else {
            ""
        };

        let source = format!(
            r#"
        trusted module app;

        trusted predicate live(value: i32);

        trait Value
        {{
            func read(pos value: i32) -> i32
                requires(trusted live(value))
                executes(pure);
        }}

        struct Cell
        {{
            marker: i32;
        }}

        impl cell_value = Cell(Value)
        {{
            func read(pos value: i32) -> i32
                requires(trusted live(value))
                executes(pure)
            {{
                return value;
            }}
        }}

        func forward(pos selected: &view Value, pos value: i32) -> i32
            {requirement}
        {{
            return trusted selected.read(value);
        }}
        "#
        );

        let application = compilation(&source);

        if valid {
            assert!(
                application.check_diagnostics().is_empty(),
                "{:?}",
                application.check_diagnostics()
            );
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                application.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
            );
        }
    }
}

#[test]
fn borrowed_trait_view_forms_inside_contextual_containers() {
    for statement in [
        "let selected: (&view Value)? = &cell;",
        "let selected: [&view Value; 1] = [&cell];",
        "let selected: (&view Value, i32) = (&cell, 1);",
    ] {
        let application = compilation(&format!(
            r#"
            module app;

            trait Value
            {{
                func read() -> i32
                    executes(pure, total);
            }}

            struct Cell
            {{
                value: i32;
            }}

            impl cell_value = Cell(Value)
            {{
                func read() -> i32
                    executes(pure, total)
                {{
                    return self.value;
                }}
            }}

            func exercise()
            {{
                let cell = Cell
                {{
                    value = 1,
                }};

                {statement}
            }}
            "#
        ));

        assert!(
            !application.check_diagnostics().has_errors(),
            "{statement}: {:?}",
            application.check_diagnostics()
        );

        let lowered = crate::test_support::source_function_lowering(&application, "exercise");

        assert!(lowered.value().is_some(), "{statement}: {:?}", lowered.diagnostics());
    }
}

#[test]
fn borrowed_trait_view_forms_from_each_value_of_a_conditional_argument() {
    let source = "module app;
        trait Counter { func total() -> u32; }
        struct One { value: u32; }
        struct Two { value: u32; }
        struct Plain { value: u32; }
        impl OneCounter = One(Counter) { func total() -> u32 { return self.value; } }
        impl TwoCounter = Two(Counter) { func total() -> u32 { return self.value; } }
        func look(pos counter: &view Counter) {}
        func look_present(pos counter: (&view Counter)?) {}
        func same(pos first: bool, pos one: &One) { look(if first { yield &one.*; } else { yield &one.*; }); }
        func different(pos first: bool, pos one: One, pos two: Two) { look(if first { yield &one; } else { yield &two; }); }
        func present(pos first: bool, pos one: One, pos two: Two) { look_present(if first { yield &one; } else { yield &two; }); }
        func number(pos first: bool, pos one: One) { look(if first { yield &one; } else { yield 1; }); }
        func plain(pos first: bool, pos one: One, pos plain: Plain) { look(if first { yield &one; } else { yield &plain; }); }";

    assert_eq!(
        errors_by_function(source),
        [
            ("number", DiagnosticKind::CheckingIncompatibleExpressionType),
            ("plain", DiagnosticKind::CheckingMissingViewImplementation)
        ]
    );
}

#[test]
fn borrowed_trait_view_reports_missing_fulfillment() {
    let application = compilation(
        r#"
        module app;

        trait Value
        {
            func read() -> i32;
        }

        struct Cell
        {
            value: i32;
        }

        impl cell_value = Cell(Value)
        {
        }

        func exercise()
        {
            let cell = Cell
            {
                value = 1,
            };

            let selected: &view Value = &cell;
        }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingMissingTraitFulfillment,
    );
}

#[test]
fn borrowed_trait_view_default_keeps_what_its_expression_keeps() {
    for (seed, valid) in [("executes(pure, total)", true), ("", false)] {
        let application = compilation(&format!(
            r#"
            module app;

            trait Value
            {{
                func seed() -> i32
                    {seed};

                func read(pos fallback: i32 = self.seed()) -> i32
                    executes(pure, total);
            }}

            struct Cell
            {{
                marker: i32;
            }}

            impl cell_value = Cell(Value)
            {{
                func seed() -> i32
                    {seed}
                {{
                    return self.marker;
                }}

                func read(pos fallback: i32 = 0) -> i32
                    executes(pure, total)
                {{
                    return fallback;
                }}
            }}

            func read(pos value: &view Value) -> i32
                executes(pure)
            {{
                return value.read();
            }}
            "#
        ));

        if valid {
            assert!(
                application.check_diagnostics().is_empty(),
                "{:?}",
                application.check_diagnostics()
            );
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                application.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            );
        }
    }
}

#[test]
fn a_default_that_hands_on_a_generic_value_keeps_what_its_expression_keeps() {
    // The callable takes over the value, so the default ends nothing, whatever `T` is.
    let application = compilation(
        r#"
        module app;

        trait Value<T>
        {
            func seed() -> T
                executes(pure, total);

            func read(pos fallback: T = self.seed()) -> i32
                executes(pure, total);
        }

        func read(pos value: &view Value<i32>) -> i32
            executes(pure, total)
        {
            return value.read();
        }
        "#,
    );

    assert!(
        application.check_diagnostics().is_empty(),
        "{:?}",
        application.check_diagnostics()
    );
}

#[test]
fn a_contract_about_a_view_holds_until_a_method_can_change_the_value() {
    let compilation = compilation(
        "module app;
        trait Counter {
            const func size() -> usize executes(pure, total);
            func look();
            mut func shrink();
        }
        func need(pos value: usize) requires(value > 0) {}
        func whole(pos value: &view Counter) requires(value.size() > 0) { need(value.size()); }
        func forwarded(pos value: &view Counter) requires(value.size() > 0) { whole(value); }
        func looked(pos value: &mut view Counter) requires(value.size() > 0) { value.look(); need(value.size()); }
        func shrunk(pos value: &mut view Counter) requires(value.size() > 0) { value.shrink(); need(value.size()); }
        func other(pos left: &view Counter, pos right: &view Counter) requires(left.size() > 0) { need(right.size()); }",
    );

    let source = compilation.check_diagnostics();
    let kinds = source.iter().map(|diagnostic| diagnostic.kind()).collect::<Vec<_>>();

    assert_eq!(kinds, [DiagnosticKind::CheckingRequirementNotProven; 2], "{source:?}");
}

/// Returns the functions of `source` with an error, one per line of the source, with what is wrong there.
fn errors_by_function(source: &str) -> Vec<(&str, DiagnosticKind)> {
    let compilation = compilation(source);

    compilation
        .check_diagnostics()
        .iter()
        .map(|diagnostic| {
            let span = diagnostic.primary_span().expect("an error points at the source");
            let start = usize::try_from(compilation.text_span(span).start().bytes()).expect("a source offset fits");
            let line = source[..start].rsplit("func ").next().expect("each error lies in a function");

            (line.split(['(', '<']).next().unwrap_or(line), diagnostic.kind())
        })
        .collect()
}

#[test]
fn a_view_that_a_body_makes_holds_what_the_viewed_value_does() {
    let source = "module app;
        trait Counter {
            const func size() -> usize executes(pure, total);
            const func past(pos by: usize) -> usize requires(by < 10) executes(pure, total);
            mut func shrink();
        }
        struct One { mut count: usize; }
        impl OneCounter = One(Counter) {
            const func size() -> usize executes(pure, total) { return self.count; }
            const func past(pos by: usize) -> usize requires(by < 10) executes(pure, total) { return by + 1; }
            mut func shrink() { self.count = 0; }
        }
        func need(pos value: usize) requires(value > 0) {}
        func reads(pos value: &view Counter) requires(value.size() > 0) {}
        func stored(pos one: &One) requires(one.count > 0) {
            let shown: &view Counter = &one.*;
            reads(shown);
            need(shown.past(3));
        }
        func argument(pos one: &One) requires(one.count > 0) { reads(&one.*); }
        func generic<T>(pos value: &T) with(T: Counter) requires(value.size() > 0) { reads(&value.*); }
        func empty() { let one = One { count = 0 }; reads(&one); }
        func other(pos one: &One, pos two: &One) requires(one.count > 0) { reads(&two.*); }
        func through_view() {
            let mut one = One { count = 5 };
            let shown: &mut view Counter = &mut one;
            reads(&shown.*);
            shown.shrink();
            reads(&shown.*);
        }
        func behind_view() {
            let mut one = One { count = 5 };
            { let shown: &mut view Counter = &mut one; shown.shrink(); }
            need(one.count);
        }";

    let unproven = DiagnosticKind::CheckingRequirementNotProven;

    assert_eq!(
        errors_by_function(source),
        [
            ("empty", unproven),
            ("other", unproven),
            ("through_view", unproven),
            ("behind_view", unproven)
        ]
    );
}

#[test]
fn a_borrow_of_what_a_view_shows_is_the_same_view() {
    let source = "module app;
        trait Counter { mut func shrink(); }
        func reads(pos value: &view Counter) {}
        func shrinks(pos value: &mut view Counter) {}
        func shared(pos shown: &view Counter) -> &view Counter { reads(&shown.*); return &shown.*; }
        func changeable(pos shown: &mut view Counter) { shrinks(&mut shown.*); shrinks(&mut shown.*); reads(&shown.*); }
        func reference(pos shown: &view Counter) { reads(&shown); }";

    // The last one borrows the reference, and a reference doesn't implement the trait.
    assert_eq!(
        errors_by_function(source),
        [("reference", DiagnosticKind::CheckingMissingViewImplementation)]
    );
}

#[test]
fn a_view_calls_a_method_whose_clauses_use_self_but_do_not_name_its_type() {
    let source = "trusted module app;
        trusted predicate live<T>(value: &T);
        const func fits<T>(pos value: &T) -> bool executes(pure, total) { return true; }
        trait Surface {
            const func size() -> usize executes(pure, total);
            mut func fill() requires(self.size() == 0) ensures(self.size() > 1);
            func part() -> &usize borrows(self);
            func ends() when(self.size() > 1) { executes(total) };
            func trusts() requires(trusted live<Self>(value = &self));
            func names() requires(fits<Self>(&self));
        }
        func unproven(pos value: &mut view Surface) { value.fill(); }
        func proven(pos value: &mut view Surface) executes(total) requires(value.size() > 1) { value.ends(); }
        func generic<T>(pos value: &T) executes(total) with(T: Surface) requires(value.size() > 1) { value.ends(); }
        func filled(pos value: &mut view Surface) requires(value.size() == 0) {
            value.fill();
            proven(value);
            _ = value.part();
        }
        func trusting(pos value: &view Surface) { value.trusts(); }
        func naming(pos value: &view Surface) { value.names(); }";

    assert_eq!(
        errors_by_function(source),
        [
            ("unproven", DiagnosticKind::CheckingRequirementNotProven),
            ("trusting", DiagnosticKind::CheckingNoApplicableCandidate),
            ("naming", DiagnosticKind::CheckingNoApplicableCandidate)
        ]
    );
}

#[test]
fn a_default_body_uses_self_as_a_value_that_implements_the_trait() {
    let source = "module app;
        trait Encoder<const N: usize> {
            func views() { shown<N>(&self); }
            func passes() { passed<Self, N>(&self); }
            func mismatched() { shown<3>(&self); }
        }
        func shown<const N: usize>(pos value: &view Encoder<N>) {}
        func passed<T, const N: usize>(pos value: &T) with(T: Encoder<N>) {}";

    assert_eq!(
        errors_by_function(source),
        [("mismatched", DiagnosticKind::CheckingMissingViewImplementation)]
    );
}

const OWNED_VIEWS: &str = r#"
    module app;

    trait Counter { func total() -> u32; mut func add(pos amount: u32); }

    struct Single { mut value: u32; }
    struct Plain { value: u32; }

    struct Failing { value: u32; finalize() -> Result<unit, u32> { return .Ok(unit); } }

    impl SingleCounter = Single(Counter)
    {
        func total() -> u32 { return self.value; }
        mut func add(pos amount: u32) { self.value = amount; }
    }

    impl FailingCounter = Failing(Counter)
    {
        func total() -> u32 { return self.value; }
        mut func add(pos amount: u32) {}
    }
"#;

#[test]
fn a_box_construction_forms_an_owned_view_where_one_is_expected() {
    let source = format!(
        "{OWNED_VIEWS}{}",
        r#"
            struct Holder { counter: box view Counter; }

            func single() -> Single { return { value = 1 }; }

            func local() -> u32 { let counter: box view Counter = box(single()); return counter.total(); }
            func policy() { let counter: box[Heap] view Counter = box[Heap](single()); }
            func returned() -> box view Counter { return box(single()); }
            func passed(pos counter: box view Counter) {}
            func argument() { passed(box(single())); }
            func field() { let holder = Holder { counter = box(single()) }; }
            func element() { let counters: [box view Counter; 2] = [box(single()), box(single())]; }
            func changed() { let mut counter: box view Counter = box(single()); counter.add(2); }
            func borrowed() -> u32
            {
                let counter: box view Counter = box(single());
                let shown: &view Counter = &counter.*;

                return shown.total();
            }
            func replaced() { let mut counter = returned(); counter = box(single()); }
            func generic<T>(pos value: T) -> box view Counter with(T: Counter, self_contained<T>(), disposable<T>())
            {
                return box(value);
            }
        "#
    );

    let compilation = compilation(&source);

    assert_eq!(errors_by_function(&source), []);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn an_owned_view_needs_an_implementation_of_its_trait() {
    for source in [
        "func plain() { let counter: box view Counter = box(Plain { value = 1 }); }",
        "func existing(pos plain: box Plain) { let counter: box view Counter = plain; }",
    ] {
        let compilation = compilation(&format!("{OWNED_VIEWS}{source}"));
        let errors = compilation.check_diagnostics().errors().collect::<Vec<_>>();

        assert_eq!(errors.len(), 1, "{source}: {errors:?}");

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::CheckingMissingViewImplementation,
        );

        let message = bray_messages::DiagnosticRenderer::english().render(errors[0]);

        assert!(
            message.message().contains("Plain") && message.message().contains("Counter"),
            "{source}: {}",
            message.message()
        );
    }
}

#[test]
fn an_owned_view_stores_only_a_value_that_can_end_anywhere() {
    for source in [
        "func failing() { let counter: box view Counter = box(Failing { value = 1 }); }",
        "func generic<T>(pos value: T) -> box view Counter with(T: Counter, self_contained<T>()) { return box(value); }",
        "func existing(pos failing: box Failing) -> box view Counter { return failing; }",
        "func generic_existing<T>(pos value: box T) -> box view Counter with(T: Counter, self_contained<T>()) { return value; }",
    ] {
        let compilation = compilation(&format!("{OWNED_VIEWS}{source}"));
        let errors = compilation.check_diagnostics().errors().collect::<Vec<_>>();

        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
        assert_eq!(errors[0].kind(), DiagnosticKind::CheckingTypeConditionNotSatisfied, "{source}");

        assert!(
            errors[0]
                .notes()
                .iter()
                .any(|note| note.kind() == bray_diagnostics::DiagnosticNoteKind::BoxDisposableValueInView),
            "{source}"
        );
    }
}

#[test]
fn a_view_that_owns_a_value_changes_it_only_with_authority() {
    let source = format!(
        "{OWNED_VIEWS}func changed() {{ let counter: box view Counter = box(Single {{ value = 1 }}); counter.add(2); }}"
    );

    assert_eq!(compilation(&source).check_diagnostics().errors().count(), 1);
}

#[test]
fn an_owned_view_keeps_the_borrows_of_its_value() {
    let source = format!(
        "{OWNED_VIEWS}{}",
        r#"
            struct Held { value: &u32; }

            impl HeldCounter = Held(Counter)
            {
                func total() -> u32 { return self.value.*; }
                mut func add(pos amount: u32) {}
            }

            func kept(pos value: &u32) -> box view Counter { return box(Held { value = value }); }
            func read() -> u32
            {
                let value: u32 = 1;
                let counter: box view Counter = box(Held { value = &value });

                return counter.total();
            }
            func leaked() -> box view Counter
            {
                let value: u32 = 1;

                return box(Held { value = &value });
            }
            func changed() -> u32
            {
                let mut value: u32 = 1;
                let counter: box view Counter = box(Held { value = &value });

                value = 2;

                return counter.total();
            }
            func returned() -> u32
            {
                let mut value: u32 = 1;
                let counter = kept(&value);

                value = 2;

                return counter.total();
            }
        "#
    );

    let failing = errors_by_function(&source)
        .into_iter()
        .map(|(function, _)| function)
        .collect::<Vec<_>>();

    assert_eq!(failing, ["leaked", "changed", "returned"], "{:?}", errors_by_function(&source));
}

#[test]
fn a_method_of_a_trait_view_can_keep_a_borrow_behind_the_view() {
    for (receiver, call, is_kept) in [
        ("&mut view Accept", "acceptor.accept({ item = &first }, 1);", true),
        // The lookup of the default comes before the lookup of the method.
        ("&mut view Accept", "acceptor.accept({ item = &first });", true),
        ("&view Accept", "acceptor.look({ item = &first });", false),
    ] {
        let source = format!(
            "module app;

            struct Number {{ mut value: usize; }}
            struct Holder {{ mut item: &Number; }}

            trait Accept {{ mut func accept(pos given: Holder, pos count: usize = 1); func look(pos given: Holder); }}

            impl Holder(Accept)
            {{
                mut func accept(pos given: Holder, pos count: usize = 1) {{ self.item = given.item; }}
                func look(pos given: Holder) {{}}
            }}

            func main()
            {{
                let second: Number = {{ value = 2 }};
                let mut holder: Holder = {{ item = &second }};

                {{
                    let first: Number = {{ value = 1 }};
                    let acceptor: {receiver} = &{borrow}holder;

                    {call}
                }}

                let value = holder.item.value;
            }}",
            borrow = if is_kept {
                "mut "
            } else {
                ""
            },
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        if is_kept {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
        } else {
            assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
        }
    }
}
