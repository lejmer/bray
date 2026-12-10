//! Exposes checker work counts to tests in other crates.

use std::cell::Cell;

thread_local! {
    static CLEANUP_PARTS: Cell<usize> = const { Cell::new(0) };
}

/// Returns how many lifecycle cleanup parts storage flow and execution replay have run on this thread.
pub fn cleanup_parts() -> usize {
    CLEANUP_PARTS.get()
}

pub(crate) fn count_cleanup_part() {
    CLEANUP_PARTS.set(CLEANUP_PARTS.get() + 1);
}

/// Whether a callable row's facts, together with one of its path conditions, establish that the callable's result
/// holds one union variant.
pub fn path_selects_result_variant(
    values: &bray_symbols::SemanticValueStore,
    row_guard: Option<bray_symbols::ConstantTermId>,
    path: Option<bray_symbols::ConstantTermId>,
    input_count: usize,
    variant: bray_symbols::UnionVariantSymbolId,
) -> bool {
    let mut known = Default::default();

    for term in row_guard.into_iter().chain(path) {
        crate::execution_guarantees::execution_condition_from_call_term(values, term, input_count)
            .expect("an exported row term decodes over its callable inputs")
            .assume(true, &mut known);
    }

    crate::ExecutionCondition::result().matches_variant(variant).prove(&known) == Some(true)
}
