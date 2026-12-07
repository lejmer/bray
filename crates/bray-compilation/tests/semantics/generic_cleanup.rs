use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;

#[test]
fn synchronous_generic_cleanup_rejects_suspending_instances() {
    for body in [
        "func discard<T>(pos value: T) {}",
        "func discard<T>(pos value: T) { panic(\"stop\"); }",
        "func sink<T>(pos value: T) {} func discard<T>(pos value: T) { sink<T>(value); }",
        "func sink<T>(pos value: T) {} func discard<T>(pos value: T) { let f: func(pos value: T) = sink<T>; f(value); }",
    ] {
        let source = format!(
            r#"
            module app;
            async func pause() {{}}
            struct Owner
            {{
                value: i32;
                async finalize() {{ await pause(); }}
            }}
            {body}
            async func main() {{ discard<Owner>(Owner {{ value = 1 }}); }}
            "#
        );

        let application = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
        );
    }
}

#[test]
fn generic_cleanup_preserves_synchronous_and_transferred_owners() {
    for body in [
        "func discard<T>(pos value: T) {} async func main() { discard<i32>(1); }",
        "func transfer<T>(pos value: T) -> T { return value; } async func main() { let value = transfer<Owner>(Owner { value = 1 }); }",
        "async func discard<T>(pos value: T) {} async func main() { await discard<Owner>(Owner { value = 1 }); }",
    ] {
        let source = format!(
            r#"
            module app;
            async func pause() {{}}
            struct Owner
            {{
                value: i32;
                async finalize() {{ await pause(); }}
            }}
            {body}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");
    }
}

#[test]
fn generic_cleanup_keeps_the_synchronous_callee_boundary() {
    for body in [
        "func sink<T>(pos value: T) {} async func discard<T>(pos value: T) { sink<T>(value); }",
        "func sink<T>(pos value: T, pos stop: bool) { if stop { return; } sink<(T,)>((value,), stop); } async func discard<T>(pos value: T) { sink<T>(value, true); }",
    ] {
        let application = compilation(&format!(
            r#"
            module app;
            async func pause() {{}}
            struct Owner {{ async finalize() {{ await pause(); }} }}
            {body}
            async func main() {{ await discard<Owner>(Owner {{}}); }}
        "#
        ));

        bray_testing::assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
        );
    }
}

