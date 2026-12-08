use bray_diagnostics::{DiagnosticFailureFact, DiagnosticNativeProductFailureKind};
use bray_runtime_interface::RuntimeArtifactSelectionError;

use super::context::{failure_detail, key_failure_field, protected_frame_abi_operation};

pub(super) fn runtime_selection_failure_kind(
    error: &RuntimeArtifactSelectionError,
) -> DiagnosticNativeProductFailureKind {
    use DiagnosticNativeProductFailureKind as Kind;
    use bray_runtime_interface::RuntimeCompatibilityError as Compatibility;

    match error {
        RuntimeArtifactSelectionError::IncompatibleRuntime(error) => {
            use bray_diagnostics::DiagnosticRuntimeSelectionReason as Reason;

            let detail = match error {
                Compatibility::RuntimeIdentity => failure_detail(Reason::RuntimeIdentityMismatch, []),
                Compatibility::RuntimeAbi => failure_detail(Reason::RuntimeAbiMismatch, []),
                Compatibility::Target => failure_detail(Reason::TargetMismatch, []),
                Compatibility::PanicAbi => failure_detail(Reason::PanicAbiMismatch, []),
                Compatibility::FrameAbi(operation) => failure_detail(
                    Reason::FrameAbiMismatch,
                    [key_failure_field(
                        "frame_operation",
                        protected_frame_abi_operation(*operation),
                    )],
                ),
                Compatibility::MissingCapability(capability) => failure_detail(Reason::MissingCapability, [])
                    .with_facts([DiagnosticFailureFact::RuntimeCapability((*capability).into())]),
                Compatibility::MissingRole(role) => failure_detail(Reason::MissingRole, [])
                    .with_facts([DiagnosticFailureFact::RuntimeRole(role.diagnostic_role())]),
            };

            Kind::RuntimeSelectionIncompatible(detail)
        }
        RuntimeArtifactSelectionError::MissingRoleOwner(role) => Kind::RuntimeSelectionMissingRoleOwner(
            failure_detail("runtime_selection_missing_role_owner", [])
                .with_facts([DiagnosticFailureFact::RuntimeRole(role.diagnostic_role())]),
        ),
        RuntimeArtifactSelectionError::MissingCapabilityOwner(capability) => {
            Kind::RuntimeSelectionMissingCapabilityOwner(
                failure_detail("runtime_selection_missing_capability_owner", [])
                    .with_facts([DiagnosticFailureFact::RuntimeCapability((*capability).into())]),
            )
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
