use bray_diagnostics::DiagnosticNativeProductFailureKind;
use bray_runtime_interface::RuntimeArtifactSelectionError;

use super::context::{failure_detail, key_failure_field, protected_frame_abi_operation};

pub(super) fn runtime_selection_failure_kind(
    error: &RuntimeArtifactSelectionError,
) -> DiagnosticNativeProductFailureKind {
    use DiagnosticNativeProductFailureKind as Kind;
    use bray_runtime_interface::RuntimeCompatibilityError as Compatibility;

    match error {
        RuntimeArtifactSelectionError::IncompatibleRuntime(error) => {
            let (reason, context) = match error {
                Compatibility::RuntimeIdentity => ("runtime_selection_runtime_identity_mismatch", Vec::new()),
                Compatibility::RuntimeAbi => ("runtime_selection_runtime_abi_mismatch", Vec::new()),
                Compatibility::Target => ("runtime_selection_target_mismatch", Vec::new()),
                Compatibility::PanicAbi => ("runtime_selection_panic_abi_mismatch", Vec::new()),
                Compatibility::FrameAbi(operation) => (
                    "runtime_selection_frame_abi_mismatch",
                    vec![key_failure_field(
                        "frame_operation",
                        protected_frame_abi_operation(*operation),
                    )],
                ),
                Compatibility::MissingCapability(capability) => (
                    "runtime_selection_missing_capability",
                    vec![key_failure_field("capability", capability.as_str())],
                ),
                Compatibility::MissingRole(role) => {
                    ("runtime_selection_missing_role", vec![key_failure_field("role", role.as_str())])
                }
            };

            Kind::RuntimeSelectionIncompatible(failure_detail(reason, context))
        }
        RuntimeArtifactSelectionError::MissingRoleOwner(role) => {
            Kind::RuntimeSelectionMissingRoleOwner(failure_detail(
                "runtime_selection_missing_role_owner",
                [key_failure_field("role", role.as_str())],
            ))
        }
        RuntimeArtifactSelectionError::MissingCapabilityOwner(capability) => {
            Kind::RuntimeSelectionMissingCapabilityOwner(failure_detail(
                "runtime_selection_missing_capability_owner",
                [key_failure_field("capability", capability.as_str())],
            ))
        }
    }
}

pub(super) fn native_resolution_detail(
    error: &bray_native_artifact::NativeResolutionError,
) -> bray_diagnostics::DiagnosticNativeProductFailureDetail<bray_diagnostics::DiagnosticNativeResolutionReason> {
    use super::context::identity_failure_detail;
    use bray_diagnostics::DiagnosticNativeResolutionReason as Reason;
    use bray_native_artifact::NativeResolutionError as Error;

    match error {
        Error::Unresolved(symbol) | Error::DuplicateStrong(symbol) => {
            let reason = if matches!(error, Error::Unresolved(_)) {
                Reason::SymbolUnresolved
            } else {
                Reason::SymbolDuplicate
            };

            failure_detail(
                reason,
                [crate::fact::diagnostic_context::name_field(
                    "symbol",
                    symbol.identity(),
                )],
            )
        }
        Error::ConflictingStatic(identity) => identity_failure_detail(Reason::StaticConflict, "static", identity),
        Error::AmbiguousStaticOrder { first, second } => failure_detail(
            Reason::StaticAmbiguousOrder,
            [
                crate::fact::diagnostic_context::identity_field("first_static", first),
                crate::fact::diagnostic_context::identity_field("second_static", second),
            ],
        ),
        Error::MissingStatic(identity) => identity_failure_detail(Reason::StaticMissing, "static", identity),
        Error::StaticLifecycleCycle(identities) => failure_detail(
            Reason::StaticLifecycleCycle,
            identities
                .iter()
                .map(|identity| crate::fact::diagnostic_context::identity_field("static", identity))
                .collect::<Vec<_>>(),
        ),
    }
}