#[test]
fn generic_cleanup_preserves_certified_completion() {
    let application = compilation(
        r#"
        module app;
        struct Owner { async finalize() executes(pure, total) {} }
        func discard<T>(pos value: T) {}
        func main() { discard<Owner>(Owner {}); }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn generic_cleanup_checks_represented_parts() {
    let application = compilation(
        r#"
        module app;
        async func pause() {}
        struct Owner { async finalize() { await pause(); } }
        func discard<T>(pos value: T) {}
        async func main() { discard<(Owner,)>((Owner {},)); }
    "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
    );
}

#[test]
fn generic_destructor_cleanup_distinguishes_body_owners_from_receiver_tails() {
    for (body, valid) in [("", true), ("let local = self.value;", false)] {
        let application = compilation(&format!(
            r#"
            module app;
            async func pause() {{}}
            struct Owner {{ async finalize() {{ await pause(); }} }}
            struct Container<T> {{ value: T; destruct() {{ {body} }} }}
            async func main() {{ let container: Container<Owner> = {{ value = Owner {{}} }}; }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            );
        }
    }
}

#[test]
fn generic_named_cleanup_defers_unknown_receiver_tails() {
    for (ty, value, valid) in [("i32", "1", true), ("Owner", "Owner {}", false)] {
        let application = compilation(&format!(
            r#"
            module app;
            async func pause() {{}}
            struct Owner {{ async finalize() {{ await pause(); }} }}
            struct Container<T> {{ value: T; destruct() {{}} }}
            func discard<T>(pos value: Container<T>) {{}}
            async func main() {{ let container: Container<{ty}> = {{ value = {value} }}; discard<{ty}>(container); }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            );
        }
    }
}

#[test]
fn generic_callable_references_require_explicit_arguments() {
    let application = compilation(
        r#"
        module app;
        func discard<T>(pos value: T) {}
        func main() { let f: func(pos value: i32) = discard; f(1); }
    "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::BindingGenericArgumentCountMismatch,
    );
}

#[test]
fn generic_cleanup_survives_deferred_trait_dispatch() {
    let application = compilation(
        r#"
        module app;
        async func pause() {}
        struct Owner { async finalize() { await pause(); } }
        trait Dispose<T> { func dispose(pos value: T); }
        struct Sink<T> { marker: i32; }
        impl SinkDispose = Sink<T>(Dispose<T>) {
            func dispose(pos value: T) {}
        }
        async func forward<S, T>(pos sink: &S, pos value: T) with(S: Dispose<T>) {
            sink.dispose(value);
        }
        async func main() {
            let sink: Sink<Owner> = { marker = 0 };
            await forward<Sink<Owner>, Owner>(&sink, Owner {});
        }
    "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
    );
}

#[test]
fn generic_cleanup_checks_callable_values_before_their_source_is_erased() {
    for body in [
        "callable Action<T> = func(pos value: T); func discard<T>(pos value: T) {} func form<T>() -> Action<T> { return discard<T>; }",
        "callable Action<T> = func(pos value: T); func form<T>() -> Action<T> { return lambda(pos value: T) {}; }",
    ] {
        let application = compilation(&format!(
            r#"
            module app;
            async func pause() {{}}
            struct Owner {{ async finalize() {{ await pause(); }} }}
            {body}
            async func main() {{ let selected = form<Owner>(); selected(Owner {{}}); }}
        "#
        ));

        bray_testing::assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
        );
    }
}

#[test]
fn generic_callable_values_preserve_transferred_owners() {
    for body in [
        "callable Action<T> = func(pos value: T) -> T; func transfer<T>(pos value: T) -> T { return value; } func form<T>() -> Action<T> { return transfer<T>; }",
        "callable Action<T> = func(pos value: T) -> T; func form<T>() -> Action<T> { return lambda(pos value: T) -> T { return value; }; }",
    ] {
        let application = compilation(&format!(
            r#"
            module app;
            async func pause() {{}}
            struct Owner {{ async finalize() {{ await pause(); }} }}
            {body}
            async func main() {{ let selected = form<Owner>(); let retained = selected(Owner {{}}); }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }
}

#[test]
fn generic_cleanup_resolves_selected_associated_types() {
    for (item, value, valid) in [("i32", "1", true), ("Owner", "Owner {}", false)] {
        let application = compilation(&format!(
            r#"
            module app;
            async func pause() {{}}
            struct Owner {{ async finalize() {{ await pause(); }} }}
            trait Source {{
                type Item;
                func item() -> Item;
                func discard() {{ let retained = self.item(); }}
            }}
            struct Producer {{ marker: i32; }}
            impl ProducerSource = Producer(Source) {{
                type Item = {item};
                func item() -> {item} {{ return {value}; }}
            }}
            async func main() {{ let producer = Producer {{ marker = 0 }}; producer.discard(); }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            );
        }
    }
}

#[test]
fn recursive_generic_destructor_cleanup_reaches_a_finite_summary() {
    for destructor in ["", "let local = self.value;"] {
        for (ty, value, valid) in [("i32", "1", true), ("Owner", "Owner {}", false)] {
            let application = compilation(&format!(
                r#"
                module app;
                async func pause() {{}}
                struct Owner {{ async finalize() {{ await pause(); }} }}
                struct Container<T> {{ value: T; destruct() {{ {destructor} }} }}
                func sink<T>(pos value: T, pos stop: bool) {{
                    if stop {{ return; }}
                    let wrapped: Container<T> = {{ value = value }};
                    let outer: Container<Container<T>> = {{ value = wrapped }};
                    forward<Container<Container<T>>>(outer, stop);
                }}
                func forward<T>(pos value: T, pos stop: bool) {{ sink<T>(value, stop); }}
                async func main() {{ sink<{ty}>({value}, true); }}
                "#
            ));

            let diagnostics = application.check_diagnostics();

            if valid {
                assert!(diagnostics.is_empty(), "{diagnostics:?}");
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
                );
            }
        }
    }
}

#[test]
fn recursive_generic_cleanup_preserves_certified_finalizers() {
    for (finalizer, valid) in [
        ("async finalize() executes(pure, total) {}", true),
        ("async finalize() { await pause(); }", false),
    ] {
        let application = compilation(&format!(
            r#"
            module app;
            async func pause() {{}}
            struct Container<T> {{ value: T; {finalizer} }}
            func sink<T>(pos value: T, pos stop: bool) {{
                if stop {{ return; }}
                let wrapped: Container<T> = {{ value = value }};
                sink<Container<T>>(wrapped, stop);
            }}
            func main() {{ sink<i32>(1, true); }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            );
        }
    }
}

#[test]
fn recursive_cleanup_normalizes_closed_constant_expressions() {
    for (ty, expression, argument) in [
        ("i32", "N + 0", "0"),
        ("usize", "N + 0", "0"),
        ("bool", "N && true", "true"),
    ] {
        let application = compilation(&format!(
            r#"
            module app;
            func recur<T, const N: {ty}>(pos value: T, pos stop: bool) {{
                if stop {{ return; }}
                recur<T, {expression}>(value, stop);
            }}
            func main() {{ recur<i32, {argument}>(1, true); }}
            "#
        ));

        let diagnostics = application.check_diagnostics();

        assert!(diagnostics.is_empty(), "{ty}: {diagnostics:?}");
    }
}

#[test]
fn recursive_generic_cleanup_retains_constant_completion_arguments() {
    for (ready, valid) in [("true", true), ("false", false)] {
        let application = compilation(&format!(
            r#"
            module app;
            struct Container<T, const Ready: bool> {{
                value: T;
                async finalize() when(Ready) {{ executes(pure, total) }} {{}}
            }}
            func sink<T, const Ready: bool>(pos value: T, pos stop: bool) {{
                if stop {{ return; }}
                let wrapped: Container<T, Ready && true> = {{ value = value }};
                sink<Container<T, Ready && true>, Ready && true>(wrapped, stop);
            }}
            func main() {{ sink<i32, {ready}>(1, true); }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            );
        }
    }
}

/// Synchronous functions that call a function value with a future inside or behind their input.
const APPLICATIONS: &str = r#"
    func apply_wrapped(pos f: func(pos wrapped: Wrapped), pos wrapped: Wrapped) { f(wrapped); }
    func apply_nullable(pos f: func(pos value: Future<unit>?), pos value: Future<unit>?) { f(value); }
    func apply_tuple(pos f: func(pos value: (Future<unit>, i32)), pos value: (Future<unit>, i32)) { f(value); }
    func apply_any<T>(pos f: func(pos value: T), pos value: T) { f(value); }
    func apply_holder(pos f: func(pos holder: Holder), pos holder: Holder) { f(holder); }
    func apply_array(pos f: func(pos values: [Future<unit>; 2]), pos values: [Future<unit>; 2]) { f(values); }
    func apply_n<const N: usize>(pos f: func(pos values: [Future<unit>; N]), pos values: [Future<unit>; N]) { f(values); }
"#;

/// Synchronous functions that end a future held in an enum payload or an array element.
const PAYLOADS: &str = r#"
    union Holder { Some(pos value: Future<unit>); Empty; }
    func drop_holder(pos holder: Holder) {}
    func drop_array(pos values: [Future<unit>; 2]) {}
    func swap_holder(pos mut holder: Holder, pos other: Future<unit>) { holder = Holder.Some(other); }
    union Either { Left(pos value: Future<unit>); Right(pos value: Future<unit>); }
    func drop_either(pos either: Either) {}
    struct Outer { holder: Holder; }
    func drop_outer(pos outer: Outer) {}
    func drop_eithers(pos eithers: (Either, Either)) {}
    struct Two { first: Either; second: Either; }
    func drop_two(pos two: Two) {}
    func drop_either_array(pos values: [Either; 2]) {}
    union Spot { Some(pos mut value: Future<unit>); Empty; }
    func fill_spot(pos mut spot: Spot, pos other: Future<unit>) { if let Spot.Some(payload) = &mut spot { payload = other; } }
    struct Cell { mut value: Future<unit>; }
    union Pen { Some(pos mut cell: Cell); Empty; }
    func fill_pen(pos mut pen: Pen, pos other: Future<unit>) { if let Pen.Some(cell) = &mut pen { cell.value = other; } }
"#;

/// Synchronous functions that replace a part of an owned input before ending it.
const REPLACEMENTS: &str = r#"
    struct Slot { mut value: Future<unit>; }
    struct SlotOf<T> { mut value: T; }
    func replace_slot(pos mut slot: Slot, pos other: Future<unit>) { slot.value = other; }
    func replace_tuple(pos mut pair: (Future<unit>, i32), pos other: Future<unit>) { pair.0 = other; }
    func replace_slot_of<T>(pos mut slot: SlotOf<T>, pos other: T) { slot.value = other; }
    func replace_pair<T>(pos mut pair: (T, i32), pos other: T) { pair.0 = other; }
"#;

#[test]
fn synchronous_input_future_cleanup_rejects_suspending_captures() {
    for call in [
        "drop_concrete(holds(pending.start()));",
        "drop_generic<Future<unit>>(holds(pending.start()));",
        "forward(holds(pending.start()));",
        "await pass(holds(pending.start()));",
        "drop_concrete(owns(Owner { value = 1 }));",
        "keep_concrete(holds(pending.start()));",
        "keep_generic<Future<unit>>(holds(pending.start()));",
        "apply(drop_concrete, holds(pending.start()));",
        "drop_wrapped({ value = holds(pending.start()) });",
        "drop_wrapper<Future<unit>>({ value = holds(pending.start()) });",
        "apply(drop_generic<Future<unit>>, holds(pending.start()));",
        "let f: func(pos value: Future<unit>) = drop_concrete; f(holds(pending.start()));",
        "replace_slot({ value = pause() }, holds(pending.start()));",
        "replace_tuple((pause(), 1), holds(pending.start()));",
        "replace_slot_of<Future<unit>>({ value = pause() }, holds(pending.start()));",
        "replace_pair<Future<unit>>((pause(), 1), holds(pending.start()));",
        "apply_wrapped(drop_wrapped, { value = holds(pending.start()) });",
        "apply_nullable(drop_nullable, holds(pending.start()));",
        "apply_any<Future<unit>>(drop_concrete, holds(pending.start()));",
        "let f: func(pos value: Future<unit>) = drop_concrete; apply_any<Future<unit>>(f, holds(pending.start()));",
        "apply_tuple(drop_tuple, (holds(pending.start()), 1));",
        "let f: func(pos value: Task<unit>) = drop_generic<Task<unit>>; apply_any<Task<unit>>(f, pending.start());",
        "let f: func(pos value: Wrapped) = drop_value; apply_any<Wrapped>(f, { value = holds(pending.start()) });",
        "drop_holder(Holder.Some(holds(pending.start())));",
        "drop_array([pause(), holds(pending.start())]);",
        "apply_holder(drop_holder, Holder.Some(holds(pending.start())));",
        "apply_array(drop_array, [holds(pending.start()), pause()]);",
        "swap_holder(Holder.Some(pause()), holds(pending.start()));",
        "swap_holder(Holder.Some(holds(pending.start())), pause());",
        "apply_n<2>(drop_array, [holds(pending.start()), pause()]);",
        "drop_either(Either.Right(holds(pending.start())));",
        "drop_outer({ holder = Holder.Some(holds(pending.start())) });",
        "drop_eithers((Either.Left(pause()), Either.Right(holds(pending.start()))));",
        "drop_two({ first = Either.Left(pause()), second = Either.Right(holds(pending.start())) });",
        "drop_either_array([Either.Left(pause()), Either.Right(holds(pending.start()))]);",
        "fill_spot(Spot.Some(pause()), holds(pending.start()));",
        "fill_spot(Spot.Some(holds(pending.start())), pause());",
        "fill_pen(Pen.Some({ value = pause() }), holds(pending.start()));",
        "fill_pen(Pen.Some({ value = holds(pending.start()) }), pause());",
    ] {
        let source = format!(
            r#"
            module app;
            async func pause() {{}}
            struct Owner
            {{
                value: i32;
                async finalize() {{ await pause(); }}
            }}
            async func holds(pos task: Task<unit>) {{}}
            async func owns(pos owner: Owner) {{}}
            func drop_concrete(pos value: Future<unit>) {{}}
            func drop_generic<T>(pos value: T) {{}}
            func forward(pos value: Future<unit>) {{ drop_concrete(value); }}
            async func pass(pos value: Future<unit>) {{ drop_generic<Future<unit>>(value); }}
            func keep<T>(pos value: T) -> T {{ return value; }}
            func keep_concrete(pos value: Future<unit>) {{ let kept = keep<Future<unit>>(value); }}
            func keep_generic<T>(pos value: T) {{ let kept = keep<T>(value); }}
            func apply(pos f: func(pos value: Future<unit>), pos value: Future<unit>) {{ f(value); }}
            struct Wrapped {{ value: Future<unit>; }}
            struct Wrapper<T> {{ value: T; }}
            func drop_wrapped(pos wrapped: Wrapped) {{}}
            func drop_wrapper<T>(pos wrapper: Wrapper<T>) {{}}
            func drop_nullable(pos value: Future<unit>?) {{}}
            func drop_tuple(pos value: (Future<unit>, i32)) {{}}
            func drop_value(pos value: Wrapped) {{}}
            {REPLACEMENTS}
            {APPLICATIONS}
            {PAYLOADS}
            async func main() {{ let pending = pause(); {call} }}
            "#
        );

        let application = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
        );
    }
}

/// A call through a function value that takes an array of generic length cannot name one element, so it
/// checks any element. An array literal at the caller is not an input that can answer for any element,
/// so its element type is checked and even plain futures are rejected.
#[test]
fn synchronous_function_values_over_generic_length_arrays_check_literal_elements_by_type() {
    let application = compilation(&format!(
        r#"
        module app;
        async func pause() {{}}
        {APPLICATIONS}
        {PAYLOADS}
        async func main() {{ apply_n<2>(drop_array, [pause(), pause()]); }}
        "#
    ));

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
    );
}

#[test]
fn synchronous_input_future_cleanup_rejects_parts_that_may_hold_another_input() {
    for declaration in [
        r#"
        struct Slot { mut value: Future<unit>; }
        func replace_either(pos mut left: Slot, pos mut right: Slot, pos other: Future<unit>, pos replace: bool)
        {
            if replace { left.value = other; } else { right.value = other; }
        }
        "#,
        r#"
        union Holder { Some(pos value: Future<unit>); Empty; }
        func replace_holder(pos mut holder: Holder, pos other: Future<unit>, pos replace: bool)
        {
            if replace { holder = Holder.Some(other); }
        }
        "#,
        r#"
        union Either { Left(pos value: Future<unit>); Right(pos value: Future<unit>); }
        func replace_first(pos mut pair: (Either, Either), pos other: Future<unit>, pos replace: bool)
        {
            if replace { pair.0 = Either.Left(other); }
        }
        "#,
        r#"
        func replace_at(pos mut values: [Future<unit>; 2], pos other: Future<unit>, pos index: usize)
        {
            values[index] = other;
        }
        "#,
    ] {
        let application = compilation(&format!("module app;\n{declaration}"));

        bray_testing::assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
        );
    }
}

#[test]
fn synchronous_function_values_check_futures_inside_their_inputs_where_formed() {
    let application = compilation(
        r#"
        module app;
        async func holds(pos task: Task<unit>) {}
        struct Wrapped { value: Future<unit>; }
        func drop_wrapped(pos wrapped: Wrapped) {}
        func wrap_through_value(pos task: Task<unit>)
        {
            let f: func(pos wrapped: Wrapped) = drop_wrapped;
            f({ value = holds(task) });
        }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
    );
}

#[test]
fn synchronous_function_values_check_recursive_inputs() {
    let application = compilation(
        r#"
        module app;
        async func pause() {}
        async func holds(pos task: Task<unit>) {}
        struct Node { value: Future<unit>; next: box Node?; }
        func drop_node(pos node: Node) {}
        func apply_node(pos f: func(pos node: Node), pos node: Node) { f(node); }
        async func main() { let pending = pause(); apply_node(drop_node, { value = holds(pending.start()), next = box(null) }); }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
    );
}

#[test]
fn synchronous_input_future_cleanup_accepts_synchronous_captures() {
    for call in [
        "drop_concrete(pause());",
        "drop_generic<Future<unit>>(pause());",
        "drop_concrete(holds(Plain { value = 1 }));",
        "forward(pause());",
        "await pass(pause());",
        "let kept = keep(holds(Plain { value = 1 })); await kept;",
        "keep_concrete(holds(Plain { value = 1 }));",
        "keep_generic<Future<unit>>(pause());",
        "drop_wrapped({ value = pause() });",
        "drop_nullable(pause());",
        "drop_tuple((pause(), 1));",
        "drop_wrapper<Future<unit>>({ value = pause() });",
        "wrap_local<Future<unit>>(pause());",
        "apply(drop_concrete, pause());",
        "apply(drop_generic<Future<unit>>, pause());",
        "let f: func(pos value: Future<unit>) = drop_concrete; f(pause());",
        "replace_slot({ value = pause() }, pause());",
        "replace_tuple((pause(), 1), pause());",
        "replace_slot_of<Future<unit>>({ value = pause() }, pause());",
        "replace_pair<Future<unit>>((pause(), 1), pause());",
        "apply_any<Future<unit>>(drop_concrete, pause());",
        "let f: func(pos value: Future<unit>) = drop_concrete; apply_any<Future<unit>>(f, pause());",
        "apply_wrapped(drop_wrapped, { value = pause() });",
        "apply_nullable(drop_nullable, pause());",
        "apply_tuple(drop_tuple, (pause(), 1));",
        "drop_holder(Holder.Some(pause()));",
        "drop_array([pause(), pause()]);",
        "apply_holder(drop_holder, Holder.Some(pause()));",
        "apply_array(drop_array, [pause(), pause()]);",
        "swap_holder(Holder.Some(pause()), pause());",
        "drop_holder(Holder.Empty);",
        "drop_either(Either.Right(pause()));",
        "drop_outer({ holder = Holder.Some(pause()) });",
        "drop_eithers((Either.Left(pause()), Either.Right(pause())));",
        "drop_two({ first = Either.Left(pause()), second = Either.Right(pause()) });",
        "drop_either_array([Either.Left(pause()), Either.Right(pause())]);",
        "fill_spot(Spot.Some(pause()), pause());",
        "fill_pen(Pen.Some({ value = pause() }), pause());",
    ] {
        let source = format!(
            r#"
            module app;
            async func pause() {{}}
            struct Plain
            {{
                value: i32;
                destruct() {{}}
            }}
            async func holds(pos plain: Plain) {{}}
            func drop_concrete(pos value: Future<unit>) {{}}
            func drop_generic<T>(pos value: T) {{}}
            func forward(pos value: Future<unit>) {{ drop_concrete(value); }}
            func keep(pos value: Future<unit>) -> Future<unit> {{ return value; }}
            func keep_any<T>(pos value: T) -> T {{ return value; }}
            func keep_concrete(pos value: Future<unit>) {{ let kept = keep(value); }}
            func keep_generic<T>(pos value: T) {{ let kept = keep_any<T>(value); }}
            async func pass(pos value: Future<unit>) {{ drop_generic<Future<unit>>(value); }}
            struct Wrapped {{ value: Future<unit>; }}
            struct Wrapper<T> {{ value: T; }}
            func drop_wrapped(pos wrapped: Wrapped) {{}}
            func drop_nullable(pos value: Future<unit>?) {{}}
            func drop_tuple(pos value: (Future<unit>, i32)) {{}}
            func drop_wrapper<T>(pos wrapper: Wrapper<T>) {{}}
            func wrap_local<T>(pos value: T) {{ let wrapper: Wrapper<T> = {{ value = value }}; }}
            func apply(pos f: func(pos value: Future<unit>), pos value: Future<unit>) {{ f(value); }}
            {REPLACEMENTS}
            {APPLICATIONS}
            {PAYLOADS}
            async func main() {{ {call} }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");
    }
}

#[test]
fn generic_inactive_future_cleanup_checks_remaining_captures() {
    for (ty, value, valid) in [("i32", "1", true), ("Owner", "Owner {}", false)] {
        let application = compilation(&format!(
            r#"
            module app;
            async func pause() {{}}
            struct Owner {{ async finalize() {{ await pause(); }} }}
            async func hold<T>(pos value: T) {{}}
            func discard<T>(pos value: T) {{ let pending = hold<T>(value); }}
            async func main() {{ discard<{ty}>({value}); }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            );
        }
    }
}

#[test]
fn recursive_cleanup_distinguishes_preserved_constant_contexts() {
    let application = compilation(
        r#"
        module app;
        struct Container<T, const Mode: usize> {
            value: T;
            async finalize() when(Mode > 0) { executes(pure, total) } {}
        }
        func sink<T, const Mode: usize>(pos value: T, pos stop: bool) {
            if stop { return; }
            let wrapped: Container<T, Mode> = { value = value };
            sink<Container<T, Mode>, Mode>(wrapped, stop);
        }
        func main() { sink<i32, 1>(1, true); sink<i32, 2>(2, true); }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn certified_completion_omits_finalizer_body_cleanup_obligations() {
    let application = compilation(
        r#"
        module app;
        async func pause() {}
        struct Owner { async finalize() { await pause(); } }
        trait Source<T> { func make() -> T; }
        struct Producer {}
        impl ProducerSource = Producer(Source<Owner>) {
            func make() -> Owner { return Owner {}; }
        }
        func sink<T>(pos value: T) {}
        struct Container<S, T, const Ready: bool> with(S: Source<T>) {
            source: S;
            async finalize() when(Ready) { executes(pure, total) } {
                if !Ready { sink<T>(self.source.make()); }
            }
        }
        async func main() {
            let value: Container<Producer, Owner, true> = { source = Producer {} };
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn recursive_cleanup_reports_the_configured_analysis_limit() {
    for maximum in [
        32,
        bray_compilation::SemanticAnalysisLimits::default().recursion_depth(),
    ] {
        let application = crate::test_support::compilation_with_options(
            r#"
        module app;
        struct Container<T, const N: usize> { value: T; destruct() {} }
        func sink<T, const N: usize>(pos value: T, pos stop: bool) {
            if stop { return; }
            let wrapped: Container<T, N> = { value = value };
            sink<Container<T, N>, N + 1>(wrapped, stop);
        }
        func main() { sink<i32, 0>(1, true); }
    "#,
            bray_compilation::CompilationOptions::default()
                .with_semantic_analysis_limits(bray_compilation::SemanticAnalysisLimits::new(maximum, 100_000)),
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            DiagnosticKind::CheckingCleanupRecursionLimitExceeded,
        );
    }
}

#[test]
fn recursive_runtime_defaults_keep_cleanup_summaries_finite() {
    let application = compilation(
        r#"
        module app;
        struct Marker<T> { marker: i32; destruct() {} }
        func make<T>() -> Marker<T> { return { marker = 0 }; }
        func check<T>(pos value: T) -> bool { return false; }
        func sink<T>(pos stop: bool,
            flag: bool = stop || check<Marker<T>>(make<T>()) || sink<Marker<T>>(stop)
        ) -> bool { return true; }
        func main() { let result = sink<i32>(true); }
        "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn generic_cleanup_checks_each_runtime_default_provider() {
    for (body, uses_default) in [
        ("select<T>();", true),
        ("let constructed = Constructed<T>();", true),
        ("let holder: Holder<T> = { marker = 0 };", true),
        ("let choice: Choice<T> = Value();", true),
        ("select<T>(value = 0);", false),
        ("let constructed = Constructed<T>(value = 0);", false),
        ("let holder: Holder<T> = { marker = 0, value = 0 };", false),
        ("let choice: Choice<T> = Value(value = 0);", false),
    ] {
        for ty in ["i32", "Owner"] {
            let valid = ty == "i32" || !uses_default;

            let application = compilation(&format!(
                r#"
                module app;
                async func pause() {{}}
                struct Owner {{ async finalize() {{ await pause(); }} }}
                func discard<T>(pos value: T) {{}}
                func demand<T>() -> i32 {{ let handler: func(pos value: T) = discard<T>; return 0; }}
                func select<T>(value: i32 = demand<T>()) {{}}
                struct Holder<T> {{ marker: i32; value: i32 = demand<T>(); }}
                union Choice<T> {{ Value(value: i32 = demand<T>()); }}
                struct Constructed<T> {{ marker: i32; construct(value: i32 = demand<T>()) -> Self {{ return {{ marker = value }}; }} }}
                func invoke<T>() {{ {body} }}
                async func main() {{ invoke<{ty}>(); }}
                "#
            ));

            let diagnostics = application.check_diagnostics();

            if valid {
                assert!(diagnostics.is_empty(), "{body}: {diagnostics:?}");
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
                );
            }
        }
    }
}

#[test]
fn runtime_defaults_resolve_selected_associated_cleanup_types() {
    for (item, valid) in [("i32", true), ("Owner", false)] {
        let application = compilation(&format!(
            r#"
            module app;
            async func pause() {{}}
            struct Owner {{ async finalize() {{ await pause(); }} }}
            func discard<T>(pos value: T) {{}}
            func demand<T>() -> i32 {{ let handler: func(pos value: T) = discard<T>; return 0; }}
            trait Source {{
                type Item;
                func select(value: i32 = demand<Item>()) {{}} func outer() {{ self.select(); }}
            }}
            struct Producer {{ marker: i32; }}
            impl ProducerSource = Producer(Source) {{ type Item = {item}; }}
            async func main() {{ let producer = Producer {{ marker = 0 }}; producer.outer(); }}
            "#
        ));

        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            );
        }
    }
}

#[test]
fn cleanup_reports_keep_borrows_only_when_cleanup_can_report() {
    // A destructor that retains a `with` exit error can report, so its borrow must stay live.
    for drop in [
        "make_and_drop_guard(Guard { value = r });",
        "make_and_drop<Guard>(Guard { value = r });",
    ] {
        let source = format!(
            r#"
            module app;
            struct Value {{ mut value: bool; }}
            struct Incident {{ value: &bool; }}
            struct Resource
            {{
                value: &bool;
                enter() -> &bool {{ return self.value; }}
                exit(pos lease: &bool) -> Result<unit, Incident> {{ return Error(Incident {{ value = lease }}); }}
            }}
            struct Guard
            {{
                value: &bool;
                destruct() {{ let resource = Resource {{ value = self.value }}; _ = with lease = resource {{ return; }}; }}
            }}
            async func hold(pos guard: Guard) {{}}
            async func hold_any<T>(pos value: T) {{}}
            func make_and_drop<T>(pos value: T) {{ let pending = hold_any<T>(value); }}
            func make_and_drop_guard(pos value: Guard) {{ let pending = hold(value); }}
            func wrap(pos r: &bool) {{ {drop} }}
            func main()
            {{
                _ = catch
                {{
                    {{
                        let first = Value {{ value = true }};
                        wrap(&first.value);
                    }}
                    panic("");
                    yield unit;
                }};
            }}
            "#
        );

        let application = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            DiagnosticKind::CheckingEscapingStorageDependency,
        );
    }

    // A destructor that reports nothing keeps no borrow in the generic call's report.
    let application = compilation(
        r#"
        module app;
        struct Probe { count: &u32; destruct() {} }
        struct Table<T> { mut value: T?; }
        func insert<T>(pos table: &mut Table<T>, pos value: T, pos keep: bool)
        {
            if keep { table.value = value; }
        }
        func main()
        {
            let count: u32 = 0;
            let mut table: Table<Probe> = { value = none };
            insert<Probe>(&mut table, { count = &count }, keep = false);
            let read = count;
        }
        "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}
