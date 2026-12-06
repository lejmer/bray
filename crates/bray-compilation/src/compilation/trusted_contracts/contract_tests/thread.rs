use bray_diagnostics::{DiagnosticKind, SeverityKind};

use crate::test_support::{diagnostic_at_call, source_function_body_key};

const THREAD_STATE: &str = r#"
    module app;

    using std.thread;

    struct Context
    {
        value: &mut i32;
    }

    func observe(pos state: Context)
        requires(blocking_execution(), compute_execution())
    {
        _ = state;
    }

    func conflict()
        requires(blocking_execution())
    {
        let mut value: i32 = 1;
        let state: Context = { value = &mut value };

        let mut thread: std.thread.Thread<unit> = match std.thread.start<Context, unit>(observe, state)
        {
            case Ok(thread) { yield thread; }
            case Error(_) { panic("native thread creation failed"); }
        };

        value = 2;

        _ = thread.join();
    }

    func joined()
        requires(blocking_execution())
    {
        let mut value: i32 = 1;
        let state: Context = { value = &mut value };

        let mut thread: std.thread.Thread<unit> = match std.thread.start<Context, unit>(observe, state)
        {
            case Ok(thread) { yield thread; }
            case Error(_) { panic("native thread creation failed"); }
        };

        _ = thread.join();

        value = 3;
    }

    func escape() -> std.thread.Thread<unit>
    {
        let mut value: i32 = 1;
        let state: Context = { value = &mut value };

        let thread: std.thread.Thread<unit> = match std.thread.start<Context, unit>(observe, state)
        {
            case Ok(thread) { yield thread; }
            case Error(_) { panic("native thread creation failed"); }
        };

        return thread;
    }

    func caller()
        requires(blocking_execution())
    {
        let mut thread: std.thread.Thread<unit> = escape();

        _ = thread.join();
    }
"#;

#[test]
#[ignore = "tier:proof"]
fn native_thread_owners_retain_borrowed_state_until_joined() {
    let application = crate::test_support::production_standard_library_compilation(
        crate::SelectedTarget::for_native(bray_target::NativeTarget::X86_64WindowsMsvc),
        THREAD_STATE,
    );

    for (name, expected) in [
        ("joined", None),
        ("caller", None),
        ("conflict", Some((DiagnosticKind::CheckingConflictingBorrow, "value = 2"))),
        (
            "escape",
            Some((DiagnosticKind::CheckingEscapingStorageDependency, "return thread")),
        ),
    ] {
        let key = source_function_body_key(&application, name);
        let source_id = key.source().syntax().source_id();

        let checked = application.lowered_unit(key).expect("fixture callable must lower successfully");

        let Some((kind, site)) = expected else {
            assert!(!checked.diagnostics().has_errors(), "{name}: {:?}", checked.diagnostics());

            continue;
        };

        bray_testing::assert_goal_state_diagnostic_kind(checked.diagnostics(), kind);

        let mut errors = checked
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error);

        assert!(
            errors.all(|diagnostic| diagnostic_at_call(diagnostic, source_id, THREAD_STATE, site)),
            "{name}: {:?}",
            checked.diagnostics()
        );
    }
}
