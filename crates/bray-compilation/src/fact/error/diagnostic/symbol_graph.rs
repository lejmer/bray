use bray_diagnostics::{DiagnosticPresentedValue, DiagnosticSemanticQueryFailure, DiagnosticSemanticQueryReason};

pub(crate) fn diagnostic_symbol_capacity_failure(index: usize) -> DiagnosticSemanticQueryFailure {
    DiagnosticSemanticQueryFailure::new(DiagnosticSemanticQueryReason::SymbolCapacityExceeded, [])
        .with_presented_values([DiagnosticPresentedValue::ActualValue(
            super::diagnostic_context::natural(index),
        )])
}
