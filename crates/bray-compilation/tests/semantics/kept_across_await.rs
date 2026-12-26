//! Values that an async body keeps while it waits, when the task can continue on another thread.

use bray_diagnostics::{DiagnosticKind, SeverityKind};
use bray_messages::DiagnosticRenderer;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    struct Raw { address: DataPointer<u8>; }
    func sink(pos value: Raw) {}
    func raw() -> Raw { panic(""); }
    async func pause() {}"#;

/// Returns the line of each error in a module with [`DECLARATIONS`] and `body`, counted from the first line of `body`,
/// with the line of the `await` that the error names.
fn kept_values(body: &str) -> Vec<(isize, isize)> {
    kept(body, DiagnosticKind::CheckingValueKeptAcrossAwait)
}

/// Returns the same as [`kept_values`] for errors of another kind.
fn kept(body: &str, kind: DiagnosticKind) -> Vec<(isize, isize)> {
    let source = format!("module app;\nusing core.memory;{DECLARATIONS}\n{body}");
    let first = isize::try_from(source.matches('\n').count() - body.matches('\n').count()).expect("fits");
    let compilation = compilation(&source);

    let line = |span: bray_source::SourceSpan| {
        let start = usize::try_from(compilation.text_span(span).start().bytes()).expect("a source offset fits");

        isize::try_from(source[..start].matches('\n').count()).expect("fits") + 1 - first
    };

    let errors = compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .collect::<Vec<_>>();

    assert!(errors.iter().all(|diagnostic| diagnostic.kind() == kind), "{body}\n{errors:?}");

    errors
        .iter()
        .map(|diagnostic| {
            let [suspension] = diagnostic.related_locations() else {
                panic!("the error names the await: {diagnostic:?}");
            };

            (
                line(diagnostic.primary_span().expect("an error points at the value")),
                line(suspension.span()),
            )
        })
        .collect()
}

#[test]
fn a_value_that_cant_move_to_another_thread_needs_one_thread_to_be_kept_across_an_await() {
    let body = "async func keep() -> u64
        {
            let local: Raw = raw();
            let count: u64 = 3;
            await pause();
            _ = local;
            return count;
        }";

    assert_eq!(kept_values(body), [(3, 5)]);

    let required = body.replace("-> u64", "-> u64 requires(same_thread_execution())");

    assert_eq!(kept_values(&required), []);
}

#[test]
fn a_generator_can_be_kept_across_an_await_when_its_elements_can_move() {
    let body = "async func keep(pos count: usize)
        {
            let values = { each digit in 0..count { yield digit; } };
            let raws = { each digit in 0..count { yield raw(); } };
            await pause();
            for value in move values { _ = value; }
            for item in move raws { sink(item); }
        }";

    assert_eq!(kept_values(body), [(4, 5)]);
}

#[test]
fn a_value_is_kept_only_while_it_exists() {
    for body in [
        // It ends before the await.
        "async func keep()
        {
            let local: Raw = raw();
            sink(local);
            await pause();
        }",
        // It exists only after the await.
        "async func keep()
        {
            await pause();
            let local: Raw = raw();
            _ = local;
        }",
    ] {
        assert_eq!(kept_values(body), [], "{body}");
    }
}

#[test]
fn a_value_that_came_in_through_a_parameter_is_kept_as_declared() {
    for body in [
        "async func keep<T>(pos given: T) with(disposable<T>())
        {
            await pause();
            _ = given;
        }",
        "async func keep<T>(pos given: T) with(disposable<T>())
        {
            let local = given;
            await pause();
            _ = local;
        }",
    ] {
        assert_eq!(kept_values(body), [], "{body}");
    }
}

#[test]
fn what_the_declaration_states_about_a_type_parameter_decides_whether_its_values_can_move() {
    let body = "async func keep<T>(pos make: func() -> T) with(disposable<T>())
        {
            let local: T = make();
            await pause();
            _ = local;
        }";

    assert_eq!(kept_values(body), [(3, 4)]);

    let stated = body.replace("with(disposable<T>())", "with(disposable<T>(), transferable<T>())");

    assert_eq!(kept_values(&stated), []);
}

#[test]
fn a_value_is_reported_once_at_the_first_await_that_keeps_it() {
    let body = "async func keep()
        {
            let local: Raw = raw();
            await pause();
            await pause();
            _ = local;
        }";

    assert_eq!(kept_values(body), [(3, 4)]);
}

