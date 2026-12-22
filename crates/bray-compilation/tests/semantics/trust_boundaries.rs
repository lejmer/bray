//! Tests that a body marks the operations that rely on trust, and that `uses(...)` lists their capabilities.

use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::fixtures::source_errors;

const HEADER: &str = "
    trusted module app;
    using core.memory;
    using core.target;

    trusted predicate ready();

    trusted func act() requires(trusted ready()) {}

    trusted func wrapper() -> u32 { return 3; }

    @link(name = \"native\")
    @symbol(name = \"native_call\")
    @abi(c)
    extern trusted func native_call() uses(foreign_call);
";

/// Returns the errors of `body` in a module with a few trusted declarations, without the ones about the missing native
/// library.
fn errors(body: &str) -> Vec<(DiagnosticKind, String)> {
    let mut errors = source_errors(&format!("{HEADER}{body}"));

    errors.retain(|(kind, _)| *kind != DiagnosticKind::CheckingUnavailableNativeLinkInput);

    errors
}

fn missing(source: &str) -> (DiagnosticKind, String) {
    (DiagnosticKind::CheckingMissingTrustBoundary, source.to_owned())
}

fn redundant(source: &str) -> (DiagnosticKind, String) {
    (DiagnosticKind::CheckingRedundantTrustBoundary, source.to_owned())
}

#[test]
fn operations_that_rely_on_trust_need_a_trust_boundary() {
    for (declaration, unmarked) in [
        ("trusted func f() requires(trusted ready()) { MARK act(); }", "act()"),
        (
            "trusted func f(pos entry: trusted func() requires(trusted ready())) requires(trusted ready()) { MARK entry(); }",
            "entry()",
        ),
        ("trusted func f() uses(foreign_call) { MARK native_call(); }", "native_call()"),
        (
            "trusted func f(pos entry: @abi(c) func() -> u32) -> u32 uses(foreign_call) { return MARK entry(); }",
            "entry()",
        ),
        (
            "trusted func f() -> u32 uses(foreign_call)
            { let call = @abi(c) lambda() -> u32 { return 3; }; return MARK call(); }",
            "call()",
        ),
        // A value that nothing can doubt still comes out of raw memory.
        (
            "trusted func f(pos value: &u32) -> u32 uses(raw_memory)
            { return MARK core.memory.address_of<u32>(value).*; }",
            "core.memory.address_of<u32>(value).*",
        ),
        (
            "trusted func f(pos value: &mut u32) uses(raw_memory)
            { MARK core.memory.address_of_mut<u32>(value).* = 3; }",
            "core.memory.address_of_mut<u32>(value).*",
        ),
        (
            "trusted func f(pos value: &u32) -> &u32 uses(raw_memory, unchecked_alias)
            { return MARK &core.memory.address_of<u32>(value).*; }",
            "core.memory.address_of<u32>(value).*",
        ),
        (
            "trusted func f() -> never uses(intrinsic) { MARK core.target.abort(); }",
            "core.target.abort()",
        ),
        // Code that never runs still states its operations.
        (
            "trusted func f() -> u32 uses(foreign_call) { return 1; MARK native_call(); }",
            "native_call()",
        ),
    ] {
        assert_eq!(errors(&declaration.replace("MARK", "trusted")), [], "{declaration}");
        assert_eq!(errors(&declaration.replace("MARK ", "")), [missing(unmarked)], "{declaration}");
    }

    let source = format!("{HEADER} trusted func f() requires(trusted ready()) {{ act(); }}");

    assert_goal_state_diagnostic_kind(
        compilation(&source).check_diagnostics(),
        DiagnosticKind::CheckingMissingTrustBoundary,
    );
}

#[test]
fn a_trust_boundary_without_such_an_operation_is_redundant() {
    for (body, boundary) in [
        ("return trusted 3;", "trusted 3"),
        ("return trusted wrapper();", "trusted wrapper()"),
        ("let value: u32 = 3; return trusted(value);", "trusted(value)"),
        ("return trusted { yield wrapper(); };", "trusted { yield wrapper(); }"),
    ] {
        assert_eq!(
            errors(&format!("func f() -> u32 {{ {body} }}")),
            [redundant(boundary)],
            "{body}"
        );
    }

    let source = format!("{HEADER} func f() -> u32 {{ return trusted 3; }}");

    assert_goal_state_diagnostic_kind(
        compilation(&source).check_diagnostics(),
        DiagnosticKind::CheckingRedundantTrustBoundary,
    );
}

#[test]
fn one_trust_boundary_covers_every_operation_in_its_operand() {
    let source =
        "trusted func f() requires(trusted ready()) uses(foreign_call) { trusted { act(); native_call(); act(); }; }";

    assert_eq!(errors(source), []);
}

#[test]
fn a_lambda_marks_its_own_operations_and_lists_their_capabilities() {
    assert_eq!(
        errors(
            "trusted func f() uses(foreign_call) { let call = trusted lambda() uses(foreign_call) { trusted native_call(); }; call(); trusted native_call(); }"
        ),
        []
    );

    let unmarked = "trusted lambda() uses(foreign_call) { native_call(); }";

    assert_eq!(
        errors(&format!("func f() {{ let call = {unmarked}; }}")),
        [missing("native_call()")]
    );

    assert_eq!(
        errors(&format!("func f() {{ let call = trusted ({unmarked}); }}")),
        [
            redundant(&format!("trusted ({unmarked})")),
            missing("native_call()")
        ]
    );

    assert_eq!(
        errors("func f() { let call = lambda() { trusted native_call(); }; }"),
        [(
            DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable,
            "native_call()".to_owned()
        )]
    );
}

#[test]
fn a_default_value_uses_the_capabilities_of_its_callable() {
    let default = "pos value: u32 = { trusted native_call(); yield 3; }";

    assert_eq!(
        errors(&format!(
            "trusted func f({default}) -> u32 uses(foreign_call) {{ return value; }}"
        )),
        []
    );

    let forbidden = [(
        DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable,
        "native_call()".to_owned(),
    )];

    assert_eq!(errors(&format!("func f({default}) -> u32 {{ return value; }}")), forbidden);

    assert_eq!(
        errors("struct Holder { value: u32 = { trusted native_call(); yield 3; }; }"),
        forbidden
    );
}

#[test]
fn unreachable_is_valid_only_where_execution_never_gets() {
    let pick = |requires: &str| {
        format!(
            "func pick(pos value: u32) -> u32 {requires}
            {{
                if value == 0 {{ return 10; }}
                if value == 1 {{ return 11; }}

                core.target.unreachable();
            }}"
        )
    };

    assert_eq!(errors(&pick("requires(value < 2)")), []);

    assert_eq!(
        errors(&pick("")).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>(),
        [DiagnosticKind::CheckingRequirementNotProven]
    );
}
