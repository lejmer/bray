use bray_diagnostics::{DiagnosticKind, SeverityKind};

use crate::test_support::{diagnostic_at_call, source_function_body_key};

const THREAD_STATE: &str = r#"
    module app;

    using std.thread;

    func observe(pos state: &i32) -> bool
    {
        return state.* == 1;
    }

    func started()
    {
        let value: i32 = 1;

        _ = std.thread.start<&i32, bool>(observe, &value);
    }

    async func ended()
    {
        let mut value: i32 = 1;

        _ = await std.thread.run<&i32, bool>(observe, &value);

        value = 3;
    }

    async func conflict()
    {
        let mut value: i32 = 1;
        let running: Task<Result<bool, std.thread.ThreadError>> = std.thread.run<&i32, bool>(observe, &value).start();

        value = 2;

        _ = await running.join();
    }

    async func escape() -> Task<Result<bool, std.thread.ThreadError>>
    {
        let value: i32 = 1;
        let running: Task<Result<bool, std.thread.ThreadError>> = std.thread.run<&i32, bool>(observe, &value).start();

        return running;
    }
"#;

#[test]
#[ignore = "tier:proof"]
fn native_threads_keep_borrowed_state_until_they_end() {
    let application = crate::test_support::production_standard_library_compilation(
        crate::SelectedTarget::for_native(bray_target::NativeTarget::X86_64WindowsMsvc),
        THREAD_STATE,
    );

    for (name, expected) in [
        ("ended", None),
        // Nothing waits for a started thread, so its state can't hold a borrow.
        (
            "started",
            Some((
                DiagnosticKind::CheckingTypeConditionNotSatisfied,
                "std.thread.start<&i32, bool>",
            )),
        ),
        ("conflict", Some((DiagnosticKind::CheckingConflictingBorrow, "value = 2"))),
        (
            "escape",
            Some((DiagnosticKind::CheckingEscapingStorageDependency, "return running")),
        ),
    ] {
        let key = source_function_body_key(&application, name);
        let source_id = key.source().source_id();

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
            errors.all(|diagnostic| diagnostic_at_call(&application, diagnostic, source_id, THREAD_STATE, site)),
            "{name}: {:?}",
            checked.diagnostics()
        );
    }
}
