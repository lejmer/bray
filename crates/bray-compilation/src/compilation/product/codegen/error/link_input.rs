use super::model::NativeLinkInputPlanningError;
use crate::compilation::foreign::diagnostic_native_link_kind;

pub(super) fn diagnostic_native_link_input_failure(
    error: &NativeLinkInputPlanningError,
) -> bray_diagnostics::DiagnosticNativeLinkInputFailure {
    use bray_diagnostics::DiagnosticNativeLinkInputFailure as DiagnosticFailure;

    match error {
        NativeLinkInputPlanningError::InvalidRequirement { requirement, provenance } => {
            DiagnosticFailure::InvalidRequirement {
                name: bray_diagnostics::DiagnosticSnippet::of(requirement),
                link_kind: diagnostic_native_link_kind(requirement.kind()),
                provenance_kind: link_input_provenance_kind(provenance),
                provenance_identity: link_input_provenance_identity(provenance),
            }
        }
    }
}

const fn link_input_provenance_kind(
    provenance: &bray_linker::LinkInputProvenance,
) -> bray_diagnostics::DiagnosticLinkInputProvenanceKind {
    use bray_diagnostics::DiagnosticLinkInputProvenanceKind as Kind;
    use bray_linker::LinkInputProvenance as Provenance;

    match provenance {
        Provenance::Product => Kind::Product,
        Provenance::Package(_) => Kind::Package,
        Provenance::PlatformProvider(_) => Kind::PlatformProvider,
        Provenance::TargetProfile => Kind::TargetProfile,
        Provenance::Runtime(_) => Kind::Runtime,
        Provenance::RuntimeDependency(_) => Kind::RuntimeDependency,
        Provenance::HostConfiguration => Kind::HostConfiguration,
    }
}

fn link_input_provenance_identity(
    provenance: &bray_linker::LinkInputProvenance,
) -> Option<bray_diagnostics::DiagnosticName> {
    use bray_linker::LinkInputProvenance as Provenance;

    match provenance {
        Provenance::Package(package) | Provenance::PlatformProvider(package) => {
            Some(bray_diagnostics::DiagnosticName::of(&package))
        }
        Provenance::Runtime(runtime) | Provenance::RuntimeDependency(runtime) => {
            Some(bray_diagnostics::DiagnosticName::of(runtime))
        }
        Provenance::Product | Provenance::TargetProfile | Provenance::HostConfiguration => None,
    }
}
