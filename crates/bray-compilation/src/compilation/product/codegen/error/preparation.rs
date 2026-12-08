use bray_diagnostics::{
    DiagnosticFailureFact, DiagnosticNativeProductFailureDetail, DiagnosticNativeProductFailureKind,
};

use super::context::{failure_detail, identity_failure_detail, key_failure_field};
use super::query::fact_query_failure_kind;

pub(in crate::compilation) fn codegen_preparation_failure_kind(
    error: &crate::compilation::CodegenPreparationError,
) -> Option<DiagnosticNativeProductFailureKind> {
    use crate::compilation::CodegenPreparationError;
    use DiagnosticNativeProductFailureKind as Kind;

    Some(match error {
        CodegenPreparationError::CodegenUnavailable => Kind::CodegenBackendUnavailable,
        CodegenPreparationError::MissingStandardLibrary => Kind::MissingStandardLibrary,
        CodegenPreparationError::ExactIntegerCapacity { minimum_bits } => Kind::CodegenExactIntegerCapacity {
            minimum_bits: *minimum_bits,
            maximum_bits: u16::MAX,
        },
        CodegenPreparationError::MirCapacity(_) => Kind::CodegenMirCapacityExceeded,
        CodegenPreparationError::InvalidRuntimeRoleSourceBinding { role, expected, actual } => {
            Kind::CodegenInvalidAbiMapping(Some(runtime_role_signature_failure_detail(*role, expected, actual)))
        }
        CodegenPreparationError::InvalidRuntimeRoleSourceContract { role, instance } => {
            Kind::CodegenInvalidAbiMapping(Some(
                failure_detail(
                    bray_diagnostics::DiagnosticRuntimeRoleSourceReason::Contract,
                    [crate::fact::diagnostic_context::identity_field(
                        "instance", instance,
                    )],
                )
                .with_facts([DiagnosticFailureFact::RuntimeRole(role.diagnostic_role())]),
            ))
        }
        CodegenPreparationError::UnsupportedType(ty) => {
            Kind::CodegenUnsupportedType(identity_failure_detail("codegen_unsupported_type", "semantic_type", ty))
        }
        CodegenPreparationError::Diagnostics(_) => return None,
        CodegenPreparationError::LayoutOverflow(ty) => {
            Kind::CodegenLayoutOverflow(identity_failure_detail("codegen_layout_overflow", "semantic_type", ty))
        }
        CodegenPreparationError::Query(error) => fact_query_failure_kind(error)?,
    })
}

fn runtime_role_signature_failure_detail(
    role: bray_runtime_interface::RuntimeAbiRole,
    expected: &bray_codegen::CodegenCallableSignature,
    actual: &bray_codegen::CodegenCallableSignature,
) -> DiagnosticNativeProductFailureDetail<bray_diagnostics::DiagnosticRuntimeRoleSourceReason> {
    let expected_parameters = expected
        .parameters()
        .iter()
        .map(crate::fact::diagnostic_context::identity)
        .collect::<Vec<_>>()
        .into_boxed_slice();

    let actual_parameters = actual
        .parameters()
        .iter()
        .map(crate::fact::diagnostic_context::identity)
        .collect::<Vec<_>>()
        .into_boxed_slice();

    failure_detail(
        bray_diagnostics::DiagnosticRuntimeRoleSourceReason::Binding,
        [
            key_failure_field("expected_abi", bray_symbols::diagnostic_callable_abi(expected.abi()).as_str()),
            key_failure_field("actual_abi", bray_symbols::diagnostic_callable_abi(actual.abi()).as_str()),
            crate::fact::diagnostic_context::identity_field("expected_result", expected.result()),
            crate::fact::diagnostic_context::identity_field("actual_result", actual.result()),
        ],
    )
    .with_facts([
        DiagnosticFailureFact::RuntimeRole(role.diagnostic_role()),
        DiagnosticFailureFact::ExpectedVariadic(expected.is_variadic()),
        DiagnosticFailureFact::ActualVariadic(actual.is_variadic()),
        DiagnosticFailureFact::ExpectedPanicReportContext(expected.has_panic_report_context()),
        DiagnosticFailureFact::ActualPanicReportContext(actual.has_panic_report_context()),
        DiagnosticFailureFact::ExpectedParameters(expected_parameters),
        DiagnosticFailureFact::ActualParameters(actual_parameters),
    ])
}
