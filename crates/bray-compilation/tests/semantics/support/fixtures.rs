use std::sync::Arc;

use bray_bound_tree::CheckedPatterns;
use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticResult;

use crate::test_support::{compilation, source_callable_body_key, source_function_storage_flow};

pub(crate) fn custom_index_storage_compilation(
    body: &str,
) -> Compilation {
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
pub(crate) fn source_callable_patterns(
    compilation: &Compilation,
) -> Arc<DiagnosticResult<CheckedPatterns>> {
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

    assert!(
        analysis.diagnostics().is_empty(),
        "{:?}",
        analysis.diagnostics()
    );
}

/// Asserts that storage-flow analysis of a source function reports no errors.
#[track_caller]
pub(crate) fn assert_storage_flow_error_free(compilation: &Compilation, function: &str) {
    let flow = source_function_storage_flow(compilation, function);

    assert!(!flow.diagnostics().has_errors(), "{function}: {:?}", flow.diagnostics());
}
