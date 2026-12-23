use std::sync::Arc;

use bray_bound_tree::CheckedPatterns;
use bray_compilation::Compilation;
use bray_diagnostics::{DiagnosticKind, DiagnosticResult, SeverityKind};

use crate::test_support::{compilation, source_callable_body_key, source_function_diagnostics};

/// Returns the errors of some source with the text that each one points at, in source order.
pub(crate) fn source_errors(source: &str) -> Vec<(DiagnosticKind, String)> {
    let compilation = compilation(source);

    let mut errors = compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let span = diagnostic
                .primary_span()
                .unwrap_or_else(|| panic!("an error has a source: {diagnostic:?}"));

            let range = compilation.text_span(span).range();

            let text = range.slice_str(source).expect("an error lies in the source");

            (range.start(), diagnostic.kind(), text.to_owned())
        })
        .collect::<Vec<_>>();

    errors.sort_by_key(|(start, ..)| *start);

    errors.into_iter().map(|(_, kind, text)| (kind, text)).collect()
}

/// Compares the errors of some source with the expected ones, and names `case` when they differ.
pub(crate) fn assert_source_errors(source: &str, expected: &[(DiagnosticKind, &str)], case: &str) {
    let errors = source_errors(source);
    let errors = errors.iter().map(|(kind, text)| (*kind, text.as_str())).collect::<Vec<_>>();

    assert_eq!(errors, expected, "{case}");
}

pub(crate) fn custom_index_storage_compilation(body: &str) -> Compilation {
    compilation(&format!(
        r#"module app;

struct Item
{{
    mut value: i32;
}}

struct Values
{{
    mut first: Item;
    mut second: Item;
}}

impl Values(ElementIndex<i32>)
{{
    type Output = Item;

    func index(pos selector: &i32) -> &Item
    {{
        return &self.first;
    }}
}}

impl Values(MutableElementIndex<i32>)
{{
    type Output = Item;

    mut func index(pos selector: &i32) -> &mut Item
    {{
        return &mut self.second;
    }}
}}

{body}"#
    ))
}

/// Returns the pattern analysis of the only source callable body.
pub(crate) fn source_callable_patterns(compilation: &Compilation) -> Arc<DiagnosticResult<CheckedPatterns>> {
    compilation
        .patterns(source_callable_body_key(compilation))
        .unwrap_or_else(|error| panic!("pattern analysis must be available: {error:?}"))
}

/// Asserts that the only source callable has one exhaustive match and no pattern diagnostics.
#[track_caller]
pub(crate) fn assert_exhaustive_single_match(compilation: &Compilation) {
    let analysis = source_callable_patterns(compilation);

    let [coverage] = analysis.value().matches() else {
        panic!("test source must contain one match expression");
    };

    assert!(coverage.is_exhaustive(), "{analysis:?}");

    assert!(analysis.diagnostics().is_empty(), "{:?}", analysis.diagnostics());
}

/// Asserts that storage-flow analysis of a source function reports no errors.
#[track_caller]
pub(crate) fn assert_storage_flow_error_free(compilation: &Compilation, function: &str) {
    let diagnostics = source_function_diagnostics(compilation, function);

    assert!(!diagnostics.has_errors(), "{function}: {diagnostics:?}");
}
