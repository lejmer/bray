use bray_diagnostics::DiagnosticKind;

use super::fixtures::{compilation, execution_consumer};

#[test]
fn values_of_imported_types_that_grow_in_a_constant_are_reported() {
    let provider = compilation(
        r#"
        module api;

        struct Node<const N: usize>
        {
            next: (box Node<N + 1>)?;
        }

        func discard<T>(pos value: T) with(disposable<T>()) {}
        "#,
    );

    for consume in [
        "",
        "example.package.api.discard<example.package.api.Node<0>>(node);",
    ] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
                module app;

                using example.package.api;

                func main()
                {{
                    let node: example.package.api.Node<0> =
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
            DiagnosticKind::CheckingEndlessType,
        );
    }
}

/// A type can grow through a type of another package, whose own fields say that it contains its argument.
#[test]
fn types_that_grow_through_imported_types_are_reported() {
    let provider = compilation(
        r#"
        module api;

        struct Holder<T>
        {
            value: box T;
        }

        struct Pointer<T>
        {
            target: DataPointer<T>;
        }

        union Tree<T>
        {
            Leaf(value: T);
            Branch(left: box Tree<T>, right: box Tree<T>);
        }
        "#,
    );

    for (field, growing) in [
        ("Holder<Node<(T,)>>", true),
        ("Tree<Node<(T,)>>", true),
        ("Holder<Node<T>>", false),
        ("Pointer<Node<(T,)>>", false),
    ] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
                module app;

                using example.package.api;

                struct Node<T>
                {{
                    next: (example.package.api.{field})?;
                }}
                "#,
            ),
        );

        let diagnostics = consumer.check_diagnostics();

        if growing {
            bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingGrowingType);
        } else {
            assert!(diagnostics.is_empty(), "{field}: {diagnostics:?}");
        }
    }
}

#[test]
fn types_that_grow_through_raw_buffers_are_reported() {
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
        DiagnosticKind::CheckingGrowingType,
    );
}
