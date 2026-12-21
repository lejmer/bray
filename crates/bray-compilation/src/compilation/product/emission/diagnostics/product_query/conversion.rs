use bray_diagnostics::{DiagnosticName, DiagnosticPresentedValue, DiagnosticProductQueryFailure};

use crate::compilation::{ProductQueryError, ProductQueryFailure};
use crate::fact::diagnostic_context::{
    constant_value_kind, count_field, identity_field, key_field, name_field, natural, push_symbol,
};

pub(in crate::compilation::product::emission::diagnostics) fn diagnostic_product_query_failure(
    error: &ProductQueryError,
) -> DiagnosticProductQueryFailure {
    use ProductQueryFailure as Failure;
    use bray_diagnostics::DiagnosticProductQueryReason as Reason;

    let mut presented_values = Vec::new();

    let (reason, context) = match error.cause() {
        Failure::UnsupportedConstantValue { value, kind } => (
            Reason::UnsupportedConstantValue,
            vec![
                identity_field("constant_value", value),
                key_field("constant_value_kind", constant_value_kind(kind)),
            ],
        ),
        Failure::SourceIndex { source, cause } => {
            presented_values.push(DiagnosticPresentedValue::SourceBytes(natural(cause.bytes())));

            (Reason::SourceIndex, vec![count_field("source", u64::from(source.raw()))])
        }
        Failure::ExternalSymbolIdentity { symbol, cause } => {
            let mut fields = Vec::new();

            push_symbol(&mut fields, "symbol_kind", "symbol", *symbol);
            super::export::push_package_interface_export_failure(&mut fields, &mut presented_values, cause);

            (Reason::ExternalSymbolIdentity, fields)
        }
        Failure::TestProductMismatch { requested, compilation_package, compilation_kind } => {
            presented_values.extend([
                DiagnosticPresentedValue::RequestedProduct(DiagnosticName::of(requested)),
                DiagnosticPresentedValue::LoadedPackage(DiagnosticName::of(compilation_package)),
                DiagnosticPresentedValue::LoadedProductKind(crate::compilation::diagnostics::diagnostic_product_kind(
                    *compilation_kind,
                )),
            ]);

            (Reason::TestProductMismatch, Vec::new())
        }
        Failure::CodegenBackendSelection { unit, cause } => {
            let (reason, backend) = backend_selection_failure(cause);

            (
                Reason::CodegenBackendSelection,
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

    DiagnosticProductQueryFailure::new(reason, context).with_presented_values(presented_values)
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
