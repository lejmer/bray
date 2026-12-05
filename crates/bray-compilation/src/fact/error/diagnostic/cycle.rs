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
                DiagnosticFailureValue::KeyList(
                    facts
                        .iter()
                        .map(super::runtime_diagnostic::compilation_fact_kind)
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
