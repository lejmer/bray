use bray_diagnostics::{DiagnosticFailureField, DiagnosticFailureValue, DiagnosticPresentedValue};

use crate::fact::diagnostic_context::key_field;

pub(super) fn push_package_interface_export_failure(
    fields: &mut Vec<DiagnosticFailureField>,
    presented_values: &mut Vec<DiagnosticPresentedValue>,
    error: &crate::compilation::PackageInterfaceExportError,
) {
    use crate::compilation::PackageInterfaceExportError as Error;

    let reason = match error {
        Error::SourceDiagnostic(diagnostic) => {
            fields.push(key_field("source_diagnostic", diagnostic.kind().as_str()));

            "source_diagnostic"
        }
        Error::Cancelled => "cancelled",
        Error::Query(cause) => {
            push_evaluation_failure(fields, cause);

            "query"
        }
        Error::InvalidCompilationCause(cause) => {
            push_invalid_compilation_cause(fields, presented_values, cause);

            "invalid_compilation_cause"
        }
        Error::SemanticValueStoreCreate(_) => "semantic_value_store_create",
        Error::SemanticValueStore(cause) => {
            crate::fact::push_semantic_value_failure(fields, *cause);

            "semantic_value_store"
        }
        Error::RecoveredPublicSymbol(kind) => {
            fields.push(key_field("recovered_symbol_kind", kind.as_str()));

            "recovered_public_symbol"
        }
        Error::ConstantCallableEvaluation { declaration, cause } => {
            push_interface_symbol_identity(fields, "declaration", declaration);
            push_evaluation_failure(fields, cause);

            "constant_callable_evaluation"
        }
        Error::ExecutableTemplateEvaluation { declaration, cause } => {
            push_interface_symbol_identity(fields, "declaration", declaration);
            push_evaluation_failure(fields, cause);

            "executable_template_evaluation"
        }
        Error::FragmentCoordination(cause) => {
            push_evaluation_failure(fields, cause);

            "fragment_coordination"
        }
    };

    fields.push(key_field("external_symbol_cause", reason));
}

fn push_invalid_compilation_cause(
    fields: &mut Vec<DiagnosticFailureField>,
    presented_values: &mut Vec<DiagnosticPresentedValue>,
    cause: &crate::compilation::PackageInterfaceInvalidCompilationCause,
) {
    use crate::compilation::PackageInterfaceInvalidCompilationCause as Cause;

    match cause {
        Cause::Capacity { capacity, actual } => {
            fields.push(key_field("capacity_field", capacity.as_str()));
            presented_values.push(DiagnosticPresentedValue::ActualValue(*actual));
        }
        Cause::RuntimeRequirements(cause) => {
            fields.push(key_field("runtime_requirements_cause", cause.as_str()));

            if let bray_runtime_interface::RuntimeRequirementsMergeError::FrameAbiMismatch(operation) = cause {
                presented_values.push(DiagnosticPresentedValue::FrameOperation((*operation).into()));
            }
        }
        Cause::ExportRequestMismatch(mismatch) => {
            fields.push(key_field(
                "export_contract",
                match mismatch {
                    crate::compilation::PackageInterfaceRequestMismatch::CompilationNotLibrary => {
                        "compilation_not_library"
                    }
                    crate::compilation::PackageInterfaceRequestMismatch::RequestNotLibrary => "request_not_library",
                    crate::compilation::PackageInterfaceRequestMismatch::PackageMismatch => "package_mismatch",
                },
            ));
        }
    }
}

fn push_evaluation_failure(fields: &mut Vec<DiagnosticFailureField>, error: &crate::fact::FactQueryError) {
    fields.push(DiagnosticFailureField::new(
        "evaluation_cause",
        DiagnosticFailureValue::Evaluation(Box::new(super::super::diagnostic_evaluation_failure(error))),
    ));
}

fn push_interface_symbol_identity(
    fields: &mut Vec<DiagnosticFailureField>,
    name: &'static str,
    identity: &bray_diagnostics::DiagnosticInterfaceSymbolIdentity,
) {
    fields.push(DiagnosticFailureField::new(
        name,
        DiagnosticFailureValue::InterfaceSymbolIdentity(identity.clone()),
    ));
}
