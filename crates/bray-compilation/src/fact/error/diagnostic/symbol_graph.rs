use bray_diagnostics::{DiagnosticFailureFact, DiagnosticSemanticQueryFailure, DiagnosticSemanticQueryReason};

pub(crate) fn diagnostic_symbol_capacity_failure(index: usize) -> DiagnosticSemanticQueryFailure {
    DiagnosticSemanticQueryFailure::new(DiagnosticSemanticQueryReason::SymbolCapacityExceeded, []).with_facts([
        DiagnosticFailureFact::RequestedCount(super::diagnostic_context::natural(index)),
    ])
}
