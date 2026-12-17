use bray_base::NonEmptySharedStr;
use bray_diagnostics::{DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticRelatedLocationKind};
use bray_symbols::{NativeLinkKind, NativeLinkRequirement};
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::{
    TRUSTED_CALLER_OF_FOREIGN_CALL_SOURCE, compilation, compilation_with_options, diagnostic_kinds,
    source_function_body_key,
};
use crate::{Compilation, CompilationOptions, WorkerBudget};

#[test]
fn an_undeclared_capability_names_it_and_says_how_to_declare_it() {
    let compilation = foreign_caller("");

    let diagnostics = body_diagnostics(&compilation, "outer");

    assert_eq!(
        diagnostic_kinds(&diagnostics),
        [DiagnosticKind::CheckingUndeclaredTrustedCapability]
    );

    let diagnostic = bray_testing::single_diagnostic(&diagnostics);

    assert_eq!(
        diagnostic.args(),
        &[DiagnosticArg::referenced_name(
            bray_testing::diagnostic_name("foreign_call")
        )]
    );

    assert!(diagnostic.primary_span().is_some());

    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::CheckingUndeclaredTrustedCapability);

    let rendered = bray_messages::DiagnosticRenderer::english().render(diagnostic);

    assert_eq!(
        rendered.notes().iter().map(|note| note.message()).collect::<Vec<_>>(),
        ["Add 'foreign_call' to the declaration's `uses(...)` clause."]
    );
}

#[test]
fn a_call_through_a_callable_value_uses_only_what_its_calling_convention_needs() {
    for (abi, declaration, expected) in [
        ("", "", None),
        ("", "uses(raw_memory)", Some(DiagnosticKind::CheckingUnusedTrustedCapability)),
        ("@abi(c)", "uses(foreign_call)", None),
        ("@abi(c)", "", Some(DiagnosticKind::CheckingUndeclaredTrustedCapability)),
    ] {
        let compilation = compilation(&format!(
            r#"
            trusted module app;

            trusted func outer(
                pos entry: {abi} trusted func() -> u32 uses(raw_memory),
            )
                {declaration}
            {{
                _ = trusted entry();
            }}
            "#
        ));

        assert_eq!(
            diagnostic_kinds(&body_diagnostics(&compilation, "outer")),
            expected.into_iter().collect::<Vec<_>>(),
            "{abi} {declaration}"
        );
    }
}

#[test]
fn an_unused_capability_points_at_its_declaration() {
    let compilation = compilation(
        r#"
        trusted module app;

        trusted func unused()
            uses(foreign_call) {}
    "#,
    );

    let diagnostics = body_diagnostics(&compilation, "unused");

    assert_eq!(
        diagnostic_kinds(&diagnostics),
        [DiagnosticKind::CheckingUnusedTrustedCapability]
    );

    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::CheckingUnusedTrustedCapability);

    let diagnostic = bray_testing::single_diagnostic(&diagnostics);

    assert_eq!(
        diagnostic
            .primary_span()
            .unwrap_or_else(|| panic!("an unused capability keeps its declaration"))
            .range()
            .len()
            .bytes(),
        12
    );
}

#[test]
fn an_ordinary_function_cannot_use_a_capability() {
    let compilation = compilation(
        r#"
        trusted module app;

        @link(name = "native")
        @symbol(name = "native_call")
        @abi(c)
        extern trusted func native_call()
            uses(foreign_call);

        func ordinary()
        {
            trusted native_call();
        }
    "#,
    );

    let diagnostics = body_diagnostics(&compilation, "ordinary");

    assert_eq!(
        diagnostic_kinds(&diagnostics),
        [DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable]
    );

    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable);
}

#[test]
fn an_undeclared_capability_points_at_every_call_that_uses_it() {
    let compilation = foreign_caller_with_body("", "    native_call();\n    native_call();\n    native_call();\n");

    let diagnostics = body_diagnostics(&compilation, "outer");

    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::CheckingUndeclaredTrustedCapability);

    let diagnostic = bray_testing::single_diagnostic(&diagnostics);

    assert_eq!(diagnostic.related_locations().len(), 2);

    assert!(
        diagnostic
            .related_locations()
            .iter()
            .all(|related| related.kind() == DiagnosticRelatedLocationKind::RequirementOrigin)
    );
}

#[test]
fn exactly_the_used_capabilities_are_accepted() {
    let compilation = foreign_caller("    uses(foreign_call)\n");

    assert!(body_diagnostics(&compilation, "outer").is_empty());
}

#[test]
fn package_diagnostics_report_an_undeclared_capability() {
    let compilation = foreign_caller("");

    assert!(
        compilation
            .semantic_diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingUndeclaredTrustedCapability)
    );
}

#[test]
fn a_wrapper_does_not_use_what_its_callee_uses() {
    let compilation = compilation(TRUSTED_CALLER_OF_FOREIGN_CALL_SOURCE);

    assert!(body_diagnostics(&compilation, "outer").is_empty());
}

fn body_diagnostics(compilation: &Compilation, name: &str) -> DiagnosticBag {
    compilation
        .lowered_unit(source_function_body_key(compilation, name))
        .unwrap_or_else(|error| panic!("{name} lowers: {error:?}"))
        .diagnostics()
        .clone()
}

fn foreign_caller(outer_contract: &str) -> Compilation {
    foreign_caller_with_body(outer_contract, "    native_call();\n")
}

fn foreign_caller_with_body(outer_contract: &str, body: &str) -> Compilation {
    let source = format!(
        r#"
            trusted module app;
            @link(name = "native")
            @symbol(name = "native_call")
            @abi(c)
            extern trusted func native_call()
                uses(foreign_call);
            trusted func outer()
            {outer_contract}{{
            {body}}}
        "#
    );

    let Some(link) = NonEmptySharedStr::try_new("native") else {
        panic!("test link name must be valid");
    };

    let options = CompilationOptions::new(
        WorkerBudget::serial(),
        bray_symbols::ProductKind::Library,
        crate::SelectedTarget::baseline(),
    )
    .with_native_link_inputs([NativeLinkRequirement::new(link, NativeLinkKind::Dynamic)]);

    compilation_with_options(&source, options)
}
