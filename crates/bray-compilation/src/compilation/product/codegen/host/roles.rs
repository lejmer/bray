use std::collections::BTreeSet;

use bray_runtime_interface::RuntimeAbiRole;

use super::super::super::specialization::ConcreteCodegenReachability;
use super::super::NativeDemand;

pub(in super::super) fn publishes_native_report(role: RuntimeAbiRole) -> bool {
    role.contract()
        .effects()
        .contains(&bray_runtime_interface::RuntimeRoleContractEffect::ConstructPanicReport)
        || role.native_signature().is_some_and(|signature| {
            matches!(
                signature.result(),
                bray_runtime_interface::RuntimeAbiType::PanicReport
                    | bray_runtime_interface::RuntimeAbiType::RunOutcome
                    | bray_runtime_interface::RuntimeAbiType::FrameProgress
            )
        })
}

pub(super) fn requires_native_product_host(role: RuntimeAbiRole) -> bool {
    publishes_native_report(role)
        || role.contract().effects().iter().any(|effect| {
            matches!(
                effect,
                bray_runtime_interface::RuntimeRoleContractEffect::ReportPanic
                    | bray_runtime_interface::RuntimeRoleContractEffect::ReportEntryFailure
            )
        })
}

pub(in super::super) fn native_host_runtime_roles(
    reachability: Option<&ConcreteCodegenReachability>,
    statics: &[super::super::super::realization::ProductStaticHostEntry],
    native_statics: &[bray_native_artifact::NativeStatic],
) -> BTreeSet<RuntimeAbiRole> {
    let mut roles = reachability
        .into_iter()
        .flat_map(ConcreteCodegenReachability::demands)
        .filter_map(NativeDemand::role)
        .collect::<BTreeSet<_>>();

    if !statics.is_empty() || !native_statics.is_empty() {
        roles.extend([
            RuntimeAbiRole::ProductHostControl,
            RuntimeAbiRole::CleanupShieldEnter,
            RuntimeAbiRole::CleanupShieldLeave,
        ]);
    }

    if statics
        .iter()
        .any(super::super::super::realization::ProductStaticHostEntry::has_cleanup_storage)
    {
        roles.extend([
            RuntimeAbiRole::OutgoingAdmission,
            RuntimeAbiRole::OutgoingDischarge,
        ]);
    }

    let exact_thread = |duration| duration == bray_symbols::StaticStorageDuration::ExactThread;

    if statics.iter().any(|entry| exact_thread(entry.key().duration()))
        || native_statics.iter().any(|entry| exact_thread(entry.duration()))
    {
        roles.insert(RuntimeAbiRole::ThreadAttachmentIdentity);
    }

    // Only exact-thread storage with cleanup enrolls with its attachment.
    if statics
        .iter()
        .any(|entry| exact_thread(entry.key().duration()) && entry.has_cleanup())
        || native_statics
            .iter()
            .any(|entry| exact_thread(entry.duration()) && entry.has_cleanup())
    {
        roles.insert(RuntimeAbiRole::ThreadStaticCleanupRegistration);
    }

    roles
}

pub(in super::super) fn retain_report_host_control(roles: &mut BTreeSet<RuntimeAbiRole>) {
    if roles.iter().copied().any(requires_native_product_host) {
        roles.insert(RuntimeAbiRole::ProductHostControl);
    }
}
