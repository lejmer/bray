use bray_diagnostics::DiagnosticKind;

use super::fixtures::{compilation, execution_consumer};

#[test]
fn imported_growing_cleanup_shapes_report_the_analysis_limit() {
    let provider = compilation(
        r#"
        module api;

        struct Node<T>
        {
            next: Result<(box Node<(T,)>,), i32>?;
        }

        func discard<T>(pos value: T) with(disposable<T>()) {}
        "#,
    );

    for consume in [
        "",
        "example.package.api.discard<example.package.api.Node<i32>>(node);",
    ] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
                module app;

                using example.package.api;

                func main()
                {{
                    let node: example.package.api.Node<i32> =
                    {{
                        next = none
                    }};

                    {consume}
                }}
                "#,
            ),
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            consumer.check_diagnostics(),
            DiagnosticKind::CheckingCleanupRecursionLimitExceeded,
        );
    }
}

#[test]
fn growing_raw_buffer_cleanup_shapes_report_the_analysis_limit() {
    let source = r#"
        module app;

        using core.memory;
        using std.memory;

        struct Node<T>
        {
            children: std.memory.RawBuffer<Node<(T,)>>?;
        }

        func main()
        {
            let node: Node<i32> =
            {
                children = none
            };
        }
    "#;

    let application = super::fixtures::memory_library_compilation([source]);

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingCleanupRecursionLimitExceeded,
    );
}
