use crate::test_support::{compilation, pattern_compilation};
use bray_bound_tree::PatternPredicate;
use bray_diagnostics::{DiagnosticKind, DiagnosticRelatedLocationKind};
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn patterns_use_constant_paths_for_boolean_coverage() {
    let compilation = compilation(concat!(
        "module app;\n",
        "const yes: bool = true;\n",
        "const no: bool = false;\n",
        "func main(value: bool)\n",
        "{\n",
        "    match value\n",
        "    {\n",
        "        case yes\n",
        "        {\n",
        "        }\n",
        "\n",
        "        case no\n",
        "        {\n",
        "        }\n",
        "    }\n",
        "}\n",
    ));

    let analysis = crate::support::fixtures::source_callable_patterns(&compilation);

    let [coverage] = analysis.value().matches() else {
        panic!("test source must contain one match expression");
    };

    assert!(coverage.is_exhaustive(), "{analysis:?}");
    assert!(coverage.unreachable_arms().is_empty());

    assert!(analysis.diagnostics().is_empty(), "{:?}", analysis.diagnostics());

    assert_eq!(
        analysis
            .value()
            .patterns()
            .iter()
            .filter(|pattern| matches!(pattern.test(), Some(PatternPredicate::Constant(_))))
            .count(),
        2
    );
}

#[test]
fn patterns_report_subsumed_constant_alternatives() {
    let compilation = compilation(concat!(
        "module app;\n",
        "const yes: bool = true;\n",
        "func main(value: bool)\n",
        "{\n",
        "    match value\n",
        "    {\n",
        "        case yes | true\n",
        "        {\n",
        "        }\n",
        "\n",
        "        case false\n",
        "        {\n",
        "        }\n",
        "    }\n",
        "}\n",
    ));

    let analysis = crate::support::fixtures::source_callable_patterns(&compilation);

    let [coverage] = analysis.value().matches() else {
        panic!("test source must contain one match expression");
    };

    assert!(coverage.is_exhaustive(), "{analysis:?}");

    assert_eq!(
        crate::test_support::diagnostic_kinds(analysis.diagnostics()),
        [DiagnosticKind::CheckingUnreachablePatternAlternative]
    );

    let diagnostic = analysis
        .diagnostics()
        .by_kind(DiagnosticKind::CheckingUnreachablePatternAlternative)
        .next()
        .unwrap_or_else(|| panic!("subsumed alternative must be diagnosed"));

    assert_eq!(
        diagnostic
            .related_locations()
            .iter()
            .filter(|related| { related.kind() == DiagnosticRelatedLocationKind::CoveredByPattern })
            .count(),
        1
    );

    assert_goal_state_diagnostic_kind(analysis.diagnostics(), DiagnosticKind::CheckingUnreachablePatternAlternative);
}

#[test]
fn patterns_use_constant_guard_truth_for_coverage() {
    let compilation = compilation(concat!(
        "module app;\n",
        "const enabled: bool = true;\n",
        "const disabled: bool = false;\n",
        "func main(value: bool)\n",
        "{\n",
        "    match value\n",
        "    {\n",
        "        case true when disabled\n",
        "        {\n",
        "        }\n",
        "\n",
        "        case true when enabled\n",
        "        {\n",
        "        }\n",
        "\n",
        "        case false\n",
        "        {\n",
        "        }\n",
        "    }\n",
        "}\n",
    ));

    let analysis = crate::support::fixtures::source_callable_patterns(&compilation);

    let [coverage] = analysis.value().matches() else {
        panic!("test source must contain one match expression");
    };

    assert!(coverage.is_exhaustive(), "{analysis:?}");
    assert_eq!(coverage.unreachable_arms(), &[0]);

    assert_eq!(
        crate::test_support::diagnostic_kinds(analysis.diagnostics()),
        [DiagnosticKind::CheckingUnreachableMatchArm]
    );

    assert_goal_state_diagnostic_kind(analysis.diagnostics(), DiagnosticKind::CheckingUnreachableMatchArm);
}

#[test]
fn patterns_evaluate_closed_local_constant_patterns() {
    let compilation = pattern_compilation(concat!(
        "    const base: bool = true;\n",
        "    const yes: bool = base;\n",
        "    let value: bool = true;\n",
        "    match value\n",
        "    {\n",
        "        case yes\n",
        "        {\n",
        "        }\n",
        "\n",
        "        case false\n",
        "        {\n",
        "        }\n",
        "    }\n",
    ));

    crate::support::fixtures::assert_exhaustive_single_match(&compilation);
}

#[test]
fn constants_that_depend_on_a_generic_argument_cover_no_values() {
    for (last_arm, expected) in [
        ("case _ { yield 2; }", DiagnosticKind::CheckingUseOfMovedStorage),
        ("", DiagnosticKind::CheckingNonExhaustiveMatch),
    ] {
        let compilation = compilation(&format!(
            "module app;
             struct Item {{ id: i32; }}
             func discard(pos item: Item) {{}}
             func select<const N: u32>(pos value: u32, pos item: Item) -> u32
             {{
                 const LIMIT: u32 = N + 1;
                 discard(item);
                 discard(item);
                 return match value {{ case LIMIT {{ yield 1; }} {last_arm} }};
             }}"
        ));

        let kinds = compilation
            .check_diagnostics()
            .errors()
            .map(bray_diagnostics::Diagnostic::kind)
            .collect::<Vec<_>>();

        assert!(kinds.contains(&expected), "{last_arm}: {kinds:?}");
    }
}
