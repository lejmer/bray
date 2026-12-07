use bray_diagnostics::{DiagnosticFailureFact, DiagnosticFailureField, DiagnosticName, DiagnosticProductQueryFailure};

use crate::compilation::{ProductQueryError, ProductQueryFailure};
use crate::fact::diagnostic_context::{
    constant_value_kind, count_field, identity_field, key_field, name_field, natural, push_symbol,
};

pub(in crate::compilation::product_emission::diagnostics) fn diagnostic_product_query_failure(
    error: &ProductQueryError,
) -> DiagnosticProductQueryFailure {
    use ProductQueryFailure as Failure;

    let mut facts = Vec::new();

    let (reason, context) = match error.cause() {
        Failure::UnsupportedConstantValue { value, kind } => (
            "product_query_unsupported_constant_value",
            vec![
                identity_field("constant_value", value),
                key_field("constant_value_kind", constant_value_kind(kind)),
            ],
        ),
        Failure::GenericSubstitution { substitution, cause } => {
            let mut fields = vec![key_field(
                "substitution_cause",
                crate::fact::generic_substitution_reason(cause),
            )];

            crate::fact::push_generic_substitution_failure(&mut fields, cause);

            push_optional_identity(&mut fields, "substitution", substitution.as_ref());

            ("product_query_generic_substitution", fields)
        }
        Failure::SourceIndex { source, cause } => {
            facts.push(DiagnosticFailureFact::SourceBytes(natural(cause.bytes())));

            (
                "product_query_source_index",
                vec![count_field("source", u64::from(source.raw()))],
            )
        }
        Failure::ExternalSymbolIdentity { symbol, cause } => {
            let mut fields = Vec::new();

            push_symbol(&mut fields, "symbol_kind", "symbol", *symbol);
            super::export::push_package_interface_export_failure(&mut fields, &mut facts, cause);

            ("product_query_external_symbol_identity", fields)
        }
        Failure::TestProductMismatch { requested, compilation_package, compilation_kind } => {
            facts.extend([
                DiagnosticFailureFact::RequestedProduct(DiagnosticName::of(requested)),
                DiagnosticFailureFact::LoadedPackage(DiagnosticName::of(compilation_package)),
                DiagnosticFailureFact::LoadedProductKind(crate::compilation::diagnostics::diagnostic_product_kind(
                    *compilation_kind,
                )),
            ]);

            ("product_query_test_product_mismatch", Vec::new())
        }
        Failure::UnsupportedEntryResultType { ty, actual } => {
            let mut fields = vec![identity_field("semantic_type", ty)];

            if let Some(actual) = actual {
                fields.push(key_field("actual_representation", actual.as_str()));
            }

            ("product_query_unsupported_entry_result_type", fields)
        }
        Failure::CodegenBackendSelection { unit, cause } => {
            let (reason, backend) = backend_selection_failure(cause);

            (
                "product_query_codegen_backend_selection",
                vec![
                    identity_field("codegen_unit", unit),
                    key_field("codegen_cause", reason),
                    name_field("backend_name", &backend.diagnostic_parts()[0]),
                    name_field("backend_revision", &backend.diagnostic_parts()[1]),
                    name_field("backend_toolchain_revision", &backend.diagnostic_parts()[2]),
                ],
            )
        }
    };

    DiagnosticProductQueryFailure::new(reason, context).with_facts(facts)
}

fn backend_selection_failure(
    cause: &bray_codegen::BackendSelectionError,
) -> (&'static str, &bray_codegen::BackendIdentity) {
    use bray_codegen::BackendSelectionError as Error;

    match cause {
        Error::Unavailable(backend) => ("unavailable", backend),
        Error::NotSelected(backend) => ("not_selected", backend),
    }
}

fn push_optional_identity<T: std::hash::Hash>(
    fields: &mut Vec<DiagnosticFailureField>,
    name: &'static str,
    value: Option<&T>,
) {
    if let Some(value) = value {
        fields.push(identity_field(name, value));
    }
}

#[cfg(test)]
mod tests {
    use super::diagnostic_product_query_failure;
    use crate::compilation::{ProductQueryError, ProductQueryFailure};

    #[test]
    fn substitution_capacity_retains_its_specific_cause() {
        let error = ProductQueryError::from(ProductQueryFailure::GenericSubstitution {
            substitution: None,
            cause: bray_symbols::GenericSubstitutionShapeError::OrdinalOverflow,
        });

        let failure = diagnostic_product_query_failure(&error);

        assert_eq!(failure.as_str(), "product_query_generic_substitution");

        assert!(failure.context().iter().any(|field| matches!(
            field.value(),
            bray_diagnostics::DiagnosticFailureValue::Key("generic_substitution_ordinal_overflow")
        )));
    }
}
