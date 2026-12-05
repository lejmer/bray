use bray_diagnostics::{
    DiagnosticEvaluationFailureDetail, DiagnosticFailureField, DiagnosticFailureValue,
};

use super::diagnostic_context::identity;

pub(crate) fn diagnostic_cycle_failure(
    cycle: &super::FactCycle,
) -> DiagnosticEvaluationFailureDetail {
    let facts = cycle.facts();

    DiagnosticEvaluationFailureDetail::new(
        "cycle",
        [
            DiagnosticFailureField::new(
                "fact_kinds",
                DiagnosticFailureValue::NameList(
                    facts
                        .iter()
                        .map(super::runtime_diagnostic::compilation_fact_kind)
                        .map(bray_diagnostics::DiagnosticName::new)
                        .collect(),
                ),
            ),
            DiagnosticFailureField::new(
                "fact_identities",
                DiagnosticFailureValue::IdentityList(
                    facts
                        .iter()
                        .map(identity)
                        .collect::<Vec<_>>()
                        .into_boxed_slice(),
                ),
            ),
        ],
    )
}
