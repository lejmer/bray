use crate::test_support::{pattern_compilation, source_callable_body_key};
use bray_bound_tree::{PatternOperation, PatternPredicate};
use std::sync::Arc;

#[test]
fn patterns_publish_exhaustive_boolean_match_coverage() {
    let compilation = pattern_compilation(concat!(
        "    let value: bool = true;\n",
        "    match value\n",
        "    {\n",
        "        case true\n",
        "        {\n",
        "        }\n",
        "\n",
        "        case false\n",
        "        {\n",
        "        }\n",
        "    }\n",
    ));

    let key = source_callable_body_key(&compilation);

    assert_eq!(
        compilation.state.checked_patterns.is_published(&key),
        Ok(false)
    );

    let analysis = match compilation.patterns(key.clone()) {
        Ok(analysis) => analysis,
        Err(error) => panic!("pattern analysis must be available: {error:?}"),
    };

    assert_eq!(
        compilation.state.checked_patterns.is_published(&key),
        Ok(true)
    );

    let repeated = match compilation.patterns(key) {
        Ok(analysis) => analysis,
        Err(error) => panic!("repeated pattern analysis must be available: {error:?}"),
    };

    assert!(Arc::ptr_eq(&analysis, &repeated));

    let [coverage] = analysis.value().matches() else {
        panic!("test source must contain one match expression");
    };

    assert!(coverage.is_exhaustive(), "{analysis:?}");
    assert!(coverage.unreachable_arms().is_empty());

    assert!(
        analysis.diagnostics().is_empty(),
        "{:?}",
        analysis.diagnostics()
    );

    let literal_patterns = analysis
        .value()
        .patterns()
        .iter()
        .filter(|pattern| matches!(pattern.test(), Some(PatternPredicate::Literal(_))))
        .collect::<Vec<_>>();

    assert_eq!(literal_patterns.len(), 2);

    assert!(literal_patterns.iter().all(|pattern| {
        pattern.operation() == PatternOperation::Observe
            && matches!(pattern.refinement(), Some(PatternPredicate::Literal(_)))
    }));
}