#[test]
fn a_method_relies_on_what_its_type_states_about_a_type_parameter() {
    let body = "struct Box<T> with(transferable<T>(), disposable<T>())
        {
            make: func() -> T;

            async func keep()
            {
                let local: T = self.make();
                await pause();
                _ = local;
            }
        }";

    assert_eq!(kept_values(body), []);
}

#[test]
fn a_borrow_of_a_parameter_came_in_through_the_parameter() {
    let body = "struct Holder<T> { value: T; }

        async func keep<T>(pos given: &Holder<T>)
        {
            let local: &T = &given.value;
            await pause();
            _ = local;
        }";

    assert_eq!(kept_values(body), []);
}

#[test]
fn a_value_moved_into_the_awaited_call_is_kept_across_the_await() {
    let body = "async func draw(pos canvas: Raw)
        {
            await pause();
            sink(canvas);
        }

        async func show()
        {
            let canvas: Raw = raw();
            await draw(canvas);
        }";

    assert_eq!(kept_values(body), [(10, 10)]);

    let required = body.replace("show()", "show() requires(same_thread_execution())");

    assert_eq!(kept_values(&required), []);

    let given = body.replace(
        "show()
        {
            let canvas: Raw = raw();",
        "show(pos canvas: Raw)
        {",
    );

    assert_eq!(kept_values(&given), []);
}

#[test]
fn a_value_that_can_move_whenever_the_parameters_can_needs_no_requirement() {
    let body = "async func keep<T>(PARAMETER, pos make: func() -> T) with(disposable<T>())
        {
            let local: T = make();
            await pause();
            _ = local;
        }";

    for parameter in [
        "pos given: Raw",
        "pos given: &(T, Raw)",
        "pos given: &[Future<T>; 2]",
    ] {
        let body = body.replace("PARAMETER", parameter);

        assert_eq!(kept_values(&body), [], "{body}");
    }

    // The body only changes its thread when its input can, and then the value can move as well.
    for parameter in [
        "pos given: &T",
        "pos given: &Task<T>",
        "pos given: &(T, u64)",
    ] {
        let body = body.replace("PARAMETER", parameter);

        assert_eq!(kept_values(&body), [], "{body}");
    }

    // These can move whether or not the value can.
    for parameter in ["pos given: u64", "pos given: &func() -> T"] {
        let body = body.replace("PARAMETER", parameter);

        assert_eq!(kept_values(&body), [(3, 4)], "{body}");
    }
}

#[test]
fn an_awaited_task_is_kept_until_it_ends() {
    let body = "async func produce<T>(pos make: func() -> T) -> T with(disposable<T>())
        {
            await pause();
            return make();
        }

        async func keep<T>(PARAMETER) with(disposable<T>())
        {
            _ = await produce<T>(make).start().OPERATION();
        }";

    for operation in ["join", "cancel"] {
        let body = body.replace("OPERATION", operation);
        let alone = body.replace("PARAMETER", "pos make: func() -> T");

        assert!(matches!(kept_values(&alone)[..], [(9, 9)]), "{alone}");

        for accepted in [
            alone.replace(
                "with(disposable<T>())\n        {\n            _",
                "with(disposable<T>(), transferable<T>())\n        {\n            _",
            ),
            body.replace("PARAMETER", "pos make: func() -> T, pos given: &T"),
        ] {
            assert_eq!(kept_values(&accepted), [], "{accepted}");
        }
    }
}

#[test]
fn a_method_of_a_value_that_can_never_move_stays_on_one_thread() {
    let body = "struct Window
        {
            surface: Raw;

            async func keep()
            {
                let local: Raw = raw();
                await pause();
                _ = local;
            }
        }";

    assert_eq!(kept_values(body), []);
}

#[test]
fn a_result_that_can_never_move_does_not_replace_the_declaration() {
    let body = "async func keep() -> Raw
        {
            let local: Raw = raw();
            await pause();
            return local;
        }";

    assert_eq!(kept_values(body), [(3, 4)]);
}

#[test]
fn a_value_that_a_call_returned_is_kept_when_the_awaited_call_takes_it() {
    let body = "async func draw(pos canvas: Raw)
        {
            let local: Raw = raw();
            await pause();
            sink(canvas);
            sink(local);
        }

        async func show()
        {
            await draw(raw());
        }";

    assert_eq!(kept_values(body), [(11, 11)]);
}

#[test]
fn a_kept_loop_cursor_is_named_by_its_type() {
    // The elements hold a raw pointer, so neither they nor the cursor over them can move to another thread.
    let source = "module app;
        using core.memory;

        struct Owner { address: DataPointer<u8>; }

        async func pause() {}

        func open() -> Owner { panic(\"\"); }

        async func first(pos count: usize)
        {
            let owners = { each digit in 0..count { yield open(); } };
            let owner: Owner = for item in move owners { await pause(); break item; } else { panic(\"\"); };
        }";

    let application = compilation(source);

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), DiagnosticKind::CheckingValueKeptAcrossAwait);

    let messages = application
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingValueKeptAcrossAwait)
        .map(|diagnostic| DiagnosticRenderer::english().render(diagnostic).message().to_owned())
        .collect::<Vec<_>>();

    assert!(
        messages
            .iter()
            .any(|message| message.contains("GeneratorMoveCursor<app.Owner>")),
        "{messages:#?}"
    );

    // The cursor comes from what the loop walks, so its error points there.
    let cursor = application
        .check_diagnostics()
        .iter()
        .find(|diagnostic| {
            DiagnosticRenderer::english()
                .render(diagnostic)
                .message()
                .contains("GeneratorMoveCursor<app.Owner>")
        })
        .and_then(|diagnostic| diagnostic.primary_span())
        .expect("the cursor's error points at the source");

    let start = usize::try_from(application.text_span(cursor).start().bytes()).expect("a source offset fits");

    assert!(source[start..].starts_with("owners {"), "{}", &source[start..]);

    assert!(
        messages.iter().all(|message| !message.contains("unknown type")),
        "{messages:#?}"
    );
}

#[test]
fn a_borrow_of_a_thread_local_static_needs_one_thread_to_be_kept_across_an_await() {
    let kept_borrows = |body: &str| kept(body, DiagnosticKind::CheckingThreadBorrowKeptAcrossAwait);

    let declarations = "@thread_local static Cache: u32 = 0;
        struct Holder { value: &u32; }
        @thread_local static Current: Holder = Holder { value = &Cache };
        async func read(pos value: &u32) -> u32 { await pause(); return value.*; }
        async func keep() -> u32
        {
            BODY
        }";

    for body in [
        "let value: &u32 = &Cache; await pause(); return value.*;",
        "let holder: Holder = Holder { value = &Cache }; await pause(); return holder.value.*;",
        "let holder: Holder = Holder { value = &Cache }; let lent = &holder; await pause(); return lent.value.*;",
        // A static of the same thread holds the borrow.
        "let value: &u32 = Current.value; await pause(); return value.*;",
        // The awaited call runs on the thread that continues this body.
        "return await read(&Cache);",
        "let pending = read(&Cache); return await pending;",
        // The thread that started the task can end while the task runs.
        "return try await read(&Cache).start().join();",
        "let task = read(&Cache).start(); await pause(); return try await task.join();",
    ] {
        let body = declarations.replace("BODY", body);
        let found = kept_borrows(&body);

        assert!(matches!(found[..], [(7, 7)]), "{body}: {found:?}");

        let required = body.replace("keep() -> u32", "keep() -> u32 requires(same_thread_execution())");

        assert_eq!(kept_borrows(&required), [], "{required}");

        let shared = body.replace("@thread_local ", "");

        assert_eq!(kept_borrows(&shared), [], "{shared}");
    }

    let body = declarations.replace("BODY", "let value: &u32 = &Cache; await pause(); return value.*;");
    let compilation = compilation(&format!("module app;\nusing core.memory;{DECLARATIONS}\n{body}"));

    assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingThreadBorrowKeptAcrossAwait,
    );

    for body in [
        "let value: u32 = Cache; await pause(); return value;",
        "let value: &u32 = &Cache; let count = value.*; await pause(); return count;",
        "await pause(); let value: &u32 = &Cache; return value.*;",
    ] {
        assert_eq!(kept_borrows(&declarations.replace("BODY", body)), [], "{body}");
    }
}
