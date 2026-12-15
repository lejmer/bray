use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn self_in_free_function_signatures_is_reported() {
    for signature in [
        "func first(pos value: &Self) -> unit",
        "func first() -> Self",
        "func first<T>(pos value: T) -> unit\n        with(Self: Marker)",
    ] {
        let source = format!(
            r#"
                module app;

                trait Marker
                {{
                }}

                {signature}
                {{
                }}

                func main()
                {{
                }}
            "#
        );

        let application = compilation(&source);

        assert_goal_state_diagnostic_kind(application.check_diagnostics(), DiagnosticKind::BindingSelfOutsideType);
    }
}

#[test]
fn self_in_free_function_body_is_an_unresolved_name() {
    for function in ["func", "mut func"] {
        let source = format!(
            r#"
                module app;

                {function} first() -> i32
                {{
                    return self.x;
                }}

                func main()
                {{
                }}
            "#
        );

        let application = compilation(&source);

        assert_goal_state_diagnostic_kind(application.check_diagnostics(), DiagnosticKind::BindingUnresolvedName);
    }
}

#[test]
fn trait_closed_early_by_a_stray_brace_reports_the_following_members() {
    let application = compilation(
        r#"
            module app;

            trait Ordered
            {
                func first() -> bool;
                }

                func less(pos other: &Self) -> bool
                    with(Self: Ordered)
                {
                    return self.first();
                }
            }

            func main()
            {
            }
        "#,
    );

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), DiagnosticKind::BindingSelfOutsideType);
}

#[test]
fn implementation_closed_early_by_a_stray_brace_reports_the_following_members() {
    let application = compilation(
        r#"
            module app;

            struct Point
            {
                x: i32;
            }

            impl Point
            {
                func x() -> i32
                {
                    return self.x;
                }
                }

                func copy() -> Self
                {
                    return Point { x = self.x };
                }
            }

            func main()
            {
            }
        "#,
    );

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), DiagnosticKind::BindingSelfOutsideType);
}
