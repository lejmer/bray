use bray_diagnostics::{DiagnosticBag, DiagnosticEmissionEvaluationFailure, DiagnosticEmissionFailure};
use bray_symbols::ProductIdentity;
use bray_target::TargetIdentity;

use super::common::emission_failure_diagnostics;
use crate::fact::FactQueryError;

pub(super) fn query_failure_diagnostics(
    error: &FactQueryError,
    product: &ProductIdentity,
    target: &TargetIdentity,
) -> DiagnosticBag {
    if matches!(error, FactQueryError::Cancelled) {
        return DiagnosticBag::new();
    }

    emission_failure_diagnostics(
        DiagnosticEmissionFailure::Evaluation(diagnostic_evaluation_failure(error)),
        product,
        target,
    )
}

pub(crate) fn diagnostic_evaluation_failure(error: &FactQueryError) -> DiagnosticEmissionEvaluationFailure {
    match error {
        FactQueryError::Cancelled => DiagnosticEmissionEvaluationFailure::Cancelled,
        FactQueryError::Cycle(cycle) => {
            DiagnosticEmissionEvaluationFailure::Cycle(crate::fact::diagnostic_cycle_failure(cycle))
        }
        FactQueryError::SymbolCapacity { index } => {
            DiagnosticEmissionEvaluationFailure::SemanticQuery(crate::fact::diagnostic_symbol_capacity_failure(*index))
        }
        FactQueryError::UnsupportedCodegenProfile => {
            DiagnosticEmissionEvaluationFailure::Product(bray_diagnostics::DiagnosticProductQueryFailure::new(
                bray_diagnostics::DiagnosticProductQueryReason::CodegenTargetUnsupportedProfile,
                [],
            ))
        }
        FactQueryError::PackageInterface(error) => DiagnosticEmissionEvaluationFailure::Product(
            bray_diagnostics::DiagnosticProductQueryFailure::new(
                bray_diagnostics::DiagnosticProductQueryReason::InterfaceValidation,
                [],
            )
            .with_presented_values([
                bray_diagnostics::DiagnosticPresentedValue::InterfaceValidation(Box::new(error.diagnostic_failure())),
            ]),
        ),
        FactQueryError::ImportedQuery(error) => {
            DiagnosticEmissionEvaluationFailure::SemanticQuery(diagnostic_imported_query_failure(error))
        }
        FactQueryError::Runtime(error) => {
            DiagnosticEmissionEvaluationFailure::Runtime(crate::fact::diagnostic_fact_runtime_failure(error))
        }
        FactQueryError::SemanticValueStoreCreate(_) => DiagnosticEmissionEvaluationFailure::SemanticValueStoreCreate,
        FactQueryError::SemanticValueStore(error) => {
            DiagnosticEmissionEvaluationFailure::SemanticValue(crate::fact::diagnostic_semantic_value_failure(*error))
        }
        FactQueryError::BindingCapacity(error) => {
            DiagnosticEmissionEvaluationFailure::Binding(crate::fact::diagnostic_binding_failure(error))
        }
        FactQueryError::MirCapacity(_) => DiagnosticEmissionEvaluationFailure::MirCapacity,
        FactQueryError::SemanticQuery(error) => {
            DiagnosticEmissionEvaluationFailure::SemanticQuery(crate::fact::diagnostic_semantic_query_failure(error))
        }
        FactQueryError::Product(error) => {
            DiagnosticEmissionEvaluationFailure::Product(super::product_query::diagnostic_product_query_failure(error))
        }
        FactQueryError::Foreign(error) => {
            DiagnosticEmissionEvaluationFailure::Foreign(super::foreign_query::diagnostic_foreign_query_failure(error))
        }
    }
}

fn diagnostic_imported_query_failure(
    error: &crate::fact::ImportedQueryFailure,
) -> bray_diagnostics::DiagnosticSemanticQueryFailure {
    use crate::fact::ImportedQueryFailure as Error;

    match error {
        Error::InterfaceCapacityExceeded(index) => bray_diagnostics::DiagnosticSemanticQueryFailure::new(
            bray_diagnostics::DiagnosticSemanticQueryReason::ImportedInterfaceCapacityExceeded,
            [],
        )
        .with_presented_values([bray_diagnostics::DiagnosticPresentedValue::ActualValue(
            crate::fact::diagnostic_context::natural(*index),
        )]),
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{DiagnosticEmissionEvaluationFailure, DiagnosticInterfaceValidationFailure};

    use super::diagnostic_evaluation_failure;
    use crate::fact::FactQueryError;

    #[test]
    fn package_interface_conversion_preserves_the_typed_validation_failure() {
        let failure = diagnostic_evaluation_failure(&FactQueryError::PackageInterface(Box::new(
            bray_package_interface::InterfaceValidationError::InvalidMagic { actual: *b"not-bray" },
        )));

        let DiagnosticEmissionEvaluationFailure::Product(failure) = failure else {
            panic!("package-interface validation must remain a product query failure");
        };

        assert_eq!(
            failure.reason(),
            bray_diagnostics::DiagnosticProductQueryReason::InterfaceValidation
        );

        assert_eq!(
            failure.presented_values(),
            [
                bray_diagnostics::DiagnosticPresentedValue::InterfaceValidation(Box::new(
                    DiagnosticInterfaceValidationFailure::InvalidMagic { actual: *b"not-bray" },
                ))
            ]
        );
    }
}
