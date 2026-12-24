use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_outcome;

use super::fixtures::{compilation, execution_consumer};

const API: &str = r#"
    module api;

    trait Named
    {
        func name() -> i32;
    }

    trait Shown
        with(Self: Named)
    {
        const func at(step: i32 = 1) -> i32
            executes(pure, total);

        func show() -> i32
            requires(assert(self.at() > 0))
        {
            return self.name();
        }
    }
"#;

/// Checks a package that uses the traits of another package.
#[track_caller]
fn assert_consumer(source: &str, expected: Option<DiagnosticKind>) {
    let consumer = execution_consumer(
        &compilation(API),
        &format!(
            "module app;
            using example.package.api;
            struct Plain {{}}
            {}",
            source.replace("API", "example.package.api")
        ),
    );

    assert_goal_state_diagnostic_outcome(consumer.check_diagnostics(), expected, source);
}

const SHOWN: &str = "impl Plain(API.Shown)
    {
        const func at(step: i32 = 2) -> i32 executes(pure, total) { return step; }
    }";

const NAMED: &str = "impl Plain(API.Named) { func name() -> i32 { return 1; } }";

#[test]
fn a_type_meets_the_constraints_on_self_of_another_package() {
    assert_consumer(&format!("{NAMED} {SHOWN}"), None);
    assert_consumer(SHOWN, Some(DiagnosticKind::CheckingTraitConstraintUnsatisfied));
}

#[test]
fn a_view_call_omits_an_argument_in_a_condition_of_another_package() {
    assert_consumer(
        &format!(
            "{NAMED} {SHOWN}
            func through(pos value: &view API.Shown) -> i32 {{ return value.show(); }}
            func generic<S>(pos value: &S) -> i32 with(S: API.Shown) {{ return value.show(); }}"
        ),
        None,
    );
}
