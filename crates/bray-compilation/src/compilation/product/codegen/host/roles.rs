use std::collections::BTreeSet;

use bray_runtime_interface::{RuntimeAbiRole, RuntimeCapability};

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

    // The executable driver already owns services through result and
    // synchronous static cleanup. A separate product execution binding is
    // needed for suspending cleanup or worker attachment cleanup only.
    if product_execution(statics, native_statics).is_some() {
        roles.insert(RuntimeAbiRole::ProductExecutionProvider);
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

    if statics
        .iter()
        .any(super::super::super::realization::ProductStaticHostEntry::has_cleanup_incident)
    {
        roles.extend([
            RuntimeAbiRole::CleanupStorageRelease,
            RuntimeAbiRole::CleanupStorageClaim,
            RuntimeAbiRole::ProviderReferenceRelease,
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
        .any(|entry| exact_thread(entry.key().duration()) && entry.cleanup_execution().is_some())
        || native_statics
            .iter()
            .any(|entry| exact_thread(entry.duration()) && entry.cleanup_execution().is_some())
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

pub(in super::super) fn product_execution(
    statics: &[super::super::super::realization::ProductStaticHostEntry],
    native_statics: &[bray_native_artifact::NativeStatic],
) -> Option<bray_symbols::CallableExecution> {
    use bray_symbols::CallableExecution;

    let executions = statics
        .iter()
        .filter_map(|entry| entry.cleanup_execution())
        .chain(native_statics.iter().filter_map(|entry| entry.cleanup_execution()));

    executions
        .filter(|execution| *execution == CallableExecution::Asynchronous)
        .max()
}

/// Execution capabilities that product static cleanup selects.
pub(in super::super) fn cleanup_capabilities(
    statics: &[super::super::super::realization::ProductStaticHostEntry],
    native_statics: &[bray_native_artifact::NativeStatic],
) -> BTreeSet<RuntimeCapability> {
    let mut capabilities = BTreeSet::new();

    if product_execution(statics, native_statics) == Some(bray_symbols::CallableExecution::Asynchronous) {
        capabilities.insert(RuntimeCapability::CooperativeExecution);
    }

    // A dependency's finalizer is not reachable from this product, so its
    // native static records the lanes its cleanup closure requires.
    let lanes = statics
        .iter()
        .flat_map(super::super::super::realization::ProductStaticHostEntry::cleanup_lanes)
        .chain(
            native_statics
                .iter()
                .flat_map(bray_native_artifact::NativeStatic::cleanup_lanes),
        );

    capabilities.extend(lanes.map(|lane| bray_runtime_interface::lane_capability(*lane)));

    capabilities
}

#[cfg(test)]
mod tests {
    use bray_symbols::StaticStorageDuration;

    #[test]
    fn imported_asynchronous_cleanup_selects_exactly_its_recorded_lanes() {
        use bray_runtime_interface::{ExecutionLaneRequirement, RuntimeCapability};
        use bray_symbols::CallableExecution;

        let entry = |identity: u8, execution: CallableExecution, lanes: &[_]| {
            bray_native_artifact::NativeStatic::new(
                bray_base::NonEmptySharedStr::try_new(format!("host_{identity}"))
                    .expect("fixture non empty shared str must be valid"),
                [identity; 32],
                vec![identity].into(),
                StaticStorageDuration::Product,
                [],
                Some(execution),
                lanes.iter().copied(),
            )
        };

        let synchronous = entry(1, CallableExecution::Synchronous, &[]);

        let main_thread = entry(2, CallableExecution::Asynchronous, &[ExecutionLaneRequirement::MainThread]);

        let same_thread = entry(3, CallableExecution::Asynchronous, &[ExecutionLaneRequirement::SameThread]);

        assert!(super::cleanup_capabilities(&[], std::slice::from_ref(&synchronous)).is_empty());

        assert_eq!(
            super::cleanup_capabilities(&[], &[synchronous, main_thread]),
            std::collections::BTreeSet::from([
                RuntimeCapability::CooperativeExecution,
                RuntimeCapability::MainThreadLane,
            ])
        );

        assert_eq!(
            super::cleanup_capabilities(&[], &[same_thread]),
            std::collections::BTreeSet::from([
                RuntimeCapability::CooperativeExecution,
                RuntimeCapability::LocalLanes,
            ])
        );
    }
}
