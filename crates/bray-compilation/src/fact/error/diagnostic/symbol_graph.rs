use bray_diagnostics::{DiagnosticFailureFact, DiagnosticSemanticQueryFailure};

pub(crate) fn diagnostic_symbol_capacity_failure(index: usize) -> DiagnosticSemanticQueryFailure {
    DiagnosticSemanticQueryFailure::new("symbol_capacity", "symbol_capacity_exceeded", []).with_facts([
        DiagnosticFailureFact::RequestedCount(super::diagnostic_context::natural(index)),
    ])
}
